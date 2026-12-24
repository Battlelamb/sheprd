//! A replacement shell that hangs in its startup files, before any prompt.

use super::*;

const ID: &str = "0123456789abcdef0123456789abcdef";

/// The replacement shell with `name`, a child of it, in front.
fn behind(name: &str) -> Terminal {
    let mut raw = shell();
    raw.argv = vec!["/bin/zsh".into(), "-l".into()];
    let front = raw.foreground.as_mut().unwrap();
    front.pid = 21;
    front.name = name.into();
    raw
}

#[test]
fn a_shell_hung_in_its_startup_files_with_a_blank_screen_gives_the_chat_back() {
    let (core, mut peer) = connected();
    let id = ID.parse().unwrap();
    let worker = std::thread::spawn(move || recover(&core, &id, &[behind("gpgconf")]));
    let get = peer.request();
    peer.answer(
        &get,
        json!({"value": super::super::super::tests::record(), "version": 7}),
    );
    let read = peer.request();
    assert_eq!(read["method"], "terminal.read");
    assert_eq!(read["params"]["terminal"], "t1");
    peer.answer(&read, json!({"text": "\n  \n"}));
    let set = peer.request();
    assert_eq!(set["method"], "doc.set");
    assert_eq!(set["params"]["value"]["state"], "launching");
    let claimed = set["params"]["value"].clone();
    peer.answer(&set, json!({"version": 8}));
    let check = peer.request();
    peer.answer(&check, json!({"value": claimed, "version": 8}));
    let run = peer.request();
    assert_eq!(run["method"], "terminal.run");
    assert_eq!(run["params"]["argv"][2], "exact-session");
    peer.answer(&run, terminal("t2"));
    worker.join().unwrap().unwrap();
}

#[test]
fn a_shell_that_has_shown_anything_is_left_to_whoever_uses_it() {
    let (core, mut peer) = connected();
    let id = ID.parse().unwrap();
    let worker = std::thread::spawn(move || recover(&core, &id, &[behind("vim")]));
    let get = peer.request();
    peer.answer(
        &get,
        json!({"value": super::super::super::tests::record(), "version": 7}),
    );
    let read = peer.request();
    assert_eq!(read["method"], "terminal.read");
    peer.answer(&read, json!({"text": "~/code main $ vim"}));
    // Nothing was claimed or started: the worker is done.
    worker.join().unwrap().unwrap();
}

#[test]
fn only_a_replacement_shell_with_something_in_front_has_its_screen_read() {
    let record = super::super::super::tests::record();
    assert!(may_be_stalled(&record, &behind("gpgconf")));
    assert!(!may_be_stalled(&record, &shell()), "idle: lost already");
    assert!(!may_be_stalled(&record, &behind("sheprd-acp")));
    let mut raw = behind("gpgconf");
    raw.pid = record.root_pid;
    assert!(!may_be_stalled(&record, &raw), "the root was not replaced");
    raw = behind("gpgconf");
    raw.argv = vec!["/usr/bin/vim".into()];
    assert!(!may_be_stalled(&record, &raw), "not a shell");
    raw = behind("gpgconf");
    raw.state = TerminalState::Finished;
    assert!(!may_be_stalled(&record, &raw));
}
