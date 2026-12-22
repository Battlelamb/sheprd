use super::{hides_chips, status};
use sheprd_remote_control::control::autopilot::{Phase, Stop};

#[test]
fn the_band_shows_only_while_on_and_chips_return_when_it_rests() {
    assert_eq!(status(&Phase::Off, 0), None);
    let working = Phase::Working {
        label: "Fix CI".into(),
    };
    let text = status(&working, 2).unwrap_or_default();
    assert!(text.contains("Fix CI"), "{text}");
    assert!(hides_chips(&working));
    assert!(hides_chips(&Phase::WaitingForChecks));
    for resting in [
        Phase::Watching,
        Phase::Idle,
        Phase::Ready {
            pull_request: Some(3),
        },
        Phase::Stopped(Stop::NoProgress),
    ] {
        assert!(status(&resting, 0).is_some());
        assert!(!hides_chips(&resting));
    }
}
