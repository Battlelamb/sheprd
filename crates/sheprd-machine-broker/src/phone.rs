//! Private child of the foreground helper. This process only talks to
//! Sheprd's existing per-user control socket and the helper's pipes.
use sheprd_remote_control::{
    app::enroll::default_state_dir,
    control::{Request, Response, address, host_sharing::Poll, request},
};
use std::io::{self, BufRead, Read, Write};

pub(super) fn run(list: bool) -> Result<(), Box<dyn std::error::Error>> {
    let dir = default_state_dir().ok_or("No Sheprd state directory")?;
    let socket = address(&dir);
    let mut output = io::stdout().lock();
    if list {
        let Response::Devices { devices } = request(&socket, &Request::Devices)? else {
            return Err("No paired devices".into());
        };
        let choices: Vec<_> = devices
            .iter()
            .map(|d| serde_json::json!({"id":d.id, "name":d.name}))
            .collect();
        serde_json::to_writer(&mut output, &choices)?;
        output.flush()?;
        return Ok(());
    }
    let mut input = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        if input
            .by_ref()
            .take(2 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        if line.last() != Some(&b'\n') {
            return Err("Oversized phone message".into());
        }
        let poll: Poll = serde_json::from_slice(&line)?;
        let ended = poll.ended;
        let Response::HostSharing { ask } =
            request(&socket, &Request::HostSharing(Box::new(poll)))?
        else {
            return Err("Unexpected host sharing reply".into());
        };
        if ended {
            return Ok(());
        }
        serde_json::to_writer(&mut output, &serde_json::json!({"ask": ask}))?;
        writeln!(output)?;
        output.flush()?;
    }
}
