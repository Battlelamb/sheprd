use super::*;

#[test]
fn only_matching_bounded_frames_or_conditional_replies_are_served() -> Result<(), StatusCode> {
    let mut frame = Frame {
        width: 1280,
        height: 720,
        hash: "A+/=".into(),
        jpeg: None,
    };
    assert_eq!(
        image(frame.clone(), None).err(),
        Some(StatusCode::BAD_GATEWAY)
    );
    assert_eq!(
        image(frame.clone(), Some("A+/="))?.status(),
        StatusCode::NOT_MODIFIED
    );
    frame.jpeg = Some("/9j/wAARCAFoAoADASIAAhEBAxEB/9k=".into());
    let response = image(frame.clone(), None)?;
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    frame.width = 32;
    assert!(image(frame.clone(), None).is_err());
    frame.width = 1280;
    frame.jpeg = Some("invalid".into());
    assert!(image(frame.clone(), None).is_err());
    frame.hash = "bad\nheader".into();
    assert!(image(frame, Some("bad\nheader")).is_err());
    Ok(())
}
