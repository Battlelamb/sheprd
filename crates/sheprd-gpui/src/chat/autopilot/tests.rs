use super::*;

#[test]
fn a_step_is_claimed_once_across_windows() {
    let now = Instant::now();
    assert!(claim("chat-a", "fix", now));
    assert!(!claim("chat-a", "fix", now + Duration::from_secs(1)));
    assert!(claim("chat-b", "fix", now));
    assert!(claim("chat-a", "fix", now + CLAIM));
}
