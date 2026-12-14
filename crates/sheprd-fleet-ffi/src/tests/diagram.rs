//! Chat fences drawn as diagrams for the phone.

use super::*;

#[test]
fn a_mermaid_fence_is_an_svg_with_its_size() {
    let answer = ok(&json!({
        "call": "diagram",
        "language": "mermaid",
        "source": "graph LR\n  phone[Phone] --> relay --> desktop",
        "dark": true,
    }));
    let svg = answer["svg"].as_str().unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains(">Phone</text>"));
    // On a clear background, in the dark palette's text color.
    assert!(svg.contains(r#"fill="none""#));
    assert!(svg.contains("#f4f4f5"));
    assert!(answer["width"].as_f64().unwrap() > 0.0);
    assert!(answer["height"].as_f64().unwrap() > 0.0);
}

#[test]
fn a_dot_fence_draws_in_the_light_palette_by_default() {
    let answer = ok(&json!({
        "call": "diagram",
        "language": "DOT",
        "source": "digraph { a -> b }",
    }));
    assert!(answer["svg"].as_str().unwrap().contains("#18181b"));
}

#[test]
fn a_fence_that_is_no_diagram_stays_code() {
    for (language, source) in [
        ("mermaid", "pie title Pets\n  \"Dogs\" : 3"),
        ("mermaid", "not a diagram at all"),
        ("mermaid", "   "),
        ("rust", "fn main() {}"),
    ] {
        let refusal = refused(&json!({
            "call": "diagram",
            "language": language,
            "source": source,
        }));
        assert_eq!(refusal["kind"], "diagram", "{language}: {source}");
    }
}

#[test]
fn a_fence_past_the_caps_stays_code() {
    let long = format!("graph TD\n{}", "  a --> b\n".repeat(2_000));
    let refusal = refused(&json!({ "call": "diagram", "language": "mermaid", "source": long }));
    assert_eq!(refusal["kind"], "bounds");
    let wide: String = (0..400).map(|n| format!("  n{n} --> m{n}\n")).collect();
    let refusal = refused(&json!({
        "call": "diagram",
        "language": "mermaid",
        "source": format!("graph TD\n{wide}"),
    }));
    assert_eq!(refusal["kind"], "diagram");
}
