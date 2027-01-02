use std::ptr;
use std::time::Duration;

use futures_channel::oneshot;
use windows::Win32::Foundation::{
    ERROR_TIMEOUT, HWND, NTE_EXISTS, NTE_NOT_SUPPORTED, NTE_USER_CANCELLED,
};
use windows::Win32::Networking::WindowsWebServices::{
    WEBAUTHN_API_VERSION_1, WEBAUTHN_API_VERSION_3, WEBAUTHN_API_VERSION_6, WEBAUTHN_ASSERTION,
    WEBAUTHN_ASSERTION_VERSION_3, WEBAUTHN_ASSERTION_VERSION_4,
    WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_DIRECT,
    WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_INDIRECT,
    WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE, WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
    WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM, WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_4,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_4,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6, WEBAUTHN_CLIENT_DATA,
    WEBAUTHN_CLIENT_DATA_CURRENT_VERSION, WEBAUTHN_COSE_CREDENTIAL_PARAMETER,
    WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION, WEBAUTHN_COSE_CREDENTIAL_PARAMETERS,
    WEBAUTHN_CREDENTIAL_ATTESTATION, WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_3,
    WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_5, WEBAUTHN_CREDENTIAL_EX,
    WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION, WEBAUTHN_CREDENTIAL_LIST,
    WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY, WEBAUTHN_CTAP_TRANSPORT_BLE,
    WEBAUTHN_CTAP_TRANSPORT_HYBRID, WEBAUTHN_CTAP_TRANSPORT_INTERNAL, WEBAUTHN_CTAP_TRANSPORT_NFC,
    WEBAUTHN_CTAP_TRANSPORT_USB, WEBAUTHN_HASH_ALGORITHM_SHA_256, WEBAUTHN_HMAC_SECRET_SALT,
    WEBAUTHN_HMAC_SECRET_SALT_VALUES, WEBAUTHN_RP_ENTITY_INFORMATION,
    WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION, WEBAUTHN_USER_ENTITY_INFORMATION,
    WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_PREFERRED,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED, WebAuthNAuthenticatorGetAssertion,
    WebAuthNAuthenticatorMakeCredential, WebAuthNCancelCurrentOperation, WebAuthNFreeAssertion,
    WebAuthNFreeCredentialAttestation, WebAuthNGetApiVersionNumber, WebAuthNGetCancellationId,
    WebAuthNGetErrorName,
};
use windows::core::{GUID, PCWSTR};

use crate::options::{
    Ceremony, Conveyance, Creation, Descriptor, RelyingParty, Request, Requirement, Transport,
    client_data,
};
use crate::response::{Assertion, Prf, Registration, UsedAttachment};
use crate::{Anchor, Attachment, Error, Handle, Purpose, Secret, SecretInput};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

const TRANSPORTS: [(u32, Transport); 5] = [
    (WEBAUTHN_CTAP_TRANSPORT_USB, Transport::Usb),
    (WEBAUTHN_CTAP_TRANSPORT_NFC, Transport::Nfc),
    (WEBAUTHN_CTAP_TRANSPORT_BLE, Transport::Ble),
    (WEBAUTHN_CTAP_TRANSPORT_INTERNAL, Transport::Internal),
    (WEBAUTHN_CTAP_TRANSPORT_HYBRID, Transport::Hybrid),
];

fn api_version() -> u32 {
    unsafe { WebAuthNGetApiVersionNumber() }
}

pub fn supported() -> bool {
    api_version() >= WEBAUTHN_API_VERSION_1
}

pub fn unlock_supported() -> bool {
    api_version() >= WEBAUTHN_API_VERSION_6
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy(data: *const u8, len: u32) -> Vec<u8> {
    if data.is_null() || len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec()
}

fn milliseconds(timeout: Option<Duration>) -> u32 {
    u32::try_from(timeout.unwrap_or(DEFAULT_TIMEOUT).as_millis()).unwrap_or(u32::MAX)
}

fn user_verification(requirement: Requirement) -> u32 {
    match requirement {
        Requirement::Required => WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        Requirement::Preferred => WEBAUTHN_USER_VERIFICATION_REQUIREMENT_PREFERRED,
        Requirement::Discouraged => WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED,
    }
}

fn conveyance(conveyance: Conveyance) -> u32 {
    match conveyance {
        Conveyance::None => WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
        Conveyance::Indirect => WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_INDIRECT,
        Conveyance::Direct | Conveyance::Enterprise => {
            WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_DIRECT
        }
    }
}

fn transport_mask(transports: &[Transport]) -> u32 {
    TRANSPORTS
        .iter()
        .filter(|(_, t)| transports.contains(t))
        .fold(0, |mask, (bit, _)| mask | bit)
}

fn transports(mask: u32) -> Vec<Transport> {
    TRANSPORTS
        .iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, t)| *t)
        .collect()
}

