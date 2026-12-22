//! Lease-scoped boot configuration and guest JPEG observations.
use super::{
    AgentRequest, BrokerMcpHandler, BrokerTransport, FrameReply, Map, Reply, Request, ToolResult,
    Value, json, picture, tools,
};
use crate::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sheprd_machine_screen::{
    MAX_SCREEN_DIMENSION, MAX_STREAM_JPEG_BYTES, validate_jpeg_dimensions,
};
use sheprd_mcp::Content;

/// Keep the hash and input scale together. A different screenshot or lease
/// invalidates the client's previous incremental frame.
pub(super) struct Observation {
    pub scale: f64,
    pub hash: Option<String>,
}

pub(super) struct Frame {
    pub jpeg: Vec<u8>,
    pub hash: String,
    width: u32,
    height: u32,
    screen: (u32, u32),
}

fn invalid(reason: &str) -> Error {
    Error::AgentRefused {
        message: reason.into(),
    }
}

impl Frame {
    pub fn parse(payload: Value, since: Option<&str>) -> Result<Self> {
        let frame: FrameReply = sheprd_machine_protocol::parse_value(payload)?;
        let screen = (frame.width, frame.height);
        if frame.hash.is_empty()
            || frame.hash.len() > 128
            || frame.hash.chars().any(char::is_control)
            || frame.width.min(frame.height) == 0
            || frame.width.max(frame.height) > MAX_SCREEN_DIMENSION
        {
            return Err(invalid("invalid frame metadata"));
        }
        let mut jpeg = Vec::new();
        let (width, height) = match frame.jpeg {
            None if Some(frame.hash.as_str()) == since => (0, 0),
            Some(data) if data.len() <= MAX_STREAM_JPEG_BYTES.div_ceil(3) * 4 => {
                jpeg = STANDARD
                    .decode(data)
                    .map_err(|_| invalid("invalid JPEG encoding"))?;
                if jpeg.len() > MAX_STREAM_JPEG_BYTES || !jpeg.ends_with(&[255, 217]) {
                    return Err(invalid("incomplete or oversized frame"));
                }
                validate_jpeg_dimensions(&jpeg, screen)
                    .ok_or_else(|| invalid("invalid JPEG dimensions"))?
            }
            _ => return Err(invalid("missing or oversized guest frame")),
        };
        Ok(Self {
            jpeg,
            hash: frame.hash,
            width,
            height,
            screen,
        })
    }
}

impl<T: BrokerTransport> BrokerMcpHandler<T> {
    pub(super) fn guest_request(&mut self, name: &str, request: AgentRequest) -> Result<Value> {
        let lease_id = self.require_lease(name).map_err(Error::Unauthorized)?;
        let Reply::Agent { payload } =
            self.machine_request(name, Request::Agent { lease_id, request })?
        else {
            return Err(Error::Internal("expected guest response".into()));
        };
        Ok(payload)
    }

    pub(super) fn settings(
        &mut self,
        args: &Map<String, Value>,
        write: bool,
    ) -> Result<ToolResult> {
        let name =
            tools::req_str(args, "name", tools::MAX_NAME_LEN).map_err(Error::InvalidRequest)?;
        let number = |key| {
            tools::opt_u64(args, key, 2, u16::MAX.into())
                .map(|v| v.map(|n| n as u16))
                .map_err(Error::InvalidRequest)
        };
        let cpus = number("cpus")?;
        let memory_gib = number("memory_gib")?;
        let display = tools::opt_str(args, "display", 32)
            .map_err(Error::InvalidRequest)?
            .map(str::to_owned);
        if write != (cpus.is_some() || memory_gib.is_some() || display.is_some()) {
            return Err(Error::InvalidRequest(
                "use vm_configure with at least one setting or vm_settings with name only".into(),
            ));
        }
        let lease_id = self.require_lease(name).map_err(Error::Unauthorized)?;
        let Reply::Settings {
            cpus,
            memory_gib,
            display,
        } = self.machine_request(
            name,
            Request::Configure {
                lease_id,
                cpus,
                memory_gib,
                display,
            },
        )?
        else {
            return Err(Error::Internal("expected settings".into()));
        };
        Ok(ToolResult::structured(
            format!("Next cold boot of {name}: {cpus} CPUs, {memory_gib} GiB, {display}"),
            picture::json_object(
                json!({ "name":name,"cpus":cpus,"memory_gib":memory_gib,"display":display }),
            ),
        ))
    }

    pub(super) fn frame(&mut self, args: &Map<String, Value>) -> Result<ToolResult> {
        let name =
            tools::req_str(args, "name", tools::MAX_NAME_LEN).map_err(Error::InvalidRequest)?;
        let since = tools::opt_str(args, "since", 128)
            .map_err(Error::InvalidRequest)?
            .filter(|hash| {
                self.scales
                    .get(name)
                    .and_then(|image| image.hash.as_deref())
                    == Some(*hash)
            });
        for (width, quality) in [(1024, 65), (640, 45), (320, 35)] {
            let payload = self.guest_request(
                name,
                AgentRequest::Frame {
                    width,
                    quality,
                    since: since.map(str::to_owned),
                },
            )?;
            let frame = Frame::parse(payload, since)?;
            if frame.jpeg.is_empty() {
                return Ok(ToolResult::structured(
                    "Screen unchanged",
                    picture::json_object(json!({"name":name,"hash":frame.hash,"changed":false})),
                ));
            }
            if frame.jpeg.len() > picture::MAX_JPEG {
                continue;
            }
            let scale = f64::from(frame.screen.0) / f64::from(frame.width);
            self.scales.insert(
                name.into(),
                Observation {
                    scale,
                    hash: Some(frame.hash.clone()),
                },
            );
            let mut result = ToolResult::structured(
                format!("Frame of {name}. Use image coordinates directly."),
                picture::json_object(json!({
                    "name":name, "hash":frame.hash, "changed":true, "width":frame.width, "height":frame.height,
                    "screen_width":frame.screen.0,"screen_height":frame.screen.1,"click_scale":scale
                })),
            );
            result.content.insert(
                0,
                Content::Image {
                    data: STANDARD.encode(frame.jpeg),
                    mime_type: "image/jpeg".into(),
                },
            );
            return Ok(result);
        }
        Err(invalid("frame exceeds MCP message budget"))
    }
}
