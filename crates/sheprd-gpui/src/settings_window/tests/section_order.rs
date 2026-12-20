//! The Settings sidebar starts with General, runs cluster by cluster, gives
//! Virtual Macs and Fleet their own top-level panes, and owns every addressable
//! Settings section.
use super::*;

#[test]
fn panes_run_cluster_by_cluster_and_own_every_section() {
    assert_eq!(Pane::ALL.first(), Some(&Pane::General));
    assert_eq!(Pane::General.nav_item(), 0);
    let clusters: Vec<_> = Pane::ALL.iter().map(|pane| pane.cluster()).collect();
    let mut sorted = clusters.clone();
    sorted.sort();
    assert_eq!(clusters, sorted);
    for &section in Section::ALL {
        assert!(
            Pane::ALL.contains(&section.pane()),
            "{section:?} maps to a pane outside Pane::ALL"
        );
    }
    let mut prev_item = None;
    for &pane in Pane::ALL {
        let item = pane.nav_item();
        if let Some(prev) = prev_item {
            assert!(item > prev, "{pane:?} nav_item must increase");
        }
        prev_item = Some(item);
    }

    #[cfg(feature = "cloud")]
    {
        assert_eq!(Section::CloudDevices.pane(), Pane::Cloud);
        assert!(Section::CloudDevices.is_pane_root());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        assert_eq!(Section::Machines.pane(), Pane::Machines);
        assert!(Section::Machines.is_pane_root());
        assert!(Pane::ALL.contains(&Pane::Machines));
    }
    assert_eq!(Section::Sound.pane(), Pane::Sound);
    assert_eq!(Section::Voice.pane(), Pane::Voice);
    assert!(Section::Voice.is_pane_root());
    assert!(Pane::ALL.contains(&Pane::Voice));
    let sound_pos = Pane::ALL.iter().position(|p| *p == Pane::Sound).unwrap();
    let voice_pos = Pane::ALL.iter().position(|p| *p == Pane::Voice).unwrap();
    assert_eq!(voice_pos, sound_pos + 1, "Voice sits directly beside Sound");
    assert_eq!(Section::RemoteControl.pane(), Pane::Remote);
    assert!(Section::RemoteControl.is_pane_root());
    assert_eq!(Section::Fleet.pane(), Pane::Fleet);
    assert!(Section::Fleet.is_pane_root());
    assert!(Pane::ALL.contains(&Pane::Fleet));
}
