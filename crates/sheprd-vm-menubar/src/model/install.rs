//! How a machine's install goes, in words and as a share.

use sheprd_machine_broker_client::protocol::{InstallInfo, InstallPhase};

/// How much of the step under way is done, from 0 to 1, when that is known.
pub fn share(install: &InstallInfo) -> Option<f32> {
    match &install.phase {
        InstallPhase::Downloading {
            done_bytes,
            total_bytes,
        } if *total_bytes > 0 => Some((*done_bytes as f32 / *total_bytes as f32).min(1.)),
        InstallPhase::Preparing => install.percent.map(|percent| f32::from(percent) / 100.),
        _ => None,
    }
}

/// `downloading 512 of 700 MB`, `verifying…`, `preparing…`, `installing macOS,
/// 42% done`, or what failed.
pub fn progress(install: &InstallInfo) -> String {
    match &install.phase {
        InstallPhase::Downloading {
            done_bytes,
            total_bytes: 0,
        } => format!("downloading, {} MB so far", megabytes(*done_bytes)),
        InstallPhase::Downloading {
            done_bytes,
            total_bytes,
        } => format!(
            "downloading {} of {} MB",
            megabytes(*done_bytes),
            megabytes(*total_bytes)
        ),
        InstallPhase::Verifying => "verifying…".to_owned(),
        InstallPhase::Preparing => install.percent.map_or_else(
            || "preparing…".to_owned(),
            |percent| format!("installing macOS, {percent}% done"),
        ),
        InstallPhase::Failed { message } => message.clone(),
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(phase: InstallPhase, percent: Option<u8>) -> InstallInfo {
        InstallInfo {
            machine: "mac".into(),
            image: "macos".into(),
            phase,
            percent,
        }
    }

    #[test]
    fn macos_going_on_shows_how_far_it_is() {
        let going = install(InstallPhase::Preparing, Some(42));
        assert_eq!(progress(&going), "installing macOS, 42% done");
        assert_eq!(share(&going), Some(0.42));
        let before = install(InstallPhase::Preparing, None);
        assert_eq!(progress(&before), "preparing…");
        assert_eq!(share(&before), None);
    }
}
