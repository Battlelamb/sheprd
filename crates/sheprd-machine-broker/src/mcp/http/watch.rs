//! Bounded MJPEG for HTTP viewers. The stream has no authority of its own.
//! Pin a specific lease, never follow a replacement, and never hold the
//! session mutex over guest I/O, socket writes or pacing.
use super::{Credentials, ParsedHttpRequest, SessionTable, authenticate, write_empty_response};
use crate::{Backend, BrokerEngine, mcp::desktop::Frame};
use sheprd_machine_broker_client::protocol::{Reply, Request};
use sheprd_machine_protocol::Request as AgentRequest;
use std::{
    io::{self, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};

pub(super) fn serve<B: Backend>(
    stream: &mut TcpStream,
    request: &ParsedHttpRequest,
    engine: &BrokerEngine<B>,
    tokens: &Credentials,
    sessions: &SessionTable<B>,
) -> io::Result<()> {
    let Some(token) = authenticate(request, tokens) else {
        return write_empty_response(stream, 401, "Unauthorized", None);
    };
    let (Some(id), Some(name)) = (
        request.headers.get("mcp-session-id"),
        request.headers.get("x-sheprd-machine"),
    ) else {
        return write_empty_response(stream, 400, "Bad Request", None);
    };
    let session = sessions
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(id)
        .cloned();
    let Some(session) = session else {
        return write_empty_response(stream, 404, "Not Found", None);
    };
    let (lease_id, viewer) = {
        let Ok(guard) = session.try_lock() else {
            return write_empty_response(stream, 409, "Conflict", None);
        };
        let super::Endpoint::Vm(handler) = &guard.handler else {
            return write_empty_response(stream, 403, "Forbidden", None);
        };
        (
            (guard.token_id == token.id)
                .then(|| handler.leases.get(name).cloned())
                .flatten(),
            guard.viewer.clone(),
        )
    };
    // A retained Arc would delay lease cleanup on session DELETE.
    drop(session);
    let Some(lease_id) = lease_id else {
        return write_empty_response(stream, 403, "Forbidden", None);
    };
    // A viewer cannot occupy every HTTP slot and starve control calls.
    let Ok(_watching) = viewer.try_lock() else {
        return write_empty_response(stream, 409, "Conflict", None);
    };
    let authorized = || {
        sessions.contains(id)
            && engine.may_view(name, &lease_id)
            && tokens.is_active(&token.id).unwrap_or(false)
    };
    if !authorized() {
        return write_empty_response(stream, 403, "Forbidden", None);
    }
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut since = None;
    let mut last_sent = None;
    while Instant::now() < deadline && authorized() {
        // Refresh an idle picture occasionally to detect closed sockets.
        if last_sent.is_some_and(|time: Instant| time.elapsed() >= Duration::from_secs(2)) {
            since = None;
        }
        let request = AgentRequest::Frame {
            width: 1024,
            quality: 65,
            since: since.clone(),
        };
        let Ok(Reply::Agent { payload }) = engine.handle(Request::Agent {
            lease_id: lease_id.clone(),
            request,
        }) else {
            break;
        };
        let Ok(frame) = Frame::parse(payload, since.as_deref()) else {
            break;
        };
        if !authorized() {
            break;
        }
        since = Some(frame.hash);
        if !frame.jpeg.is_empty() {
            if last_sent.is_none() {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=sheprd-frame\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
            }
            write!(
                stream,
                "--sheprd-frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                frame.jpeg.len()
            )?;
            stream.write_all(&frame.jpeg)?;
            stream.write_all(b"\r\n")?;
            last_sent = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(150));
    }
    if last_sent.is_none() {
        return write_empty_response(stream, 503, "Service Unavailable", None);
    }
    stream.write_all(b"--sheprd-frame--\r\n")
}
