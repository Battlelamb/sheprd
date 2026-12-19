//! The user's login session.
#![allow(unsafe_code)]

use objc2_core_graphics::CGSessionCopyCurrentDictionary;
use objc2_foundation::{NSDictionary, NSNumber, NSString, ns_string};

/// Whether the screen is locked. A session that cannot be read counts as
/// unlocked.
pub(super) fn is_locked() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else {
        return false;
    };
    // SAFETY: `CFDictionary` is toll-free bridged to `NSDictionary`, `session`
    // outlives the borrow, and the window server keys it with strings.
    let session: &NSDictionary<NSString> = unsafe { &*(&raw const *session).cast() };
    locked(session)
}

fn locked(session: &NSDictionary<NSString>) -> bool {
    session
        .objectForKey(ns_string!("CGSSessionScreenIsLocked"))
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .is_some_and(|value| value.boolValue())
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::{rc::Retained, runtime::AnyObject};

    fn session(value: Option<Retained<AnyObject>>) -> Retained<NSDictionary<NSString>> {
        value.map_or_else(NSDictionary::new, |value| {
            NSDictionary::from_retained_objects(&[ns_string!("CGSSessionScreenIsLocked")], &[value])
        })
    }

    #[test]
    fn only_a_session_that_says_so_is_locked() {
        let number = |on| {
            Some(Retained::into_super(Retained::into_super(
                Retained::into_super(NSNumber::new_bool(on)),
            )))
        };
        assert!(locked(&session(number(true))));
        assert!(!locked(&session(number(false))));
        // The key is there only while the screen is locked.
        assert!(!locked(&session(None)));
    }
}
