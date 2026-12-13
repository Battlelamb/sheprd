use super::*;

#[core::prelude::v1::test]
fn saved_folds_are_independent_of_hidden_sections_and_order() {
    let directory = TestDirectory::new();
    let path = directory.0.join("preferences.json");
    let mut chrome = Chrome {
        chat_rail_order: vec!["changed".into(), "pull_requests".into()],
        chat_rail_hidden: vec!["shells".into()],
        ..Chrome::default()
    };
    remember_rail_fold(&mut chrome.chat_rail_folded, "changed", false);
    remember_rail_fold(&mut chrome.chat_rail_folded, "agent:tests", false);
    write_chrome(&path, chrome.clone()).unwrap();
    assert_eq!(read_chrome(&path).unwrap(), chrome);
    remember_rail_fold(&mut chrome.chat_rail_folded, "changed", true);
    write_chrome(&path, chrome).unwrap();
    assert_eq!(
        read_chrome(&path).unwrap().chat_rail_folded,
        ["agent:tests"]
    );
}

#[core::prelude::v1::test]
fn many_unique_panels_cannot_evict_a_builtin_section() {
    let mut folded = Vec::new();
    remember_rail_fold(&mut folded, "pull_requests", false);
    for n in 0..=MAX_RAIL_SECTIONS {
        remember_rail_fold(&mut folded, &format!("agent:{n}"), false);
    }
    assert_eq!(folded.len(), MAX_RAIL_SECTIONS);
    assert!(folded.iter().any(|key| key == "pull_requests"));
    assert!(!folded.iter().any(|key| key == "agent:0"));
}
