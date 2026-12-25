use super::*;
use objc2_foundation::NSString;

#[test]
#[allow(clippy::unwrap_used)]
fn each_sample_discards_cached_volume_values() {
    autoreleasepool(|_| {
        let home = NSURL::from_directory_path(std::env::temp_dir()).unwrap();
        let mut disk = HomeDisk {
            home: Some(home.clone()),
        };
        assert!(disk.sample().is_some());

        // Mark the same URL's cache without relying on free space changing
        // on a shared CI volume or overriding a system-defined key.
        let marker = NSString::from_str("org.sheprd.tests.disk");
        let keys = NSArray::from_slice(&[&*marker]);
        let cached = || {
            home.resourceValuesForKeys_error(&keys)
                .ok()?
                .objectForKey(&marker)
        };
        // SAFETY: The app-defined marker holds an NSString, read only as an object.
        #[allow(unsafe_code)]
        unsafe {
            home.setTemporaryResourceValue_forKey(Some(&marker), &marker);
        }
        assert!(cached().is_some());
        assert!(disk.sample().is_some());
        assert!(cached().is_none());
    });
}
