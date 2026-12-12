//! Home volume readings shared by the desktop and the remote control daemon.

/// The filesystem holding the user's home directory, where checkouts live:
/// space left to the user and the whole volume, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Disk {
    pub available: u64,
    pub total: u64,
}

impl Disk {
    pub fn used_percent(self) -> f32 {
        if self.total == 0 {
            return 0.;
        }
        let used = self.total.saturating_sub(self.available);
        (used as f64 / self.total as f64 * 100.).clamp(0., 100.) as f32
    }
}

/// This machine's volume holding the home directory, found once: listing every
/// mount on each sample would also touch slow network mounts.
pub struct HomeDisk {
    disks: sysinfo::Disks,
    index: Option<usize>,
}

impl HomeDisk {
    pub fn open() -> Self {
        let disks = sysinfo::Disks::new_with_refreshed_list_specifics(
            sysinfo::DiskRefreshKind::nothing().with_storage(),
        );
        let index = sheprd_client::local_path::home_dir().and_then(|home| {
            home_volume(&home, disks.list().iter().map(sysinfo::Disk::mount_point))
        });
        Self { disks, index }
    }

    pub fn sample(&mut self) -> Option<Disk> {
        let disk = self.disks.list_mut().get_mut(self.index?)?;
        if !disk.refresh_specifics(sysinfo::DiskRefreshKind::nothing().with_storage()) {
            return None;
        }
        Some(Disk {
            available: disk.available_space().min(disk.total_space()),
            total: disk.total_space(),
        })
        .filter(|disk| disk.total > 0)
    }
}

/// The index of the mount point holding `home`: the longest one it lies under.
fn home_volume<'a>(
    home: &std::path::Path,
    mounts: impl IntoIterator<Item = &'a std::path::Path>,
) -> Option<usize> {
    mounts
        .into_iter()
        .enumerate()
        .filter(|(_, mount)| home.starts_with(mount))
        .max_by_key(|(_, mount)| mount.as_os_str().len())
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use crate::disk::home_volume;
    use std::path::Path;

    #[test]
    fn the_home_volume_is_the_deepest_mount_holding_home() {
        let mounts = [
            Path::new("/"),
            Path::new("/home"),
            Path::new("/home2"),
            Path::new("/boot"),
        ];
        assert_eq!(home_volume(Path::new("/home/penso"), mounts), Some(1));
        assert_eq!(home_volume(Path::new("/Users/penso"), mounts), Some(0));
        assert_eq!(
            home_volume(Path::new("/Users/penso"), [Path::new("/Volumes/USB")]),
            None
        );
    }
}
