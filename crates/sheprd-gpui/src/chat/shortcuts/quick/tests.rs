use super::*;

fn shortcut(id: &str, reserved: bool) -> TextShortcut {
    TextShortcut {
        id: if reserved {
            sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID.into()
        } else {
            id.into()
        },
        title: String::new(),
        text: id.into(),
        uses: 0,
        pinned: false,
    }
}

#[test]
fn lists_every_visible_shortcut_in_order() {
    let shortcuts = [
        shortcut("b", false),
        shortcut("hidden", true),
        shortcut("a", false),
    ];
    assert_eq!(
        listed(&shortcuts),
        [Choice::Shortcut("b".into()), Choice::Shortcut("a".into())]
    );
}
