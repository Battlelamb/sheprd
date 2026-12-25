#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn rounds_the_original_reading_in_logical_cpus() {
    for (percent, cores, expected) in [
        (10., 32, " · 3/32"),
        (10.9, 32, " · 3/32"),
        (12.5, 20, " · 3/20"),
        (0., 16, " · 0/16"),
        (100., 128, " · 128/128"),
    ] {
        let ratio = CpuRatio::fitting(Some(percent), Some(cores), 7., 100.).unwrap();
        assert_eq!(ratio.label(), expected);
    }
}

#[test]
fn reserves_space_for_full_load_or_omits_the_whole_suffix() {
    for percent in [0., 10., 100.] {
        let ratio = CpuRatio::fitting(Some(percent), Some(32), 7., 56.).unwrap();
        assert_eq!(ratio.width, 56.);
        assert!(CpuRatio::fitting(Some(percent), Some(32), 7., 55.).is_none());
    }
    for (cpu, cores) in [(None, Some(32)), (Some(10.), None), (Some(10.), Some(0))] {
        assert!(CpuRatio::fitting(cpu, cores, 7., 100.).is_none());
    }
}
