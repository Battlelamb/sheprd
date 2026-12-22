//! Guest-only transfers through the existing v1 exec capability. No host
//! paths, host clipboard, shell interpolation or guest installation step.
use super::{
    AgentRequest, BrokerMcpHandler, BrokerTransport, Exec, Map, ToolResult, Value, json, picture,
    tools,
};
use crate::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[derive(Clone, Copy)]
pub(super) enum Operation {
    ReadFile,
    WriteFile,
    ReadClipboard,
    WriteClipboard,
}

pub(super) const MAX_OFFSET: u64 = (1 << 40) - 1;
const CHUNK: usize = 48 * 1024;
pub(super) const ENCODED_CHUNK: usize = CHUNK.div_ceil(3) * 4;
pub(super) const TEXT: usize = 24 * 1024;

// Pass every value as a separate argv element after --. O_EXCL prevents
// overwriting an existing destination, including after a lost reply. Use
// the opened descriptor for all length checks and reject device files.
const FILE: &str = r#"
use Fcntl qw(:DEFAULT :flock O_NOFOLLOW);
my ($mode,$path,$offset,$data)=@ARGV;
my $flags=$mode eq 'read' ? O_RDONLY : O_WRONLY|O_APPEND|($offset ? 0 : O_CREAT|O_EXCL);
sysopen(my $fh,$path,$flags|O_NOFOLLOW|O_NONBLOCK,0600) or exit 2;
-f $fh or exit 3;
flock($fh,($mode eq 'read' ? LOCK_SH : LOCK_EX)|LOCK_NB) or exit 4;
my $size=-s $fh;
if ($mode eq 'read') {
    $offset <= $size or exit 5;
    defined(sysseek($fh,$offset,0)) or exit 6;
    my $count=sysread($fh,my $buf,49153);
    defined($count) && ($count >= $size-$offset || $count==49153) or exit 7;
    print encode_base64($buf,"");
} else {
    $size == $offset or exit 5;
    my $buf=decode_base64($data);
    my $n=syswrite($fh,$buf);
    defined($n) && $n==length($buf) && close($fh) or exit 8;
}
"#;

const CLIPBOARD: &str = r#"
my $mac=$^O eq 'darwin';
$ENV{LC_ALL}='en_US.UTF-8' if $mac;
if ($ARGV[0] eq 'read') {
    my @cmd=$mac ? ('/usr/bin/pbpaste') : ('/usr/bin/wl-paste','--no-newline','--type','text');
    open(my $fh,'-|',@cmd) or exit 2;
    my $n=read($fh,my $buf,24577);
    defined($n) && $n<=24576 && close($fh) or exit 3;
    print encode_base64($buf,"");
} else {
    my @cmd=$mac ? ('/usr/bin/pbcopy') : ('/usr/bin/wl-copy','--type','text/plain;charset=utf-8');
    open(my $fh,'|-',@cmd) or exit 2;
    print {$fh} decode_base64($ARGV[1]) or exit 3;
    close($fh) or exit 3;
}
"#;

fn command(script: &str, mode: &str) -> Vec<String> {
    ["/usr/bin/perl", "-MMIME::Base64", "-e", script, "--", mode]
        .map(str::to_owned)
        .into()
}

fn refused(message: &str) -> Error {
    Error::AgentRefused {
        message: message.into(),
    }
}

impl<T: BrokerTransport> BrokerMcpHandler<T> {
    fn exchange_bytes(&mut self, name: &str, argv: Vec<String>, limit: usize) -> Result<Vec<u8>> {
        let payload = self.guest_request(
            name,
            AgentRequest::Exec {
                argv,
                cwd: None,
                timeout_ms: 10_000,
            },
        )?;
        let exec: Exec = sheprd_machine_protocol::parse_value(payload)?;
        if exec.timed_out || exec.truncated || exec.stdout.len() > limit.div_ceil(3) * 4 {
            return Err(refused(
                "guest transfer timed out or exceeded its byte limit",
            ));
        }
        if exec.status != Some(0) {
            return Err(refused(match exec.status {
                Some(5) => "guest file length does not match offset",
                _ => {
                    "guest transfer failed. Check path, permissions, guest Perl with MIME::Base64 and clipboard utilities"
                }
            }));
        }
        STANDARD
            .decode(exec.stdout)
            .ok()
            .filter(|data| data.len() <= limit)
            .ok_or_else(|| refused("invalid guest transfer data"))
    }

    pub(super) fn transfer(
        &mut self,
        tool: Operation,
        args: &Map<String, Value>,
    ) -> Result<ToolResult> {
        let name =
            tools::req_str(args, "name", tools::MAX_NAME_LEN).map_err(Error::InvalidRequest)?;
        let field = |key, limit| {
            tools::opt_str(args, key, limit)
                .map_err(Error::InvalidRequest)?
                .ok_or_else(|| Error::InvalidRequest(format!("missing {key}")))
        };
        let write = matches!(tool, Operation::WriteFile | Operation::WriteClipboard);
        let mode = if write { "write" } else { "read" };
        if matches!(tool, Operation::ReadClipboard | Operation::WriteClipboard) {
            let mut argv = command(CLIPBOARD, mode);
            if write {
                let text = field("text", TEXT)?;
                argv.push(STANDARD.encode(text));
                self.exchange_bytes(name, argv, 0)?;
                return Ok(ToolResult::structured(
                    "Guest clipboard updated",
                    picture::json_object(json!({"bytes":text.len()})),
                ));
            }
            let bytes = self.exchange_bytes(name, argv, TEXT)?;
            let text =
                String::from_utf8(bytes).map_err(|_| refused("guest clipboard is not UTF-8"))?;
            // Leave room for JSON escaping in both content blocks.
            let summary = if text.len() <= 16 * 1024 {
                text.as_str()
            } else {
                "Guest clipboard text in structuredContent.text"
            };
            return Ok(ToolResult::structured(
                summary,
                picture::json_object(json!({"text":text})),
            ));
        }
        let path = field("path", tools::MAX_ARG_LEN)?;
        if !path.starts_with('/') || path.contains('\0') {
            return Err(Error::InvalidRequest(
                "expected an absolute guest path".into(),
            ));
        }
        let offset = tools::opt_u64(args, "offset", 0, MAX_OFFSET)
            .map_err(Error::InvalidRequest)?
            .unwrap_or(0);
        let mut argv = command(FILE, mode);
        argv.extend([path.into(), offset.to_string()]);
        if write {
            let data = field("data", ENCODED_CHUNK)?;
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| Error::InvalidRequest("expected standard base64".into()))?
                .len();
            argv.push(data.into());
            self.exchange_bytes(name, argv, 0)?;
            return Ok(ToolResult::structured(
                format!("Wrote {bytes} bytes"),
                picture::json_object(json!({"bytes":bytes,"next_offset":offset+bytes as u64})),
            ));
        }
        let mut data = self.exchange_bytes(name, argv, CHUNK + 1)?;
        let eof = data.len() <= CHUNK;
        data.truncate(CHUNK);
        Ok(ToolResult::structured(
            format!("Read {} bytes", data.len()),
            picture::json_object(
                json!({"data":STANDARD.encode(&data),"next_offset":offset+data.len() as u64,"eof":eof}),
            ),
        ))
    }
}
