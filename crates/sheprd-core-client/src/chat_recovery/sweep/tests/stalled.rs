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

/// Answers the `ps` that asks how long the shell and its foreground ran.
fn answer_ages(peer: &mut crate::tests::MockCore, output: &str) {
    use base64::Engine as _;
    let ps = peer.request();
    assert_eq!(ps["method"], "machine.exec");
    assert_eq!(
        ps["params"]["argv"],
        json!(["ps", "-o", "pid=,etime=", "-p", "20,21"])
    );
    let stdout = base64::engine::general_purpose::STANDARD.encode(output);
    peer.answer(&ps, json!({"code": 0, "stdout": stdout}));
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
    answer_ages(&mut peer, "   20    01:40\n   21    01:39\n");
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
fn a_used_shell_whose_screen_was_cleared_is_left_alone() {
    // `clear; sleep 600`, typed a while after the shell started; and a host
    // whose `ps` does not say.
    for ages in ["   20    01:40\n   21    00:30\n", "   20    01:40\n", ""] {
        let (core, mut peer) = connected();
        let id = ID.parse().unwrap();
        let worker = std::thread::spawn(move || recover(&core, &id, &[behind("sleep")]));
        let get = peer.request();
        peer.answer(
            &get,
            json!({"value": super::super::super::tests::record(), "version": 7}),
        );
        let read = peer.request();
        peer.answer(&read, json!({"text": ""}));
        answer_ages(&mut peer, ages);
        // Nothing was claimed or started: the worker is done.
        worker.join().unwrap().unwrap();
    }
}

#[test]
fn elapsed_times_read_in_every_form_ps_writes() {
    assert_eq!(elapsed_seconds("00:07"), Some(7));
    assert_eq!(elapsed_seconds("03:27:22"), Some(12_442));
    assert_eq!(elapsed_seconds("12-23:59:18"), Some(1_123_158));
    for bad in ["", "7", "a:b", "1:2:3:4", "x-00:01"] {
        assert_eq!(elapsed_seconds(bad), None, "{bad}");
    }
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
