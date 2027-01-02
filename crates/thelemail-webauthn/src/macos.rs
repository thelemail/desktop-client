use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use futures_channel::oneshot;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_app_kit::{NSApplication, NSView, NSWindow};
use objc2_authentication_services::{
    ASAuthorization, ASAuthorizationController, ASAuthorizationControllerDelegate,
    ASAuthorizationControllerPresentationContextProviding, ASAuthorizationError,
    ASAuthorizationErrorDomain, ASAuthorizationPlatformPublicKeyCredentialAssertion,
    ASAuthorizationPlatformPublicKeyCredentialDescriptor,
    ASAuthorizationPlatformPublicKeyCredentialProvider,
    ASAuthorizationPlatformPublicKeyCredentialRegistration,
    ASAuthorizationPublicKeyCredentialAssertion,
    ASAuthorizationPublicKeyCredentialAssertionRequest,
    ASAuthorizationPublicKeyCredentialAttachment,
    ASAuthorizationPublicKeyCredentialAttestationKindDirect,
    ASAuthorizationPublicKeyCredentialAttestationKindEnterprise,
    ASAuthorizationPublicKeyCredentialAttestationKindIndirect,
    ASAuthorizationPublicKeyCredentialAttestationKindNone,
    ASAuthorizationPublicKeyCredentialPRFAssertionInput,
    ASAuthorizationPublicKeyCredentialPRFAssertionInputValues,
    ASAuthorizationPublicKeyCredentialPRFRegistrationInput,
    ASAuthorizationPublicKeyCredentialParameters, ASAuthorizationPublicKeyCredentialRegistration,
    ASAuthorizationPublicKeyCredentialRegistrationRequest,
    ASAuthorizationPublicKeyCredentialResidentKeyPreferenceDiscouraged,
    ASAuthorizationPublicKeyCredentialResidentKeyPreferencePreferred,
    ASAuthorizationPublicKeyCredentialResidentKeyPreferenceRequired,
    ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged,
    ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred,
    ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired, ASAuthorizationRequest,
    ASAuthorizationSecurityKeyPublicKeyCredentialAssertion,
    ASAuthorizationSecurityKeyPublicKeyCredentialDescriptor,
    ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportBluetooth,
    ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportNFC,
    ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportUSB,
    ASAuthorizationSecurityKeyPublicKeyCredentialProvider,
    ASAuthorizationSecurityKeyPublicKeyCredentialRegistration,
    ASAuthorizationWebBrowserPlatformPublicKeyCredentialRegistrationRequest, ASPublicKeyCredential,
};
use objc2_core_foundation::{CFArray, CFString, CFType};
use objc2_foundation::{
    NSArray, NSData, NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion, NSProcessInfo,
    NSString,
};
use objc2_security::SecTask;

use crate::options::{
    Conveyance, Creation, Descriptor, RelyingParty, Request, Requirement, Transport,
};
use crate::response::{Assertion, Prf, Registration, UsedAttachment};
use crate::{Anchor, Attachment, Error, Handle, Purpose, Secret, SecretInput};

const ASSOCIATED_DOMAINS: &str = "com.apple.developer.associated-domains";

static NEXT: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

struct Active {
    id: u64,
    controller: Retained<ASAuthorizationController>,
    delegate: Retained<Delegate>,
}

enum Reply {
    Create(oneshot::Sender<Result<Registration, Error>>),
    Get(oneshot::Sender<Result<Assertion, Error>>),
}

impl Reply {
    fn reject(self, error: Error) {
        match self {
            Self::Create(tx) => {
                let _ = tx.send(Err(error));
            }
            Self::Get(tx) => {
                let _ = tx.send(Err(error));
            }
        }
    }

    fn resolve(self, credential: &AnyObject) {
        match self {
            Self::Create(tx) => {
                let _ = tx.send(registration(credential));
            }
            Self::Get(tx) => {
                let _ = tx.send(assertion(credential));
            }
        }
    }
}

