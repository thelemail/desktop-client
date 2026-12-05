use std::ffi::CString;
use std::sync::OnceLock;

use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{Encode, ffi, sel};
use objc2_foundation::{NSUserActivity, NSUserActivityTypeBrowsingWeb};

type ContinueActivity =
    extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject) -> Bool;

static OPENED: OnceLock<async_channel::Sender<String>> = OnceLock::new();

pub fn install() -> async_channel::Receiver<String> {
    let (tx, rx) = async_channel::unbounded();
    if OPENED.set(tx).is_err() {
        return rx;
    }
    let Some(class) = AnyClass::get(c"GPUIApplicationDelegate") else {
        tracing::warn!("universal links: the application delegate class is missing");
        return rx;
    };
    let Ok(types) = CString::new(format!("{}@:@@@", Bool::ENCODING)) else {
        return rx;
    };
    let handler: ContinueActivity = continue_activity;
    let added = unsafe {
        let imp = std::mem::transmute::<ContinueActivity, Imp>(handler);
        ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            sel!(application:continueUserActivity:restorationHandler:),
            imp,
            types.as_ptr(),
        )
    };
    if !added.as_bool() {
        tracing::warn!("universal links: the delegate already handles user activities");
    }
    rx
}

extern "C-unwind" fn continue_activity(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
    activity: *mut AnyObject,
    _: *mut AnyObject,
) -> Bool {
    let Some(activity) = (unsafe { activity.cast::<NSUserActivity>().as_ref() }) else {
        return Bool::NO;
    };
    if !activity
        .activityType()
        .isEqualToString(unsafe { NSUserActivityTypeBrowsingWeb })
    {
        return Bool::NO;
    }
    let Some(url) = activity.webpageURL().and_then(|url| url.absoluteString()) else {
        return Bool::NO;
    };
    match OPENED.get() {
        Some(tx) => Bool::new(tx.try_send(url.to_string()).is_ok()),
        None => Bool::NO,
    }
}