fn used_attachment(mask: u32) -> UsedAttachment {
    if mask & WEBAUTHN_CTAP_TRANSPORT_INTERNAL != 0 {
        UsedAttachment::Platform
    } else {
        UsedAttachment::CrossPlatform
    }
}

fn map_error(error: windows::core::Error) -> Error {
    let code = error.code();
    if code == NTE_USER_CANCELLED {
        return Error::Cancelled;
    }
    if code == NTE_EXISTS {
        return Error::InvalidState;
    }
    if code == NTE_NOT_SUPPORTED {
        return Error::Unsupported;
    }
    if code == ERROR_TIMEOUT.to_hresult() {
        return Error::Timeout;
    }
    let name = unsafe { WebAuthNGetErrorName(code).to_string() }.unwrap_or_default();
    match name.as_str() {
        "NotAllowedError" => Error::NotAllowed,
        "InvalidStateError" => Error::InvalidState,
        "NotSupportedError" => Error::Unsupported,
        "AbortError" => Error::Cancelled,
        _ => Error::Platform(format!("{name} {code}: {}", error.message())),
    }
}

struct CredentialList {
    _ids: Vec<Vec<u8>>,
    _items: Vec<WEBAUTHN_CREDENTIAL_EX>,
    pointers: Vec<*mut WEBAUTHN_CREDENTIAL_EX>,
    list: WEBAUTHN_CREDENTIAL_LIST,
}

impl CredentialList {
    fn new(descriptors: &[Descriptor]) -> Self {
        let mut ids: Vec<Vec<u8>> = descriptors.iter().map(|d| d.id.clone()).collect();
        let mut items: Vec<WEBAUTHN_CREDENTIAL_EX> = descriptors
            .iter()
            .zip(ids.iter_mut())
            .map(|(descriptor, id)| WEBAUTHN_CREDENTIAL_EX {
                dwVersion: WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION,
                cbId: id.len() as u32,
                pbId: id.as_mut_ptr(),
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
                dwTransports: transport_mask(&descriptor.transports),
            })
            .collect();
        let mut pointers: Vec<*mut WEBAUTHN_CREDENTIAL_EX> =
            items.iter_mut().map(|item| item as *mut _).collect();
        let list = WEBAUTHN_CREDENTIAL_LIST {
            cCredentials: pointers.len() as u32,
            ppCredentials: pointers.as_mut_ptr(),
        };
        Self {
            _ids: ids,
            _items: items,
            pointers,
            list,
        }
    }

    fn as_mut_ptr(&mut self) -> *mut WEBAUTHN_CREDENTIAL_LIST {
        if self.pointers.is_empty() {
            ptr::null_mut()
        } else {
            &raw mut self.list
        }
    }
}

struct ClientData {
    bytes: Vec<u8>,
    raw: WEBAUTHN_CLIENT_DATA,
}

impl ClientData {
    fn new(ceremony: Ceremony, rp: RelyingParty, challenge: &[u8]) -> Self {
        let mut bytes = client_data(ceremony, rp, challenge);
        let raw = WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: bytes.len() as u32,
            pbClientDataJSON: bytes.as_mut_ptr(),
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        };
        Self { bytes, raw }
    }
}

struct OwnedAttestation(*mut WEBAUTHN_CREDENTIAL_ATTESTATION);

impl Drop for OwnedAttestation {
    fn drop(&mut self) {
        unsafe { WebAuthNFreeCredentialAttestation(Some(self.0)) };
    }
}

struct OwnedAssertion(*mut WEBAUTHN_ASSERTION);