struct State {
    id: u64,
    window: Retained<NSWindow>,
    reply: RefCell<Option<Reply>>,
    expired: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ThelemailWebAuthnDelegate"]
    #[ivars = State]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl ASAuthorizationControllerDelegate for Delegate {
        #[unsafe(method(authorizationController:didCompleteWithAuthorization:))]
        fn did_complete(
            &self,
            _controller: &ASAuthorizationController,
            authorization: &ASAuthorization,
        ) {
            self.complete(authorization);
        }

        #[unsafe(method(authorizationController:didCompleteWithError:))]
        fn did_fail(&self, _controller: &ASAuthorizationController, error: &NSError) {
            let error = if self.ivars().expired.get() {
                Error::Timeout
            } else {
                map_error(error)
            };
            self.fail(error);
        }
    }

    unsafe impl ASAuthorizationControllerPresentationContextProviding for Delegate {
        #[unsafe(method_id(presentationAnchorForAuthorizationController:))]
        fn presentation_anchor(
            &self,
            _controller: &ASAuthorizationController,
        ) -> Retained<NSWindow> {
            self.ivars().window.clone()
        }
    }
);

impl Delegate {
    fn new(
        mtm: MainThreadMarker,
        id: u64,
        window: Retained<NSWindow>,
        reply: Reply,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State {
            id,
            window,
            reply: RefCell::new(Some(reply)),
            expired: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn take(&self) -> Option<Reply> {
        let reply = self.ivars().reply.borrow_mut().take();
        let id = self.ivars().id;
        DispatchQueue::main().exec_async(move || release(id));
        reply
    }

    fn fail(&self, error: Error) {
        if let Some(reply) = self.take() {
            reply.reject(error);
        }
    }

    fn complete(&self, authorization: &ASAuthorization) {
        if let Some(reply) = self.take() {
            let credential = unsafe { authorization.credential() };
            reply.resolve(credential.as_ref());
        }
    }
}

fn release(id: u64) {
    let finished = ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        if active.as_ref().is_some_and(|a| a.id == id) {
            active.take()
        } else {
            None
        }
    });
    drop(finished);
}

fn abort(id: u64, expired: bool) {
    let target = ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .filter(|a| a.id == id)
            .map(|a| (a.controller.clone(), a.delegate.clone()))
    });
    if let Some((controller, delegate)) = target {
        delegate.ivars().expired.set(expired);
        unsafe { controller.cancel() };
        delegate.fail(if expired {
            Error::Timeout
        } else {
            Error::Cancelled
        });
    }
}

pub fn supported() -> bool {
    at_least(13)
}

pub fn unlock_supported() -> bool {
    at_least(15)
}

fn at_least(major: isize) -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: 0,
        patchVersion: 0,
    })
}

fn secret_values(
    input: &SecretInput,
) -> Retained<ASAuthorizationPublicKeyCredentialPRFAssertionInputValues> {
    unsafe {
        ASAuthorizationPublicKeyCredentialPRFAssertionInputValues::initWithSaltInput1_saltInput2(
            ASAuthorizationPublicKeyCredentialPRFAssertionInputValues::alloc(),
            &data(input),
            None,
        )
    }
}

fn entitled(rp: RelyingParty) -> bool {
    let Some(task) = (unsafe { SecTask::from_self(None) }) else {
        return false;
    };
    let key = CFString::from_str(ASSOCIATED_DOMAINS);
    let Some(value) = (unsafe { task.value_for_entitlement(&key, std::ptr::null_mut()) }) else {
        return false;
    };
    let Some(domains) = value.downcast_ref::<CFArray>() else {
        return false;
    };
    let wanted = format!("webcredentials:{}", rp.id());
    let domains = unsafe { domains.cast_unchecked::<CFType>() };
    domains.iter().any(|domain| {
        domain
            .downcast_ref::<CFString>()
            .is_some_and(|domain| domain.to_string() == wanted)
    })
}

fn presentation_window(mtm: MainThreadMarker, anchor: Anchor) -> Option<Retained<NSWindow>> {
    let attached = match anchor.0 {
        Handle::AppKit(view) => {
            let view = unsafe { (view as *const NSView).as_ref() };
            view.and_then(|view| view.window())
        }
        Handle::Detached => None,
    };
    attached.or_else(|| NSApplication::sharedApplication(mtm).keyWindow())
}

