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

#[test]
fn replay_cover_matches_the_last_frame_and_cost_cards_stay_separate() {
    let summary = json!({"range":"30d","totals":{"active_ms":5000,"agent_ms":12000}});
    draw("you_card", "square", summary.clone(), (1080, 1080));
    let cover = draw("you_card", "replay", summary.clone(), (720, 1280));
    let request =
        |frame| json!({"call":"you_card","design":"replay","frame":frame,"summary":summary});
    assert_eq!(ok(&request(48))["png"], STANDARD.encode(&cover));
    assert_ne!(ok(&request(24))["png"], STANDARD.encode(&cover));
    assert_eq!(refused(&request(49))["kind"], "bounds");
    for name in ["square", "replay"] {
        assert_eq!(
            refused(&json!({"call":"cost_card","design":name,"summary":{}}))["kind"],
            "design"
        );
    }
}

#[test]
fn replay_preview_is_small_and_requires_a_frame() {
    let mut call = json!({"call":"you_card","design":"replay","thumbnail":true,"summary":{}});
    assert_eq!(refused(&call)["kind"], "design");
    call["frame"] = json!(8);
    let bytes = STANDARD.decode(ok(&call)["png"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[16..20], &144_u32.to_be_bytes());
    assert_eq!(&bytes[20..24], &256_u32.to_be_bytes());
}
