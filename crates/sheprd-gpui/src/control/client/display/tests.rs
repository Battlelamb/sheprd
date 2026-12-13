use super::*;

#[test]
fn recording_reports_the_saved_file_and_documents_targeting() -> crate::Result<()> {
    let output = recording_output(
        RecordViewer::Tab { id: 3 },
        RecordingStatus::Saved {
            path: "/tmp/demo.mp4".into(),
        },
    )?;
    assert!(output.text.contains("/tmp/demo.mp4"));
    assert_eq!(output.json["status"]["state"], "saved");
    assert_eq!(output.json["viewer"]["id"], 3);
    let help = super::super::help::usage(Some("display"));
    assert!(help.contains("display record start|stop|status"));
    assert!(help.contains("--machine"));
    assert!(help.contains("--tab"));
    Ok(())
}