fn map_error(error: &NSError) -> Error {
    let description = error.localizedDescription().to_string();
    if *error.domain() != *unsafe { ASAuthorizationErrorDomain } {
        return Error::Platform(description);
    }
    match ASAuthorizationError(error.code()) {
        ASAuthorizationError::Canceled => Error::Cancelled,
        ASAuthorizationError::MatchedExcludedCredential => Error::InvalidState,
        ASAuthorizationError::Failed if description.contains("not associated with domain") => {
            Error::Unavailable(format!(
                "the site does not list this app under webcredentials: {description}"
            ))
        }
        ASAuthorizationError::Failed
        | ASAuthorizationError::NotHandled
        | ASAuthorizationError::NotInteractive => Error::NotAllowed,
        _ => Error::Platform(description),
    }
}

fn bytes(data: Retained<NSData>) -> Vec<u8> {
    data.to_vec()
}

fn data(bytes: &[u8]) -> Retained<NSData> {
    NSData::with_bytes(bytes)
}

fn constant(value: Option<&'static NSString>) -> Result<&'static NSString, Error> {
    value.ok_or_else(|| {
        Error::Platform("AuthenticationServices is missing a passkey constant".into())
    })
}

fn user_verification(requirement: Requirement) -> Result<&'static NSString, Error> {
    constant(unsafe {
        match requirement {
            Requirement::Required => {
                ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired
            }
            Requirement::Preferred => {
                ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred
            }
            Requirement::Discouraged => {
                ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged
            }
        }
    })
}

fn resident_key(requirement: Requirement) -> Result<&'static NSString, Error> {
    constant(unsafe {
        match requirement {
            Requirement::Required => {
                ASAuthorizationPublicKeyCredentialResidentKeyPreferenceRequired
            }
            Requirement::Preferred => {
                ASAuthorizationPublicKeyCredentialResidentKeyPreferencePreferred
            }
            Requirement::Discouraged => {
                ASAuthorizationPublicKeyCredentialResidentKeyPreferenceDiscouraged
            }
        }
    })
}

fn attestation(conveyance: Conveyance) -> Result<&'static NSString, Error> {
    constant(unsafe {
        match conveyance {
            Conveyance::None => ASAuthorizationPublicKeyCredentialAttestationKindNone,
            Conveyance::Indirect => ASAuthorizationPublicKeyCredentialAttestationKindIndirect,
            Conveyance::Direct => ASAuthorizationPublicKeyCredentialAttestationKindDirect,
            Conveyance::Enterprise => ASAuthorizationPublicKeyCredentialAttestationKindEnterprise,
        }
    })
}

fn key_transport(transport: Transport) -> Option<&'static NSString> {
    unsafe {
        match transport {
            Transport::Usb => {
                Some(ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportUSB)
            }
            Transport::Nfc => {
                Some(ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportNFC)
            }
            Transport::Ble => {
                Some(ASAuthorizationSecurityKeyPublicKeyCredentialDescriptorTransportBluetooth)
            }
            _ => None,
        }
    }
}

fn platform_descriptors(
    list: &[Descriptor],
) -> Retained<NSArray<ASAuthorizationPlatformPublicKeyCredentialDescriptor>> {
    let items: Vec<_> = list
        .iter()
        .map(|d| unsafe {
            ASAuthorizationPlatformPublicKeyCredentialDescriptor::initWithCredentialID(
                ASAuthorizationPlatformPublicKeyCredentialDescriptor::alloc(),
                &data(&d.id),
            )
        })
        .collect();
    NSArray::from_retained_slice(&items)
}

fn key_descriptors(
    list: &[Descriptor],
) -> Retained<NSArray<ASAuthorizationSecurityKeyPublicKeyCredentialDescriptor>> {
    let all = [Transport::Usb, Transport::Nfc, Transport::Ble];
    let items: Vec<_> = list
        .iter()
        .map(|d| {
            let mut transports: Vec<&NSString> =
                d.transports.iter().filter_map(|t| key_transport(*t)).collect();
            if transports.is_empty() {
                transports = all.iter().filter_map(|t| key_transport(*t)).collect();
            }
            unsafe {
                ASAuthorizationSecurityKeyPublicKeyCredentialDescriptor::initWithCredentialID_transports(
                    ASAuthorizationSecurityKeyPublicKeyCredentialDescriptor::alloc(),
                    &data(&d.id),
                    &NSArray::from_slice(&transports),
                )
            }
        })
        .collect();
    NSArray::from_retained_slice(&items)
}

