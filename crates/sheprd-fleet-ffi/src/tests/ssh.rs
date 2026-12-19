use super::*;

#[test]
fn ssh_key_generation_inspection_and_missing_job_round_trip() {
    let generated = ok(&json!({
        "call": "ssh_generate_key",
        "comment": "pixel-9"
    }));
    let priv_key = generated["private_key_openssh"].as_str().unwrap();
    let fp = generated["fingerprint_sha256"].as_str().unwrap();
    assert!(priv_key.contains("OPENSSH PRIVATE KEY"));
    assert!(fp.starts_with("SHA256:"));

    let inspected = ok(&json!({
        "call": "ssh_inspect_key",
        "private_key": priv_key
    }));
    assert_eq!(inspected["fingerprint_sha256"].as_str().unwrap(), fp);

    let err = refused(&json!({
        "call": "ssh_poll_install",
        "job_id": "nonexistent"
    }));
    assert_eq!(err["kind"].as_str().unwrap(), "ssh");
    assert_eq!(err["rule"].as_str().unwrap(), "job_not_found");
}
