use super::*;
use std::{fs, path::Path};

fn write_supply(root: &Path, name: &str, attrs: &[(&str, &str)]) {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("create {dir:?}: {error}"));
    for (file, contents) in attrs {
        fs::write(dir.join(file), contents)
            .unwrap_or_else(|error| panic!("write {name}/{file}: {error}"));
    }
}

#[gpui::test]
fn motion_stands_still_for_the_system_or_the_power(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        set_policy(StillMotion::Auto, cx);
        set_system(false, cx);
        set_power(Power::default(), cx);
        assert!(!cx.reduce_motion(), "plugged in");

        set_power(
            Power {
                on_battery: true,
                low_power: false,
            },
            cx,
        );
        assert!(cx.reduce_motion(), "on battery");

        set_power(
            Power {
                on_battery: false,
                low_power: true,
            },
            cx,
        );
        assert!(cx.reduce_motion(), "in power saver / low power mode");

        set_power(Power::default(), cx);
        assert!(!cx.reduce_motion(), "back on AC and balanced");

        set_power(
            Power {
                on_battery: true,
                low_power: true,
            },
            cx,
        );
        set_policy(StillMotion::Never, cx);
        assert!(!cx.reduce_motion(), "never for power");

        set_system(true, cx);
        assert!(cx.reduce_motion(), "the system still asks");

        set_system(false, cx);
        assert!(!cx.reduce_motion(), "system off and never for power");

        set_policy(StillMotion::Always, cx);
        set_power(Power::default(), cx);
        assert!(cx.reduce_motion(), "always");
    });
}

#[test]
fn motion_still_transitions_cover_every_combination() {
    let mut motion = Motion::default();
    assert!(!motion.still());

    // System reduce motion overrides Never policy.
    motion.policy = StillMotion::Never;
    motion.system = true;
    assert!(motion.still());

    // Auto responds to either on_battery or low_power.
    motion.system = false;
    motion.policy = StillMotion::Auto;
    assert!(!motion.still());
    motion.power.low_power = true;
    assert!(motion.still());
    motion.power.low_power = false;
    motion.power.on_battery = true;
    assert!(motion.still());

    // Always stills motion even on AC without low power or system reduce motion.
    motion.power = Power::default();
    motion.policy = StillMotion::Always;
    assert!(motion.still());
}

#[test]
fn sysfs_desktop_without_battery_is_not_on_battery() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    // Missing directory.
    assert!(!sysfs::on_battery(&dir.path().join("missing")));
    // Empty directory.
    assert!(!sysfs::on_battery(dir.path()));
    // Mains online without battery.
    write_supply(
        dir.path(),
        "ACAD",
        &[("type", "Mains\n"), ("online", "1\n")],
    );
    assert!(!sysfs::on_battery(dir.path()));
    // Mains offline without battery (still a desktop / no battery present).
    write_supply(
        dir.path(),
        "ACAD",
        &[("type", "Mains\n"), ("online", "0\n")],
    );
    assert!(!sysfs::on_battery(dir.path()));
}

#[test]
fn sysfs_laptop_plugged_in_and_unplugged() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    write_supply(dir.path(), "AC", &[("type", "Mains\n"), ("online", "1\n")]);
    write_supply(
        dir.path(),
        "BAT0",
        &[("type", "Battery\n"), ("status", "Charging\n")],
    );
    assert!(!sysfs::on_battery(dir.path()), "AC online + Charging");

    write_supply(
        dir.path(),
        "BAT0",
        &[("type", "Battery\n"), ("status", "Full\n")],
    );
    assert!(!sysfs::on_battery(dir.path()), "AC online + Full");

    // Unplugged: Mains offline and battery discharging.
    write_supply(dir.path(), "AC", &[("type", "Mains\n"), ("online", "0\n")]);
    write_supply(
        dir.path(),
        "BAT0",
        &[("type", "Battery\n"), ("status", "Discharging\n")],
    );
    assert!(sysfs::on_battery(dir.path()), "AC offline + Discharging");

    // Unplugged with unknown/missing status: battery present + no online mains => on battery.
    write_supply(
        dir.path(),
        "BAT0",
        &[("type", "Battery\n"), ("status", "Unknown\n")],
    );
    assert!(sysfs::on_battery(dir.path()), "AC offline + Unknown status");
}

#[test]
fn sysfs_discharging_battery_counts_even_with_mains_online() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    write_supply(dir.path(), "AC", &[("type", "Mains\n"), ("online", "1\n")]);
    write_supply(
        dir.path(),
        "BAT0",
        &[("type", "Battery\n"), ("status", "Discharging\n")],
    );
    assert!(sysfs::on_battery(dir.path()));
}