fn registration_requests(
    creation: &Creation,
    attachment: Attachment,
    input: Option<&SecretInput>,
) -> Result<Vec<Retained<ASAuthorizationRequest>>, Error> {
    let rp = NSString::from_str(creation.rp.id());
    let challenge = data(&creation.challenge);
    let user_id = data(&creation.user_id);
    let name = NSString::from_str(&creation.user_name);
    let display_name = NSString::from_str(&creation.user_display_name);
    let mut requests = Vec::new();

    if matches!(attachment, Attachment::Platform | Attachment::Any) {
        let provider = unsafe {
            ASAuthorizationPlatformPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
                ASAuthorizationPlatformPublicKeyCredentialProvider::alloc(),
                &rp,
            )
        };
        let request = unsafe {
            provider.createCredentialRegistrationRequestWithChallenge_name_userID(
                &challenge, &name, &user_id,
            )
        };
        unsafe {
            request.setDisplayName(Some(&display_name));
            request.setUserVerificationPreference(user_verification(creation.user_verification)?);
            request.setAttestationPreference(attestation(creation.attestation)?);
        }
        if let Some(input) = input {
            unsafe {
                request.setPrf(Some(
                    &ASAuthorizationPublicKeyCredentialPRFRegistrationInput::initWithInputValues(
                        ASAuthorizationPublicKeyCredentialPRFRegistrationInput::alloc(),
                        Some(&secret_values(input)),
                    ),
                ));
            }
        }
        if !creation.exclude.is_empty() && request.respondsToSelector(sel!(setExcludedCredentials:))
        {
            unsafe {
                request.setExcludedCredentials(Some(&platform_descriptors(&creation.exclude)));
            }
        }
        requests.push(Retained::into_super(request));
    }

    if matches!(attachment, Attachment::CrossPlatform | Attachment::Any) {
        let provider = unsafe {
            ASAuthorizationSecurityKeyPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
                ASAuthorizationSecurityKeyPublicKeyCredentialProvider::alloc(),
                &rp,
            )
        };
        let request = unsafe {
            provider.createCredentialRegistrationRequestWithChallenge_displayName_name_userID(
                &challenge,
                &display_name,
                &name,
                &user_id,
            )
        };
        let parameters: Vec<_> = creation
            .algorithms
            .iter()
            .map(|alg| unsafe {
                ASAuthorizationPublicKeyCredentialParameters::initWithAlgorithm(
                    ASAuthorizationPublicKeyCredentialParameters::alloc(),
                    *alg as isize,
                )
            })
            .collect();
        unsafe {
            request.setUserVerificationPreference(user_verification(creation.user_verification)?);
            request.setAttestationPreference(attestation(creation.attestation)?);
            request.setResidentKeyPreference(resident_key(creation.resident_key)?);
            request.setCredentialParameters(&NSArray::from_retained_slice(&parameters));
            request.setExcludedCredentials(&key_descriptors(&creation.exclude));
        }
        requests.push(Retained::into_super(request));
    }

    Ok(requests)
}

