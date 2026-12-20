#[allow(clippy::expect_used)]
mod suite {
    use super::super::*;

    #[test]
    fn explicit_env_wins_over_xdg_and_home() {
        let path = default_socket_path_with(|name| match name {
            SOCKET_ENV => Some(OsString::from("/tmp/custom-broker.sock")),
            "XDG_STATE_HOME" => Some(OsString::from("/tmp/xdg")),
            "HOME" => Some(OsString::from("/Users/alice")),
            _ => None,
        })
        .expect("resolved");
        assert_eq!(path, PathBuf::from("/tmp/custom-broker.sock"));
    }

    #[test]
    fn xdg_state_home_used_before_home() {
        let path = default_socket_path_with(|name| match name {
            "XDG_STATE_HOME" => Some(OsString::from("/tmp/xdg")),
            "HOME" => Some(OsString::from("/Users/alice")),
            _ => None,
        })
        .expect("resolved");
        assert_eq!(
            path,
            PathBuf::from("/tmp/xdg/sheprd/app/machine-broker.sock")
        );
    }

    #[test]
    fn falls_back_to_home_local_state() {
        let path = default_socket_path_with(|name| match name {
            "HOME" => Some(OsString::from("/Users/alice")),
            _ => None,
        })
        .expect("resolved");
        assert_eq!(
            path,
            PathBuf::from("/Users/alice/.local/state/sheprd/app/machine-broker.sock")
        );
    }

    #[test]
    fn missing_home_and_xdg_returns_no_state_dir() {
        let error = default_socket_path_with(|_| None).expect_err("must fail");
        assert!(matches!(error, Error::NoStateDir));
    }
}
