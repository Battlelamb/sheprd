use super::*;

fn desktop(wayland: Option<&str>, x11: Option<&str>) -> gpui::GraphicalEnvironment {
    gpui::GraphicalEnvironment {
        wayland_display: wayland.map(Into::into),
        x11_display: x11.map(Into::into),
        xdg_runtime_dir: Some("/run/user/1000".into()),
        ..Default::default()
    }
}

#[test]
fn xwayland_requires_opt_in_and_a_working_gtk_display() {
    let env = desktop(Some("wayland-0"), Some(":1"));
    assert!(x11_environment(env.clone(), false, false, || panic!("unexpected GTK")).is_none());
    assert!(x11_environment(env.clone(), true, false, || false).is_none());
    let selected = x11_environment(env.clone(), true, false, || true).unwrap();
    assert_eq!(selected.wayland_display, None);
    assert_eq!(selected.x11_display, env.x11_display);
    assert_eq!(selected.xdg_runtime_dir, env.xdg_runtime_dir);
}

#[test]
fn x11_needs_no_opt_in_and_missing_displays_never_start_gtk() {
    for wayland in [None, Some("")] {
        let env = desktop(wayland, Some(":0"));
        assert!(x11_environment(env, false, false, || true).is_some());
    }
    for x11 in [None, Some("")] {
        let env = desktop(Some("wayland-0"), x11);
        assert!(x11_environment(env, true, false, || panic!("unexpected GTK")).is_none());
    }
    let env = desktop(Some("wayland-0"), Some(":0"));
    assert!(x11_environment(env, true, true, || panic!("unexpected GTK")).is_none());
}