fn assertion_requests(
    request: &Request,
    purpose: Purpose,
) -> Result<Vec<Retained<ASAuthorizationRequest>>, Error> {
    let rp = NSString::from_str(request.rp.id());
    let challenge = data(&request.challenge);

    let platform = unsafe {
        ASAuthorizationPlatformPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
            ASAuthorizationPlatformPublicKeyCredentialProvider::alloc(),
            &rp,
        )
        .createCredentialAssertionRequestWithChallenge(&challenge)
    };
    unsafe {
        platform.setUserVerificationPreference(user_verification(request.user_verification)?);
        platform.setAllowedCredentials(&platform_descriptors(&request.allow));
    }
    if let Purpose::Unlock(input) = purpose {
        if let Some(input) = input {
            unsafe {
                platform.setPrf(Some(
                    &ASAuthorizationPublicKeyCredentialPRFAssertionInput::initWithInputValues_perCredentialInputValues(
                        ASAuthorizationPublicKeyCredentialPRFAssertionInput::alloc(),
                        Some(&secret_values(&input)),
                        None,
                    ),
                ));
            }
        }
        return Ok(vec![Retained::into_super(platform)]);
    }

    let key = unsafe {
        ASAuthorizationSecurityKeyPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
            ASAuthorizationSecurityKeyPublicKeyCredentialProvider::alloc(),
            &rp,
        )
        .createCredentialAssertionRequestWithChallenge(&challenge)
    };
    unsafe {
        key.setUserVerificationPreference(user_verification(request.user_verification)?);
        key.setAllowedCredentials(&key_descriptors(&request.allow));
    }

    Ok(vec![
        Retained::into_super(platform),
        Retained::into_super(key),
    ])
}

fn platform_attachment(attachment: ASAuthorizationPublicKeyCredentialAttachment) -> UsedAttachment {
    if attachment == ASAuthorizationPublicKeyCredentialAttachment::CrossPlatform {
        UsedAttachment::CrossPlatform
    } else {
        UsedAttachment::Platform
    }
}

fn registered_prf(passkey: &ASAuthorizationPlatformPublicKeyCredentialRegistration) -> Prf {
    if !passkey.respondsToSelector(sel!(prf)) {
        return Prf::default();
    }
    match unsafe { passkey.prf() } {
        Some(output) => Prf {
            refused: !unsafe { output.isSupported() },
            secret: unsafe { output.first() }.map(bytes).and_then(Secret::new),
        },
        None => Prf::default(),
    }
}

fn registration(credential: &AnyObject) -> Result<Registration, Error> {
    let missing = || Error::Platform("the authenticator returned no attestation".into());
    if let Some(passkey) =
        credential.downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialRegistration>()
    {
        let attachment = if passkey.respondsToSelector(sel!(attachment)) {
            platform_attachment(unsafe { passkey.attachment() })
        } else {
            UsedAttachment::Platform
        };
        return Ok(Registration {
            credential_id: bytes(unsafe { passkey.credentialID() }),
            client_data_json: bytes(unsafe { passkey.rawClientDataJSON() }),
            attestation_object: unsafe { passkey.rawAttestationObject() }
                .map(bytes)
                .ok_or_else(missing)?,
            transports: vec![Transport::Hybrid, Transport::Internal],
            attachment: Some(attachment),
            prf: registered_prf(passkey),
        });
    }
    if let Some(key) =
        credential.downcast_ref::<ASAuthorizationSecurityKeyPublicKeyCredentialRegistration>()
    {
        let transports = if key.respondsToSelector(sel!(transports)) {
            unsafe { key.transports() }
                .iter()
                .filter_map(|t| match t.to_string().as_str() {
                    "bluetooth" => Some(Transport::Ble),
                    other => Transport::parse(other),
                })
                .collect()
        } else {
            Vec::new()
        };
        return Ok(Registration {
            credential_id: bytes(unsafe { key.credentialID() }),
            client_data_json: bytes(unsafe { key.rawClientDataJSON() }),
            attestation_object: unsafe { key.rawAttestationObject() }
                .map(bytes)
                .ok_or_else(missing)?,
            transports,
            attachment: Some(UsedAttachment::CrossPlatform),
            prf: Prf::default(),
        });
    }
    Err(Error::Platform(
        "the authenticator returned an unexpected credential".into(),
    ))
}

fn assertion(credential: &AnyObject) -> Result<Assertion, Error> {
    if let Some(passkey) =
        credential.downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialAssertion>()
    {
        let attachment = if passkey.respondsToSelector(sel!(attachment)) {
            platform_attachment(unsafe { passkey.attachment() })
        } else {
            UsedAttachment::Platform
        };
        let secret = if passkey.respondsToSelector(sel!(prf)) {
            unsafe { passkey.prf() }
                .map(|output| bytes(unsafe { output.first() }))
                .and_then(Secret::new)
        } else {
            None
        };
        return Ok(read_assertion(passkey, attachment, secret));
    }
    if let Some(key) =
        credential.downcast_ref::<ASAuthorizationSecurityKeyPublicKeyCredentialAssertion>()
    {
        return Ok(read_assertion(key, UsedAttachment::CrossPlatform, None));
    }
    Err(Error::Platform(
        "the authenticator returned an unexpected credential".into(),
    ))
}

