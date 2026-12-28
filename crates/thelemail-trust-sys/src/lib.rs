#![no_std]
#![allow(non_snake_case)]

#[cfg(all(feature = "devroot", not(debug_assertions)))]
compile_error!("the devroot trust build accepts any directory root and must not be released");

use core::ffi::c_char;

#[cfg_attr(windows, link(name = "thelemail_trust", kind = "raw-dylib"))]
unsafe extern "C" {
    pub fn ThelemailOpaque(request: *const c_char) -> *mut c_char;
    pub fn ThelemailSession(request: *const c_char) -> *mut c_char;
    pub fn ThelemailMail(request: *const c_char) -> *mut c_char;
    pub fn ThelemailKeys(request: *const c_char) -> *mut c_char;
    pub fn ThelemailTrust(request: *const c_char) -> *mut c_char;
    pub fn ThelemailPolicy(request: *const c_char) -> *mut c_char;
    pub fn ThelemailProof(request: *const c_char) -> *mut c_char;
    pub fn ThelemailSearch(request: *const c_char) -> *mut c_char;
    pub fn ThelemailTlogIndex(request: *const c_char) -> *mut c_char;
    pub fn ThelemailFreeCString(response: *mut c_char);
    #[cfg(feature = "testkit")]
    pub fn ThelemailTestkit(request: *const c_char) -> *mut c_char;
}