#[test]
fn sysfs_usb_and_usb_c_charging_count_as_external_power() {
    for usb_type in ["USB\n", "USB_C\n", "USB_PD\n"] {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
        write_supply(
            dir.path(),
            "ucsi-source-psy-USBC000-001",
            &[("type", usb_type), ("online", "1\n")],
        );
        write_supply(
            dir.path(),
            "BAT0",
            &[("type", "Battery\n"), ("status", "Charging\n")],
        );
        assert!(
            !sysfs::on_battery(dir.path()),
            "online {usb_type} + Charging"
        );

        write_supply(
            dir.path(),
            "BAT0",
            &[("type", "Battery\n"), ("status", "Full\n")],
        );
        assert!(!sysfs::on_battery(dir.path()), "online {usb_type} + Full");

        // Unplugged USB-C charger with unknown battery status => on battery.
        write_supply(
            dir.path(),
            "ucsi-source-psy-USBC000-001",
            &[("type", usb_type), ("online", "0\n")],
        );
        write_supply(
            dir.path(),
            "BAT0",
            &[("type", "Battery\n"), ("status", "Unknown\n")],
        );
        assert!(sysfs::on_battery(dir.path()), "offline {usb_type}");
    }
}

#[test]
fn sysfs_multiple_mains_absent_and_peripheral_batteries() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    // One offline mains + one online mains + charging battery => plugged in.
    write_supply(dir.path(), "AC0", &[("type", "Mains\n"), ("online", "0\n")]);
    write_supply(dir.path(), "AC1", &[("type", "Mains\n"), ("online", "1\n")]);
    write_supply(
        dir.path(),
        "BAT0",
        &[
            ("type", "Battery\n"),
            ("present", "1\n"),
            ("status", "Not charging\n"),
        ],
    );
    assert!(!sysfs::on_battery(dir.path()));

    // Peripheral device battery (mouse/keyboard) must not count as laptop battery.
    let desktop = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    write_supply(
        desktop.path(),
        "hidpp_battery_0",
        &[
            ("type", "Battery\n"),
            ("scope", "Device\n"),
            ("status", "Discharging\n"),
        ],
    );
    assert!(!sysfs::on_battery(desktop.path()));

    // Empty battery bay (`present == "0"`) with offline mains must not count.
    let empty_bay = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    write_supply(
        empty_bay.path(),
        "AC",
        &[("type", "Mains\n"), ("online", "0\n")],
    );
    write_supply(
        empty_bay.path(),
        "BAT1",
        &[("type", "Battery\n"), ("present", "0\n")],
    );
    assert!(!sysfs::on_battery(empty_bay.path()));
}

#[test]
fn sysfs_platform_profile_and_power_saver_strings() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"));
    let profile = dir.path().join("platform_profile");
    assert!(!sysfs::platform_profile_low_power(&profile));

    fs::write(&profile, "low-power\n").unwrap_or_else(|error| panic!("write: {error}"));
    assert!(sysfs::platform_profile_low_power(&profile));

    fs::write(&profile, "balanced\n").unwrap_or_else(|error| panic!("write: {error}"));
    assert!(!sysfs::platform_profile_low_power(&profile));

    fs::write(&profile, "performance\n").unwrap_or_else(|error| panic!("write: {error}"));
    assert!(!sysfs::platform_profile_low_power(&profile));

    assert!(sysfs::is_power_saver_profile("power-saver"));
    assert!(sysfs::is_power_saver_profile(" power-saver \n"));
    assert!(!sysfs::is_power_saver_profile("balanced"));
    assert!(!sysfs::is_power_saver_profile("performance"));
    assert!(!sysfs::is_power_saver_profile(""));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_power_profiles_variant_parsing_and_live_sysfs_smoke() {
    use oo7::zbus::zvariant::Value;

    assert_eq!(
        linux::parse_active_profile(&Value::from("power-saver")),
        Some("power-saver".to_owned())
    );
    let nested = Value::Value(Box::new(Value::from("balanced")));
    assert_eq!(
        linux::parse_active_profile(&nested),
        Some("balanced".to_owned())
    );
    assert_eq!(linux::parse_active_profile(&Value::from(0_u32)), None);

    // Live host sysfs smoke check: answers without panicking whether or not
    // this machine has a battery or ACPI platform profile.
    let _ = sysfs::on_battery(Path::new(sysfs::POWER_SUPPLY_DIR));
    let _ = sysfs::platform_profile_low_power(Path::new(sysfs::PLATFORM_PROFILE_PATH));
}

/// Reading the power answers on any machine, battery or none.
#[cfg(target_os = "macos")]
#[test]
fn the_power_reads() {
    let _ = macos::read();
}

#[gpui::test]
fn the_reason_names_what_stills_motion(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        assert_eq!(still_reason(cx), None, "nothing read yet");
        set_policy(StillMotion::Auto, cx);
        set_system(false, cx);
        set_power(Power::default(), cx);
        assert_eq!(still_reason(cx), None, "plugged in");

        set_power(
            Power {
                on_battery: false,
                low_power: true,
            },
            cx,
        );
        assert_eq!(still_reason(cx), Some(Still::LowPower));

        set_power(
            Power {
                on_battery: true,
                low_power: false,
            },
            cx,
        );
        assert_eq!(still_reason(cx), Some(Still::Battery));

        set_policy(StillMotion::Always, cx);
        assert_eq!(still_reason(cx), Some(Still::Always));

        set_system(true, cx);
        assert_eq!(still_reason(cx), Some(Still::System), "the system first");

        set_system(false, cx);
        set_policy(StillMotion::Never, cx);
        assert_eq!(still_reason(cx), None, "never for power");
    });
}
