use super::*;
use sheprd_chat_protocol::find::MAX_PLACES;

fn write(find: &Find) -> tempfile::TempPath {
    let file = tempfile::NamedTempFile::new().unwrap();
    serde_json::to_writer(file.as_file(), find).unwrap();
    file.into_temp_path()
}

#[test]
fn the_file_is_read_once_and_removed() {
    let find = Find {
        prompt: "Find “2206”".into(),
        places: "- Analytics · sheprd://chat/p1?on=local\n".into(),
        ask: false,
    };
    let path = write(&find);
    assert_eq!(take(&path).unwrap(), find);
    assert!(!path.exists());
    assert!(matches!(take(&path), Err(Error::Read { .. })));
}

#[test]
fn a_file_past_its_bounds_is_refused_and_still_removed() {
    let path = write(&Find {
        prompt: String::new(),
        places: "x".repeat(MAX_PLACES + 1),
        ask: false,
    });
    assert!(matches!(take(&path), Err(Error::TooLong)));
    assert!(!path.exists());
}
