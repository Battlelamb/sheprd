//! CLI parsing for `sheprd display list|open|close|record|screenshot`.

use super::{Args, CliError};
use sheprd_control_protocol::protocol::display::{RecordAction, RecordViewer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayCommand {
    Device {
        target: String,
        pane: Option<String>,
        mode: crate::control::protocol::display::DeviceMode,
    },
    List {
        host: Option<String>,
    },
    Open {
        target: String,
        pane: Option<String>,
        host: Option<String>,
    },
    Close {
        pane: Option<String>,
    },
    Record {
        action: RecordAction,
        viewer: RecordViewer,
    },
    Screenshot {
        target: String,
        path: String,
        host: Option<String>,
        width: Option<u32>,
    },
}

pub(super) fn display(args: &mut Args) -> Result<DisplayCommand, CliError> {
    let Some(verb) = args.verb() else {
        let host = args.text_option("--host")?;
        args.finish()?;
        return Ok(DisplayCommand::List { host });
    };
    match verb.to_str() {
        Some("list") => {
            let host = args.text_option("--host")?;
            args.finish()?;
            Ok(DisplayCommand::List { host })
        }
        Some("device") => {
            use crate::control::protocol::display::DeviceMode;
            let pane = args.text_option("--pane")?;
            let mode = if args.flag("--detach") {
                DeviceMode::Detach
            } else if args.flag("--status") {
                DeviceMode::Status
            } else if let Some(input) = args.text_option("--input")? {
                DeviceMode::Input(input)
            } else {
                DeviceMode::Attach
            };
            let target = args.required_text("TARGET")?;
            args.finish()?;
            Ok(DisplayCommand::Device { target, pane, mode })
        }
        Some("open") => {
            let pane = args.text_option("--pane")?;
            let host = args.text_option("--host")?;
            let target = match args.text_option("--target")? {
                Some(t) => t,
                None => args.required_text("TARGET")?,
            };
            args.finish()?;
            Ok(DisplayCommand::Open { target, pane, host })
        }
        Some("close") => {
            let pane = args.text_option("--pane")?;
            args.finish()?;
            Ok(DisplayCommand::Close { pane })
        }
        Some("record") => {
            let pane = args.text_option("--pane")?;
            let machine = args.flag("--machine");
            let viewer = match args.text_option("--tab")? {
                Some(_) if pane.is_some() || machine => {
                    return Err(CliError::InvalidValue("--tab"));
                }
                Some(id) => RecordViewer::Tab {
                    id: id.parse().map_err(|_| CliError::InvalidValue("--tab"))?,
                },
                None => RecordViewer::Chat { pane, machine },
            };
            let action = match args.required_text("start|stop|status")?.as_str() {
                "start" => RecordAction::Start,
                "stop" => RecordAction::Stop,
                "status" => RecordAction::Status,
                _ => return Err(CliError::InvalidValue("start|stop|status")),
            };
            args.finish()?;
            Ok(DisplayCommand::Record { action, viewer })
        }
        Some("screenshot") => {
            let host = args.text_option("--host")?;
            let width = args
                .text_option("--width")?
                .map(|raw| {
                    raw.parse::<u32>()
                        .map_err(|_| CliError::InvalidValue("--width"))
                })
                .transpose()?;
            let target = match args.text_option("--target")? {
                Some(t) => t,
                None => args.required_text("TARGET")?,
            };
            let path = match args.text_option("--out")? {
                Some(p) => p,
                None => args.required_text("PATH")?,
            };
            args.finish()?;
            Ok(DisplayCommand::Screenshot {
                target,
                path,
                host,
                width,
            })
        }
        _ => Err(super::unknown("display", verb)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_never_combines_detach_and_input() {
        let parse =
            |words: &[&str]| display(&mut Args::new(words.iter().map(Into::into), "display"));
        assert!(matches!(
            parse(&["device", "android:emulator-5554", "--pane", "p", "--status"]),
            Ok(DisplayCommand::Device { pane: Some(_), .. })
        ));
        assert!(
            parse(&[
                "device",
                "android:emulator-5554",
                "--input",
                "{}",
                "--detach"
            ])
            .is_err()
        );
    }
}
