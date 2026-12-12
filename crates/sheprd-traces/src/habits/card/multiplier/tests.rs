use super::*;
use crate::habits::{Day, Range, Share, Totals};

#[test]
fn only_the_reveal_shows_the_ratio_and_no_private_labels_leak() {
    let summary = Summary {
        range: Range::Week,
        days: vec![
            Day {
                active_ms: 60_000,
                agent_ms: 144_000,
                ..Day::default()
            };
            7
        ],
        totals: Totals {
            active_ms: 420_000,
            agent_ms: 1_008_000,
            ..Totals::default()
        },
        projects: vec![Share {
            label: "secret-repo".into(),
            count: 1,
        }],
        ..Summary::default()
    };
    let middle = draw(&summary, (720, 1280), LAST_FRAME / 2);
    assert!(middle.contains("DAY 5"));
    assert!(!middle.contains("2.4×"));
    for size in [(720, 1280), (1080, 1080)] {
        let end = draw(&summary, size, LAST_FRAME);
        assert!(end.contains("LAST 7 DAYS"));
        assert!(end.contains("2.4×"));
        assert!(end.contains("7m"));
        assert!(end.contains("sheprd.org"));
        assert!(!end.contains("secret-repo"));
    }
}

#[test]
fn missing_active_time_never_invents_a_multiplier() {
    let summary = Summary {
        totals: Totals {
            prompts: 1234,
            agent_ms: 10_000,
            ..Totals::default()
        },
        ..Summary::default()
    };
    let svg = draw(&summary, (1080, 1080), LAST_FRAME);
    assert!(svg.contains("1,234"));
    assert!(!svg.contains('×'));
    assert!(!svg.contains("NaN"));
}
