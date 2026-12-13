use super::{Error, Result};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read},
    time::Duration,
};
use zeroize::Zeroizing;
const RESPONSE_LIMIT: u64 = 4 * 1024 * 1024;
/// Builds a bounded `ureq::Agent`. Custom servers use platform root certificates
/// so self-hosted corporate CAs work.
pub fn build_agent(custom_server: bool, timeout: Duration) -> ureq::Agent {
    config(custom_server, timeout, false).into()
}
pub(super) fn config(custom_server: bool, timeout: Duration, direct: bool) -> ureq::config::Config {
    let roots = if custom_server {
        ureq::tls::RootCerts::PlatformVerifier
    } else {
        ureq::tls::RootCerts::WebPki
    };
    let builder = ureq::Agent::config_builder();
    let builder = if direct { builder.proxy(None) } else { builder };
    builder
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
        .build()
}

/// Reads an HTTP response body up to [`RESPONSE_LIMIT`] bytes into a zeroizing buffer.
pub fn read_bounded(mut response: ureq::http::Response<ureq::Body>) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .body_mut()
        .as_reader()
        .take(RESPONSE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::Read)?;
    if bytes.len() as u64 > RESPONSE_LIMIT {
        return Err(Error::Size);
    }
    Ok(bytes)
}

/// A stream may stay open after the response. Bound the whole stream,
/// including heartbeats and unrelated events, and stop at our reply.
pub fn parse_sse_json(reader: impl Read, id: &Value) -> Result<Value> {
    parse_events(reader, id, |_| {})
}

fn parse_events(reader: impl Read, id: &Value, mut event: impl FnMut(&Value)) -> Result<Value> {
    let mut input = BufReader::new(reader.take(RESPONSE_LIMIT + 1));
    let mut total = 0;
    let mut line = Zeroizing::new(String::new());
    let mut data = Zeroizing::new(String::new());
    loop {
        line.clear();
        let n = input.read_line(&mut line).map_err(Error::Read)?;
        total += n as u64;
        if total > RESPONSE_LIMIT {
            return Err(Error::Size);
        }
        let field = line.trim_end_matches(['\r', '\n']);
        if field.is_empty() {
            if !data.is_empty() {
                if let Ok(parsed) = serde_json::from_str::<Value>(&data) {
                    if parsed.get("id") == Some(id)
                        && (parsed.get("result").is_some() || parsed.get("error").is_some())
                    {
                        return Ok(parsed);
                    }
                    event(&parsed);
                }
                data.clear();
            }
            if n == 0 {
                return Err(Error::InvalidResponse);
            }
        } else if let Some(rest) = field.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
}

/// Posts one message. Callers supply their own authentication and service headers.
pub fn post(
    agent: &ureq::Agent,
    endpoint: &str,
    session_id: Option<&str>,
    headers: &[(&str, &str)],
    payload: &Value,
) -> Result<ureq::http::Response<ureq::Body>> {
    let mut req = agent
        .post(endpoint)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header(
            "User-Agent",
            &format!("sheprd/{}", sheprd_updater::APP_VERSION),
        );
    for &(name, value) in headers {
        req = req.header(name, value);
    }
    if let Some(id) = session_id {
        req = req.header("Mcp-Session-Id", id);
    }
    let body = serde_json::to_vec(payload)?;
    Ok(req.send(body.as_slice())?)
}
pub fn response(
    response: ureq::http::Response<ureq::Body>,
    session_id: &mut Option<String>,
    id: &Value,
) -> Result<Value> {
    response_with_events(response, session_id, id, |_| {})
}

pub(crate) fn response_with_events(
    mut response: ureq::http::Response<ureq::Body>,
    session_id: &mut Option<String>,
    id: &Value,
    event: impl FnMut(&Value),
) -> Result<Value> {
    let status = response.status().as_u16();
    if let Some(session) = response
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        *session_id = Some(session.to_owned());
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !(200..=299).contains(&status) {
        return Err(match status {
            401 => Error::Authentication,
            other => Error::Status(other),
        });
    }
    if content_type.contains("text/event-stream") {
        return parse_events(response.body_mut().as_reader(), id, event);
    }
    Ok(serde_json::from_slice(&read_bounded(response)?)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io;

    struct OpenStream;
    impl Read for OpenStream {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::TimedOut.into())
        }
    }

    #[test]
    fn streaming_reply_finishes_before_the_server_closes() {
        let events = concat!(
            ": heartbeat\r\n\r\n",
            "data: {\"method\":\"notifications/progress\"}\n\n",
            "data: {\"id\":1,\"result\":false}\n\n",
            "event: message\r\ndata: {\"id\":2,\r\ndata: \"result\":true}\r\n\r\n"
        );
        let body = ureq::Body::builder().reader(events.as_bytes().chain(OpenStream));
        let stream = ureq::http::Response::builder()
            .header("Content-Type", "text/event-stream; charset=utf-8")
            .header("Mcp-Session-Id", "session")
            .body(body)
            .unwrap();
        let mut session = None;
        assert_eq!(
            response(stream, &mut session, &json!(2)).unwrap()["result"],
            true
        );
        assert_eq!(session.as_deref(), Some("session"));
    }

    #[test]
    fn events_before_the_reply_reach_the_session() {
        let events = concat!(
            "data: {\"method\":\"notifications/tools/list_changed\"}\n\n",
            "data: {\"id\":1,\"result\":true}\n\n",
        );
        let mut seen = Vec::new();
        let reply = parse_events(events.as_bytes(), &json!(1), |event| {
            seen.push(event.clone())
        })
        .unwrap();
        assert_eq!(seen, [json!({"method":"notifications/tools/list_changed"})]);
        assert_eq!(reply["result"], true);
    }

    #[test]
    fn stream_limit_includes_unrelated_events_and_unterminated_lines() {
        let id = json!(2);
        let comments = ": heartbeat\n\n".repeat(32);
        let rest = io::repeat(b'x').take(RESPONSE_LIMIT - comments.len() as u64 + 1);
        assert!(matches!(
            parse_sse_json(comments.as_bytes().chain(rest), &id),
            Err(Error::Size)
        ));
        let other = b"data: {\"id\":1,\"error\":{}}\n\n";
        assert!(matches!(
            parse_sse_json(&other[..], &id),
            Err(Error::InvalidResponse)
        ));
        assert!(
            parse_sse_json(other.as_slice().chain(OpenStream), &json!(1))
                .unwrap()
                .get("error")
                .is_some()
        );
    }
}