impl Drop for OwnedAssertion {
    fn drop(&mut self) {
        unsafe { WebAuthNFreeAssertion(self.0) };
    }
}

fn make_credential(
    hwnd: isize,
    creation: &Creation,
    attachment: Attachment,
    unlock: bool,
    mut cancellation: Option<GUID>,
) -> Result<Registration, Error> {
    let rp_id = wide(creation.rp.id());
    let rp_name = wide(if creation.rp_name.is_empty() {
        creation.rp.id()
    } else {
        &creation.rp_name
    });
    let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
        pwszId: PCWSTR(rp_id.as_ptr()),
        pwszName: PCWSTR(rp_name.as_ptr()),
        pwszIcon: PCWSTR::null(),
    };

    let mut user_id = creation.user_id.clone();
    let user_name = wide(&creation.user_name);
    let display_name = wide(&creation.user_display_name);
    let user = WEBAUTHN_USER_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
        cbId: user_id.len() as u32,
        pbId: user_id.as_mut_ptr(),
        pwszName: PCWSTR(user_name.as_ptr()),
        pwszIcon: PCWSTR::null(),
        pwszDisplayName: PCWSTR(display_name.as_ptr()),
    };

    let mut parameters: Vec<WEBAUTHN_COSE_CREDENTIAL_PARAMETER> = creation
        .algorithms
        .iter()
        .map(|alg| WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
            dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            lAlg: *alg,
        })
        .collect();
    let cose = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
        cCredentialParameters: parameters.len() as u32,
        pCredentialParameters: parameters.as_mut_ptr(),
    };

    let client = ClientData::new(Ceremony::Create, creation.rp, &creation.challenge);
    let mut exclude = CredentialList::new(&creation.exclude);

    let modern = api_version() >= WEBAUTHN_API_VERSION_3;
    let mut options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
        dwVersion: if unlock {
            WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6
        } else if modern {
            WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_4
        } else {
            WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3
        },
        dwTimeoutMilliseconds: milliseconds(creation.timeout),
        dwAuthenticatorAttachment: match attachment {
            Attachment::Platform => WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
            Attachment::CrossPlatform => WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
            Attachment::Any => WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
        },
        bRequireResidentKey: (creation.resident_key == Requirement::Required).into(),
        dwUserVerificationRequirement: user_verification(creation.user_verification),
        dwAttestationConveyancePreference: conveyance(creation.attestation),
        pCancellationId: cancellation
            .as_mut()
            .map_or(ptr::null_mut(), |id| id as *mut GUID),
        pExcludeCredentialList: exclude.as_mut_ptr(),
        ..Default::default()
    };
    if modern {
        options.bPreferResidentKey = (creation.resident_key == Requirement::Preferred).into();
    }
    options.bEnablePrf = unlock.into();

    let attestation = unsafe {
        WebAuthNAuthenticatorMakeCredential(
            HWND(hwnd as _),
            &rp,
            &user,
            &cose,
            &client.raw,
            Some(&raw const options),
        )
    }
    .map_err(map_error)?;
    let attestation = OwnedAttestation(attestation);
    let raw = unsafe { attestation.0.as_ref() }
        .ok_or_else(|| Error::Platform("the authenticator returned no attestation".into()))?;
    let used = if raw.dwVersion >= WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_3 {
        raw.dwUsedTransport
    } else {
        0
    };
    Ok(Registration {
        credential_id: copy(raw.pbCredentialId, raw.cbCredentialId),
        client_data_json: client.bytes.clone(),
        attestation_object: copy(raw.pbAttestationObject, raw.cbAttestationObject),
        transports: transports(used),
        attachment: (used != 0).then(|| used_attachment(used)),
        prf: Prf {
            refused: unlock
                && raw.dwVersion >= WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_5
                && !raw.bPrfEnabled.as_bool(),
            secret: None,
        },
    })
}

