//! Who may use the service. Its machines' screens and keyboards are the
//! user's, so a released service answers only programs signed by its own
//! team. A local build is signed by nobody in particular, and has no team to
//! hold its callers to.
#![allow(unsafe_code)]

use crate::{Error, Result};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSString, ns_string};
use std::ffi::{CStr, CString, c_char, c_int, c_void};

/// `kSecCSSigningInformation`.
const SIGNING_INFORMATION: u32 = 1 << 1;
/// `RTLD_DEFAULT`.
const ANY_IMAGE: *mut c_void = -2_isize as *mut c_void;
/// Since macOS 14.4. It judges the running program, where a requirement in
/// words may read its file, which an update has replaced.
const SAME_TEAM: &CStr = c"xpc_connection_set_peer_team_identity_requirement";

type SameTeam = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopySelf(flags: u32, code: *mut *mut AnyObject) -> i32;
    fn SecCodeCopySigningInformation(
        code: *const AnyObject,
        flags: u32,
        information: *mut *mut AnyObject,
    ) -> i32;
}

unsafe extern "C" {
    fn dlsym(image: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn xpc_connection_set_peer_code_signing_requirement(
        connection: *mut c_void,
        requirement: *const c_char,
    ) -> c_int;
}

/// The team that signed this program, if one did.
pub(crate) fn own_team() -> Result<Option<String>> {
    let failed =
        |status| Error::Framework(format!("Cannot read the service's signature ({status})"));
    let (mut code, mut information) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: each call fills its pointer with an object owned here, or
    // fails. Both are toll-free bridged or opaque Core Foundation objects.
    let information = unsafe {
        let status = SecCodeCopySelf(0, &mut code);
        let code = Retained::from_raw(code).filter(|_| status == 0);
        let code = code.ok_or_else(|| failed(status))?;
        let status = SecCodeCopySigningInformation(&*code, SIGNING_INFORMATION, &mut information);
        let information: Option<Retained<NSDictionary<NSString>>> =
            Retained::from_raw(information.cast());
        information
            .filter(|_| status == 0)
            .ok_or_else(|| failed(status))?
    };
    // `kSecCodeInfoTeamIdentifier`.
    Ok(information
        .objectForKey(ns_string!("teamid"))
        .and_then(|team| team.downcast::<NSString>().ok())
        .map(|team| team.to_string()))
}

/// What a program signed by `team` satisfies, in words.
fn requirement(team: &str) -> Result<CString> {
    if team.is_empty() || !team.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(Error::Framework("Unexpected team identifier".to_owned()));
    }
    CString::new(format!(
        "anchor apple generic and certificate leaf[subject.OU] = \"{team}\""
    ))
    .map_err(|_| Error::Lost)
}

/// Has XPC drop whatever reaches `listener` from a program `team`, this
/// program's own, did not sign.
///
/// # Safety
///
/// `listener` is a live XPC connection that was not resumed yet.
pub(crate) unsafe fn require(listener: *mut c_void, team: &str) -> Result<()> {
    let requirement = requirement(team)?;
    // SAFETY: the symbol, where there is one, has this signature, and takes
    // no signing identifier. XPC copies the requirement.
    let status = unsafe {
        let same_team = dlsym(ANY_IMAGE, SAME_TEAM.as_ptr());
        if same_team.is_null() {
            xpc_connection_set_peer_code_signing_requirement(listener, requirement.as_ptr())
        } else {
            std::mem::transmute::<*mut c_void, SameTeam>(same_team)(listener, std::ptr::null())
        }
    };
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Framework(format!(
            "Cannot restrict who uses the service ({status})"
        )))
    }
}

#[cfg(test)]
mod tests;
