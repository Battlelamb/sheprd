//! A bridge whose child exits at once, as a host without a core does, must
//! report that exit. macOS refuses `setsockopt` on a socket whose peer has
//! closed, so deadlines set after the spawn raced the child and sometimes
//! surfaced as an I/O error (EINVAL) instead.
use super::*;

#[test]
fn a_child_that_exits_at_once_reports_its_exit_every_time() {
    let stop = AtomicBool::new(false);
    // The race depends on timing: it showed on a loaded CI runner, not on a
    // fast machine, so this checks the outcome rather than forcing the race.
    for attempt in 0..40 {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 127"]);
        let opened = start_bridge(command, &stop, |stream, stop| {
            await_ready(stream, stop, Instant::now()).map(drop)
        });
        match opened {
            Ok(Err(closed)) => assert_eq!(closed.code, Some(127), "attempt {attempt}"),
            Ok(Ok(_)) => panic!("attempt {attempt}: a child that exited bridged"),
            Err(error) => panic!("attempt {attempt}: {error:?}"),
        }
    }
}