fn read_assertion(
    credential: &(impl ASAuthorizationPublicKeyCredentialAssertion + Message),
    attachment: UsedAttachment,
    secret: Option<Secret>,
) -> Assertion {
    unsafe {
        Assertion {
            credential_id: bytes(credential.credentialID()),
            client_data_json: bytes(credential.rawClientDataJSON()),
            authenticator_data: bytes(credential.rawAuthenticatorData()),
            signature: bytes(credential.signature()),
            user_handle: Some(bytes(credential.userID())),
            attachment: Some(attachment),
            secret,
        }
    }
}

fn begin(
    id: u64,
    anchor: Anchor,
    rp: RelyingParty,
    timeout: Option<Duration>,
    reply: Reply,
    requests: impl FnOnce() -> Result<Vec<Retained<ASAuthorizationRequest>>, Error>,
) {
    let mtm = unsafe { MainThreadMarker::new_unchecked() };
    if !entitled(rp) {
        return reply.reject(Error::Unavailable(format!(
            "this build is not signed with the webcredentials:{} associated domain",
            rp.id()
        )));
    }
    let Some(window) = presentation_window(mtm, anchor) else {
        return reply.reject(Error::Platform(
            "there is no window to present the passkey sheet on".into(),
        ));
    };
    let requests = match requests() {
        Ok(requests) => requests,
        Err(error) => return reply.reject(error),
    };

    let previous = ACTIVE.with(|active| active.borrow_mut().take());
    if let Some(previous) = previous {
        unsafe { previous.controller.cancel() };
        previous.delegate.fail(Error::Cancelled);
    }

    let controller = unsafe {
        ASAuthorizationController::initWithAuthorizationRequests(
            ASAuthorizationController::alloc(),
            &NSArray::from_retained_slice(&requests),
        )
    };
    let delegate = Delegate::new(mtm, id, window, reply);
    unsafe {
        controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        controller.setPresentationContextProvider(Some(ProtocolObject::from_ref(&*delegate)));
    }
    ACTIVE.with(|active| {
        *active.borrow_mut() = Some(Active {
            id,
            controller: controller.clone(),
            delegate,
        })
    });
    unsafe { controller.performRequests() };

    if let Some(when) = timeout.and_then(|t| DispatchTime::try_from(t).ok()) {
        let _ = DispatchQueue::main().after(when, move || abort(id, true));
    }
}

struct Pending {
    id: u64,
    done: bool,
}

impl Pending {
    fn new() -> Self {
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            done: false,
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            let id = self.id;
            DispatchQueue::main().exec_async(move || abort(id, false));
        }
    }
}

pub async fn create(
    creation: Creation,
    attachment: Attachment,
    input: Option<SecretInput>,
    anchor: Anchor,
) -> Result<Registration, Error> {
    let (tx, rx) = oneshot::channel();
    let mut pending = Pending::new();
    let id = pending.id;
    DispatchQueue::main().exec_async(move || {
        begin(
            id,
            anchor,
            creation.rp,
            creation.timeout,
            Reply::Create(tx),
            || registration_requests(&creation, attachment, input.as_ref()),
        )
    });
    let result = rx.await.unwrap_or(Err(Error::Cancelled));
    pending.done = true;
    result
}

pub async fn get(request: Request, purpose: Purpose, anchor: Anchor) -> Result<Assertion, Error> {
    let (tx, rx) = oneshot::channel();
    let mut pending = Pending::new();
    let id = pending.id;
    DispatchQueue::main().exec_async(move || {
        begin(
            id,
            anchor,
            request.rp,
            request.timeout,
            Reply::Get(tx),
            || assertion_requests(&request, purpose),
        )
    });
    let result = rx.await.unwrap_or(Err(Error::Cancelled));
    pending.done = true;
    result
}
