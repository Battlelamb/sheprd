use super::*;

#[test]
fn available_space_is_bounded_by_a_nonzero_total() {
    assert_eq!(Disk::from_capacity(0, 12), None);
    assert_eq!(
        Disk::from_capacity(10, 12),
        Some(Disk {
            total: 10,
            available: 10
        })
    );
    assert_eq!(
        Disk::from_capacity(10, 0),
        Some(Disk {
            total: 10,
            available: 0
        })
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_home_volume_is_the_deepest_mount_holding_home() {
    use std::path::Path;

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
