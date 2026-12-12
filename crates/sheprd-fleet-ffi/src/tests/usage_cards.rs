use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sheprd_traces::{habits, usage};

fn draw(call: &str, design: &str, summary: Value, size: (u32, u32)) -> Vec<u8> {
    let result = ok(&json!({"call":call, "design":design, "summary":summary}));
    let png = STANDARD.decode(result["png"].as_str().unwrap()).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(png[16..20], size.0.to_be_bytes());
    assert_eq!(png[20..24], size.1.to_be_bytes());
    png
}

#[test]
fn every_design_draws_from_just_a_summary() {
    for design in usage::card::Design::ALL {
        let summary = json!({"range":"30d", "totals":{"processed":1234,"cost":{"input":9.5}}});
        draw("cost_card", design.as_str(), summary, design.size());
    }
    for design in habits::card::Design::ALL {
        let summary = json!({"range":"7d","totals":{"prompts":42},"days":[{"prompts":42}]});
        draw("you_card", design.as_str(), summary, design.size());
    }
}

#[test]
fn different_dollar_figures_change_the_image_even_without_a_chart() {
    let draw_total = |n| {
        draw(
            "cost_card",
            "classic",
            json!({"totals":{"cost":{"input":n}}}),
            (1200, 675),
        )
    };
    assert!(draw_total(12) != draw_total(34));
}

#[test]
fn rejects_wrong_designs_and_overlong_series_before_drawing() {
    let bad = json!({"call":"cost_card", "design":"poster","summary":{}});
    assert_eq!(refused(&bad)["kind"], "design");
    let points = vec![json!({}); usage::summary::MAX_POINTS + 1];
    let days = vec![json!({}); habits::MAX_DAYS + 1];
    for (call, summary) in [
        ("cost_card", json!({"series":points})),
        ("you_card", json!({"days":days})),
    ] {
        assert_eq!(
            refused(&json!({"call":call,"design":"classic","summary":summary}))["kind"],
            "bounds"
        );
    }
}
