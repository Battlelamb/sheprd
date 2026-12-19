#![allow(clippy::unwrap_used)]

use super::*;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecRequirementCreateWithString(
        text: *const AnyObject,
        flags: u32,
        requirement: *mut *mut AnyObject,
    ) -> i32;
}

#[test]
fn a_local_build_has_no_team() {
    assert_eq!(own_team().unwrap(), None);
}

#[test]
fn the_requirement_is_one_macos_reads() {
    let text = requirement("ABCDE12345").unwrap();
    let text = NSString::from_str(text.to_str().unwrap());
    let mut parsed = std::ptr::null_mut();
    // SAFETY: a string, toll-free bridged, and a pointer to fill.
    let status = unsafe {
        let text: *const NSString = &*text;
        SecRequirementCreateWithString(text.cast(), 0, &mut parsed)
    };
    // SAFETY: an object owned here, or null.
    let parsed = unsafe { Retained::from_raw(parsed) };
    assert_eq!(status, 0);
    assert!(parsed.is_some());
}

#[test]
fn a_team_cannot_widen_the_requirement() {
    assert!(requirement("").is_err());
    assert!(requirement("A\" or anchor apple or \"").is_err());
}
