//! Read just the home volume. sysinfo retains a CFURL across refreshes,
//! and Core Foundation keeps its resource values until explicitly cleared.

use super::Disk;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSArray, NSNumber, NSURL, NSURLVolumeAvailableCapacityForImportantUsageKey,
    NSURLVolumeAvailableCapacityKey, NSURLVolumeTotalCapacityKey,
};

/// The home directory URL, owned by the load worker.
pub struct HomeDisk {
    home: Option<Retained<NSURL>>,
}

impl HomeDisk {
    pub fn open() -> Self {
        let home = autoreleasepool(|_| {
            sheprd_client::local_path::home_dir().and_then(NSURL::from_directory_path)
        });
        Self { home }
    }

    pub fn sample(&mut self) -> Option<Disk> {
        let home = self.home.as_deref()?;
        autoreleasepool(|_| {
            // The worker has no run loop to evict the previous sample.
            home.removeAllCachedResourceValues();
            // SAFETY: These immutable Foundation keys are available on all
            // supported macOS versions. The bindings expose them as extern statics.
            #[allow(unsafe_code)]
            let (total, important, free) = unsafe {
                (
                    NSURLVolumeTotalCapacityKey,
                    NSURLVolumeAvailableCapacityForImportantUsageKey,
                    NSURLVolumeAvailableCapacityKey,
                )
            };
            let keys = NSArray::from_slice(&[total, important, free]);
            let values = home.resourceValuesForKeys_error(&keys).ok()?;
            let bytes = |key| {
                let value = values.objectForKey(key)?;
                u64::try_from(value.downcast_ref::<NSNumber>()?.as_i64()).ok()
            };
            Disk::from_capacity(bytes(total)?, bytes(important).or_else(|| bytes(free))?)
        })
    }
}

#[cfg(test)]
mod tests;
