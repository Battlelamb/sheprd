use super::{MAX_CLOSED, MAX_OPEN, RailTab, RailTabs};
use crate::{Change, Transcript};

fn tab(id: &str, version: u32) -> RailTab {
    RailTab {
        id: id.to_owned(),
        title: format!("Tab {id}"),
        version,
        hash: crate::sha256_hex(format!("{id}{version}").as_bytes()),
    }
}

fn apply(transcript: &mut Transcript, change: Change) -> crate::Result<()> {
    transcript.apply(&change)
}

#[test]
fn a_write_opens_a_tab_and_a_later_one_replaces_it_in_place() -> crate::Result<()> {
    let mut transcript = Transcript::default();
    for change in [
        Change::RailTabWrite {
            tab: Box::new(tab("a", 1)),
        },
        Change::RailTabWrite {
            tab: Box::new(tab("b", 1)),
        },
        Change::RailTabWrite {
            tab: Box::new(tab("a", 2)),
        },
    ] {
        apply(&mut transcript, change)?;
    }
    let open: Vec<_> = transcript
        .rail_tabs
        .open
        .iter()
        .map(|tab| (tab.id.as_str(), tab.version))
        .collect();
    assert_eq!(open, [("a", 2), ("b", 1)]);
    Ok(())
}

#[test]
fn closing_keeps_the_tab_and_a_write_does_not_reopen_it() -> crate::Result<()> {
    let mut tabs = RailTabs {
        on: true,
        ..RailTabs::default()
    };
    tabs.write(&tab("a", 1))?;
    tabs.write(&tab("b", 1))?;
    tabs.close("a");
    assert!(tabs.on, "one tab is still open");
    tabs.write(&tab("a", 2))?;
    assert_eq!(tabs.open.len(), 1);
    assert_eq!(tabs.closed[0].version, 2, "the closed tab took the write");
    tabs.close("b");
    assert!(!tabs.on, "closing the last tab turns the tabs off");
    tabs.reopen("a")?;
    assert!(tabs.on);
    assert_eq!(tabs.open[0].id, "a");
    assert_eq!(tabs.closed.len(), 1);
    Ok(())
}

#[test]
fn the_lists_keep_their_bounds() -> crate::Result<()> {
    let mut tabs = RailTabs::default();
    for index in 0..MAX_OPEN {
        tabs.write(&tab(&index.to_string(), 1))?;
    }
    assert!(tabs.write(&tab("extra", 1)).is_err());
    for index in 0..MAX_OPEN {
        tabs.close(&index.to_string());
    }
    assert_eq!(tabs.closed.len(), MAX_CLOSED);
    assert_eq!(
        tabs.closed[0].id,
        (MAX_OPEN - 1).to_string(),
        "newest first"
    );
    assert!(tabs.fits());
    Ok(())
}

#[test]
fn a_tab_that_does_not_fit_is_refused() {
    let mut tabs = RailTabs::default();
    let mut long = tab("a", 1);
    long.title = "x".repeat(super::MAX_TITLE + 1);
    assert!(tabs.write(&long).is_err());
    assert!(tabs.write(&tab("a b", 1)).is_err(), "not an id");
    assert!(tabs.write(&tab("a", 0)).is_err(), "versions start at 1");
    let mut unhashed = tab("a", 1);
    unhashed.hash = "source".to_owned();
    assert!(tabs.write(&unhashed).is_err(), "names a hash, never source");
    assert!(tabs.open.is_empty());
}

#[test]
fn files_live_in_the_chat_folder() {
    let dir = std::path::Path::new("/state/chats/c1.tabs");
    assert_eq!(super::file(dir, "bench"), dir.join("bench.luau"));
    assert_eq!(
        super::version_file(dir, "bench", 3),
        dir.join(".versions").join("bench.3.luau")
    );
}

#[test]
fn an_empty_set_is_left_out_of_the_transcript() -> Result<(), serde_json::Error> {
    let json = serde_json::to_value(Transcript::default())?;
    assert!(json.get("rail_tabs").is_none());
    let mut transcript = Transcript::default();
    transcript.rail_tabs.on = true;
    let json = serde_json::to_string(&transcript)?;
    let back: Transcript = serde_json::from_str(&json)?;
    assert!(back.rail_tabs.on);
    Ok(())
}
