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

/// Opt-in live end-to-end test against a real SSH host (for example a Sheprd VM).
///
/// Requires `SHEPRD_SSH_E2E_TARGET` (`user@host:port`), `SHEPRD_SSH_E2E_KEY_PATH`
/// (path to OpenSSH private key authorized on the host), and
/// `SHEPRD_SSH_E2E_HOST_KEY` (`SHA256:...` fingerprint of the host).
#[test]
#[ignore = "requires an explicitly configured live SSH host via SHEPRD_SSH_E2E_* env vars"]
fn ssh_live_host_install_and_enroll() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    use sheprd_remote_control::control::{
        DeviceId,
        host_relay::{Keys, Request},
    };
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let target_raw = std::env::var("SHEPRD_SSH_E2E_TARGET").expect("SHEPRD_SSH_E2E_TARGET");
    let key_path = std::env::var("SHEPRD_SSH_E2E_KEY_PATH").expect("SHEPRD_SSH_E2E_KEY_PATH");
    let expected_fp = std::env::var("SHEPRD_SSH_E2E_HOST_KEY").expect("SHEPRD_SSH_E2E_HOST_KEY");
    let enable_relays = std::env::var("SHEPRD_SSH_E2E_RELAYS")
        .map(|v| v != "0" && v != "false")
        .unwrap_or(true);
    let relays: Vec<Value> = match std::env::var("SHEPRD_SSH_E2E_RELAY_ENDPOINT") {
        Ok(endpoint) if !endpoint.is_empty() => {
            let mut entry = json!({ "endpoint": endpoint, "name": "San Francisco" });
            if let Ok(pin) = std::env::var("SHEPRD_SSH_E2E_RELAY_PIN")
                && !pin.is_empty()
            {
                entry["pin"] = json!(pin);
            }
            vec![entry]
        }
        _ => Vec::new(),
    };
    let private_key = std::fs::read_to_string(&key_path).expect("read private key");

    let target = sheprd_ssh::Target::parse(&target_raw, None).expect("parse target");

    // 1. Real TOFU probe against OpenSSH sshd
    let probed = ok(&json!({
        "call": "ssh_probe_host_key",
        "host": target.host,
        "port": target.port
    }));
    eprintln!("[e2e] probed host key: {probed}");
    assert_eq!(probed["fingerprint_sha256"].as_str().unwrap(), expected_fp);

    // 2. Verify host-key mismatch blocks before auth
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut seed_a = [42u8; 32];
    seed_a[..16].copy_from_slice(&nanos.to_le_bytes());
    let mut seed_b = [43u8; 32];
    seed_b[..16].copy_from_slice(&(nanos ^ 0x55AA).to_le_bytes());
    let mut seed_c = [44u8; 32];
    seed_c[..16].copy_from_slice(&(nanos ^ 0xAA55).to_le_bytes());

    let phone_key = SigningKey::from_slice(&seed_a).unwrap();
    let phone_pub =
        URL_SAFE_NO_PAD.encode(phone_key.verifying_key().to_sec1_point(false).as_bytes());
    let dial_key = SigningKey::from_slice(&seed_b).unwrap();
    let dial_pub = URL_SAFE_NO_PAD.encode(dial_key.verifying_key().to_sec1_point(true).as_bytes());
    let tunnel_pub = URL_SAFE_NO_PAD.encode(seed_c);

    let mismatch_start = ok(&json!({
        "call": "ssh_start_install",
        "request": {
            "target": { "user": target.user, "host": target.host, "port": target.port },
            "auth": { "kind": "private_key", "private_key": private_key },
            "expected_host_key": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "phone": { "name": "VM E2E Phone", "public_key": phone_pub },
            "agents": [],
            "relays": [],
            "enable_relays": false
        }
    }));
    let mismatch_id = mismatch_start["job_id"].as_str().unwrap().to_owned();
    let mut mismatch_final = Value::Null;
    for _ in 0..40 {
        let snap = ok(&json!({ "call": "ssh_poll_install", "job_id": mismatch_id }));
        let phase = snap["phase"].as_str().unwrap();
        if matches!(phase, "failed" | "done" | "cancelled") {
            mismatch_final = snap;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    eprintln!("[e2e] mismatch result: {mismatch_final}");
    assert_eq!(mismatch_final["phase"].as_str().unwrap(), "failed");
    assert_eq!(
        mismatch_final["error_code"].as_str().unwrap(),
        "host_key_mismatch"
    );

    // 3. Full install + enroll (+ optional phone-signed relay-enroll)
    let started = ok(&json!({
        "call": "ssh_start_install",
        "request": {
            "target": { "user": target.user, "host": target.host, "port": target.port },
            "auth": { "kind": "private_key", "private_key": private_key },
            "expected_host_key": expected_fp,
            "phone": { "name": "VM E2E Phone", "public_key": phone_pub },
            "agents": [],
            "relays": relays,
            "enable_relays": enable_relays
        }
    }));
    let job_id = started["job_id"].as_str().unwrap().to_owned();
    let mut submitted_relay = false;
    let mut seen_logs = 0usize;
    let mut final_snap = Value::Null;

    for _ in 0..360 {
        let snap = ok(&json!({ "call": "ssh_poll_install", "job_id": job_id }));
        if let Some(logs) = snap["log_tail"].as_array() {
            for line in logs.iter().skip(seen_logs) {
                if let Some(s) = line.as_str() {
                    eprintln!("[e2e log] {s}");
                }
            }
            seen_logs = logs.len();
        }
        let phase = snap["phase"].as_str().unwrap();
        eprintln!(
            "[e2e] phase={phase} message={}",
            snap["message"].as_str().unwrap_or("")
        );
        if phase == "awaiting_relay_signature" && !submitted_relay {
            submitted_relay = true;
            let enrolled = &snap["enrolled"];
            let fp = enrolled["fingerprint"].as_str().unwrap().to_owned();
            let device = enrolled["device"].as_str().unwrap().to_owned();
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            let mut req = Request {
                fingerprint: fp,
                device: DeviceId(device),
                keys: Keys {
                    dial: dial_pub.clone(),
                    tunnel: tunnel_pub.clone(),
                },
                signed_ms: now_ms,
                signature: String::new(),
            };
            let msg = req.message().expect("relay signing message");
            let sig: Signature = phone_key.sign(&msg);
            req.signature = URL_SAFE_NO_PAD.encode(sig.to_bytes());
            let req_json = serde_json::to_string(&req).unwrap();
            let ack = ok(&json!({
                "call": "ssh_submit_relay_enroll",
                "job_id": job_id,
                "signed_request": req_json
            }));
            eprintln!("[e2e] submitted relay-enroll: {ack}");
        }
        if matches!(phase, "done" | "failed" | "cancelled") {
            final_snap = snap;
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }

    eprintln!(
        "[e2e] final snapshot: {}",
        serde_json::to_string_pretty(&final_snap).unwrap()
    );
    assert_eq!(
        final_snap["phase"].as_str().unwrap(),
        "done",
        "install failed: {:?}",
        final_snap["error"]
    );
    assert!(final_snap["enrolled"]["device"].as_str().is_some());
    assert!(final_snap["enrolled"]["fingerprint"].as_str().is_some());
}

#[test]
fn verify_relay_directory_returns_quic_pin_as_base64url_string() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let directory = include_bytes!(
        "../../../../ios/SheprdRemoteCore/Tests/SheprdFleetLogTests/Fixtures/relays.json"
    );
    let openpgp = include_bytes!(
        "../../../../ios/SheprdRemoteCore/Tests/SheprdFleetLogTests/Fixtures/relays.json.asc"
    );
    let response = ok(&json!({
        "call": "verify_relay_directory",
        "directory": URL_SAFE_NO_PAD.encode(directory),
        "openpgp": URL_SAFE_NO_PAD.encode(openpgp),
        "now": 1_795_852_800u64,
    }));
    let relays = response["relays"].as_array().expect("relays array");
    assert_eq!(relays.len(), 2);
    assert_eq!(
        relays[0]["quic_pin"].as_str(),
        Some("CwavFJ088phCb422oqSczCoLrBYTe4rOm1L5pvaSmj4")
    );
    assert_eq!(
        relays[1]["quic_pin"].as_str(),
        Some("EPheL3TQ_cfMtzIEHjaV1lPx2Ynm-ygKbPRJcyfoj5U")
    );
}
