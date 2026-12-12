use super::*;

fn release(tag: &str, beta: bool, body: &str) -> serde_json::Value {
    serde_json::json!({
        "tag_name": tag, "draft": false, "prerelease": beta, "body": body,
        "published_at": "2026-12-11T18:05:01Z", "assets": []
    })
}

/// Reads `pages` as GitHub lists them, then nothing.
fn read(channel: UpdateChannel, pages: &[Vec<serde_json::Value>]) -> Result<Vec<ReleaseChanges>> {
    let mut pages = pages.iter();
    collect(channel, |_, _| {
        serde_json::to_vec(pages.next().unwrap_or(&Vec::new())).map_err(Error::ReleaseJson)
    })
}

fn texts(release: &ReleaseChanges) -> Vec<&str> {
    release
        .changes
        .iter()
        .map(|change| change.text.as_str())
        .collect()
}

#[test]
fn a_beta_lists_only_what_the_releases_before_it_did_not() -> Result<()> {
    // As published: each beta repeats everything since the last stable.
    let listing = vec![
        release("v20261211.99", true, "### Added\n- One\n- Two\n"),
        release(
            "v20261211.131",
            true,
            "### Added\n- One\n- Two\n- Three\n\n### Fixed\n- Four\n",
        ),
        release("v20261211.130", true, "### Added\n- One\n- Two\n"),
        release("v20261210.1", false, "### Added\n- Zero\n"),
    ];
    let listed = read(UpdateChannel::Beta, &[listing])?;
    let versions: Vec<_> = listed.iter().map(|release| &*release.version).collect();
    assert_eq!(
        versions,
        ["20261211.131", "20261211.130", "20261211.99", "20261210.1"]
    );
    assert_eq!(texts(&listed[0]), ["Three", "Four"]);
    assert_eq!(listed[0].changes[1].kind, ChangeKind::Fixed);
    assert_eq!(listed[0].published, Some(1_797_012_301));
    assert!(listed[0].beta);
    assert!(listed[1].changes.is_empty(), "a rebuild changed nothing");
    assert_eq!(texts(&listed[2]), ["One", "Two"]);
    Ok(())
}

#[test]
fn the_stable_channel_lists_a_stable_releases_whole_notes() -> Result<()> {
    let listing = vec![
        release("v20261211.2", false, "### Fixed\n- One\n- Two\n"),
        release("v20261211.1", true, "### Fixed\n- One\n"),
        release("v20261210.1", false, "### Fixed\n- Zero\n"),
    ];
    let listed = read(UpdateChannel::Stable, &[listing])?;
    assert_eq!(listed.len(), 2);
    assert_eq!(texts(&listed[0]), ["One", "Two"]);
    Ok(())
}

#[test]
fn only_this_apps_changes_are_listed() -> Result<()> {
    let body = "GUI-only release.\n- Not a change\n\n### Added\n- [chat] In the app (#12)\n\
                - [android] On a phone\n- **BREAKING:** [cli] Gone (soon)\n\n\
                ### Documentation\n- A page\n\n## [android-v1]\n- Loose\n";
    let listed = read(
        UpdateChannel::Beta,
        &[vec![release("v20261210.1", true, body)]],
    )?;
    assert_eq!(texts(&listed[0]), ["In the app", "BREAKING: Gone (soon)"]);
    Ok(())
}

#[test]
fn paging_passes_android_releases_and_stops_once_a_day_is_whole() -> Result<()> {
    let android = vec![release("android-v20261211.602", true, "### Added\n- Phone\n"); 20];
    let day = |day: u32, runs: std::ops::RangeInclusive<u32>| -> Vec<_> {
        runs.map(|run| release(&format!("v{day}.{run}"), true, "### Added\n- Same\n"))
            .collect()
    };
    // As GitHub lists them: same-day tags as text, so `.99` before `.131`.
    let mut first = day(20261211, 90..=99);
    first.extend(day(20261211, 100..=109));
    let pages = [
        android,
        first,
        day(20261211, 130..=131),
        day(20261210, 1..=20),
    ];
    let mut asked = 0;
    let listed = collect(UpdateChannel::Beta, |_, _| {
        asked += 1;
        serde_json::to_vec(pages.get(asked - 1).unwrap_or(&Vec::new())).map_err(Error::ReleaseJson)
    })?;
    // Past enough releases, but not yet past their day, so the next page is
    // read for `.131`; the one after reaches an earlier day.
    assert_eq!(asked, 4);
    assert_eq!(listed[0].version, "20261211.131");
    assert!(listed.len() <= LISTED);
    Ok(())
}

#[test]
fn a_failed_page_keeps_the_earlier_ones_but_a_failed_first_page_fails() -> Result<()> {
    let mut asked = 0;
    let listed = collect(UpdateChannel::Beta, |_, _| {
        asked += 1;
        match asked {
            1 => serde_json::to_vec(&[release("v20261211.1", false, "### Added\n- One\n")])
                .map_err(Error::ReleaseJson),
            _ => Err(Error::HttpStatus(503)),
        }
    })?;
    assert_eq!(listed.len(), 1);
    assert!(matches!(
        collect(UpdateChannel::Beta, |_, _| Err(Error::HttpStatus(503))),
        Err(Error::HttpStatus(503))
    ));
    Ok(())
}

#[test]
fn long_releases_are_bounded_and_say_so() -> Result<()> {
    let mut body = String::from("### Added\n");
    for index in 0..MAX_CHANGES + 5 {
        body.push_str(&format!("- {index} {}\n", "x".repeat(500)));
    }
    let listed = read(
        UpdateChannel::Beta,
        &[vec![release("v20261211.1", false, &body)]],
    )?;
    assert_eq!(listed[0].changes.len(), MAX_CHANGES);
    assert_eq!(listed[0].omitted, 5);
    assert_eq!(listed[0].changes[0].text.chars().count(), MAX_CHARS);
    Ok(())
}

#[test]
fn versions_compare_by_number_and_a_local_build_is_never_newer() {
    assert!(is_newer("20261211.131", "20261211.99"));
    assert!(!is_newer("20261211.99", "20261211.99"));
    assert!(!is_newer("dev", "20261211.99"));
    assert!(!is_newer("20261211.99", "dev"));
}