fn get_assertion(
    hwnd: isize,
    request: &Request,
    purpose: Purpose,
    mut cancellation: Option<GUID>,
) -> Result<Assertion, Error> {
    let rp_id = wide(request.rp.id());
    let client = ClientData::new(Ceremony::Get, request.rp, &request.challenge);
    let mut allow = CredentialList::new(&request.allow);
    let mut input = match purpose {
        Purpose::Unlock(input) => input,
        Purpose::Confirm => None,
    };
    let mut salt = input.as_mut().map(|input| WEBAUTHN_HMAC_SECRET_SALT {
        cbFirst: input.len() as u32,
        pbFirst: input.as_mut_ptr(),
        ..Default::default()
    });
    let mut salts = salt.as_mut().map(|salt| WEBAUTHN_HMAC_SECRET_SALT_VALUES {
        pGlobalHmacSalt: salt,
        ..Default::default()
    });
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: if salts.is_some() {
            WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6
        } else {
            WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_4
        },
        pHmacSecretSaltValues: salts
            .as_mut()
            .map_or(ptr::null_mut(), |salts| salts as *mut _),
        dwTimeoutMilliseconds: milliseconds(request.timeout),
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
        dwUserVerificationRequirement: user_verification(request.user_verification),
        pCancellationId: cancellation
            .as_mut()
            .map_or(ptr::null_mut(), |id| id as *mut GUID),
        pAllowCredentialList: allow.as_mut_ptr(),
        ..Default::default()
    };

    let assertion = unsafe {
        WebAuthNAuthenticatorGetAssertion(
            HWND(hwnd as _),
            PCWSTR(rp_id.as_ptr()),
            &client.raw,
            Some(&raw const options),
        )
    }
    .map_err(map_error)?;
    let assertion = OwnedAssertion(assertion);
    let raw = unsafe { assertion.0.as_ref() }
        .ok_or_else(|| Error::Platform("the authenticator returned no assertion".into()))?;
    let used = if raw.dwVersion >= WEBAUTHN_ASSERTION_VERSION_4 {
        raw.dwUsedTransport
    } else {
        0
    };
    let secret = if salts.is_some() && raw.dwVersion >= WEBAUTHN_ASSERTION_VERSION_3 {
        unsafe { raw.pHmacSecret.as_ref() }
            .and_then(|values| Secret::new(copy(values.pbFirst, values.cbFirst)))
    } else {
        None
    };
    Ok(Assertion {
        credential_id: copy(raw.Credential.pbId, raw.Credential.cbId),
        client_data_json: client.bytes.clone(),
        authenticator_data: copy(raw.pbAuthenticatorData, raw.cbAuthenticatorData),
        signature: copy(raw.pbSignature, raw.cbSignature),
        user_handle: Some(copy(raw.pbUserId, raw.cbUserId)),
        attachment: (used != 0).then(|| used_attachment(used)),
        secret,
    })
}

fn window(anchor: Anchor) -> Result<isize, Error> {
    match anchor.0 {
        Handle::Win32(hwnd) => Ok(hwnd),
        Handle::Detached => Err(Error::Platform(
            "there is no window to present the security prompt on".into(),
        )),
    }
}

struct Pending {
    id: Option<GUID>,
    done: bool,
}

impl Pending {
    fn new() -> Self {
        Self {
            id: unsafe { WebAuthNGetCancellationId() }.ok(),
            done: false,
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let (false, Some(id)) = (self.done, self.id.as_ref()) {
            let _ = unsafe { WebAuthNCancelCurrentOperation(id) };
        }
    }
}

async fn run<T: Send + 'static>(
    work: impl FnOnce(Option<GUID>) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let mut pending = Pending::new();
    let id = pending.id;
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("webauthn".into())
        .spawn(move || {
            let _ = tx.send(work(id));
        })
        .map_err(|err| Error::Platform(err.to_string()))?;
    let result = rx.await.unwrap_or(Err(Error::Cancelled));
    pending.done = true;
    result
}

pub async fn create(
    creation: Creation,
    attachment: Attachment,
    input: Option<SecretInput>,
    anchor: Anchor,
) -> Result<Registration, Error> {
    let hwnd = window(anchor)?;
    let unlock = input.is_some();
    run(move |id| make_credential(hwnd, &creation, attachment, unlock, id)).await
}

pub async fn get(request: Request, purpose: Purpose, anchor: Anchor) -> Result<Assertion, Error> {
    let hwnd = window(anchor)?;
    run(move |id| get_assertion(hwnd, &request, purpose, id)).await
}
