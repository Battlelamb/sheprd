use crate::{
    AuthMethod, CodingAgent, Error, RelayConfigEntry, RemoteArch, RemoteOs, Target, client,
    generate_ed25519, inspect_private_key, scripts,
};
use russh::{
    Channel, ChannelId,
    keys::{PrivateKey, PublicKey, ssh_key::private::Ed25519Keypair},
    server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::watch};

#[test]
fn parses_valid_targets() {
    assert_eq!(
        Target::parse("alice@example.com", None).unwrap(),
        Target {
            user: "alice".into(),
            host: "example.com".into(),
            port: 22,
        }
    );
    assert_eq!(
        Target::parse("ssh://bob@10.0.0.5:2222/", None).unwrap(),
        Target {
            user: "bob".into(),
            host: "10.0.0.5".into(),
            port: 2222,
        }
    );
    assert_eq!(
        Target::parse("root@[2001:db8::1]:2200", None).unwrap(),
        Target {
            user: "root".into(),
            host: "2001:db8::1".into(),
            port: 2200,
        }
    );
    assert_eq!(
        Target::parse("studio.local", Some("penso")).unwrap(),
        Target {
            user: "penso".into(),
            host: "studio.local".into(),
            port: 22,
        }
    );
}

#[test]
fn rejects_malicious_targets() {
    assert!(Target::parse("-oProxyCommand=evil@host", None).is_err());
    assert!(Target::parse("alice@host;rm -rf /", None).is_err());
    assert!(Target::parse("alice@host:0", None).is_err());
    assert!(Target::parse("alice@host:99999", None).is_err());
    assert!(Target::parse("hostonly", None).is_err());
}

#[test]
fn generates_and_inspects_ed25519_keypair() {
    let generated = generate_ed25519("iphone-test").unwrap();
    assert_eq!(generated.algorithm, "ssh-ed25519");
    assert!(
        generated
            .private_key_openssh
            .contains("BEGIN OPENSSH PRIVATE KEY")
    );
    assert!(generated.public_key_openssh.starts_with("ssh-ed25519 "));
    assert!(generated.public_key_openssh.ends_with(" iphone-test"));
    assert!(generated.fingerprint_sha256.starts_with("SHA256:"));

    let inspected = inspect_private_key(&generated.private_key_openssh, None).unwrap();
    assert_eq!(inspected.algorithm, generated.algorithm);
    assert_eq!(inspected.fingerprint_sha256, generated.fingerprint_sha256);
}

#[test]
fn parses_preflight_output() {
    let sample = "\
OS=Linux
ARCH=x86_64
PRETTY=Ubuntu 24.04.1 LTS
HOST=devbox
USER=penso
HOME=/home/penso
CURL=1
CHECKSUM=1
SYSTEMD=1
LAUNCHCTL=0
CORE=0
DAEMON=0
APP=0
AGENTS=claude,codex
";
    let info = scripts::parse_preflight(sample).unwrap();
    assert_eq!(info.os, RemoteOs::Linux);
    assert_eq!(info.arch, RemoteArch::X86_64);
    assert_eq!(info.os_pretty, "Ubuntu 24.04.1 LTS");
    assert_eq!(info.hostname, "devbox");
    assert!(info.has_curl);
    assert!(info.has_systemd_user);
    assert!(!info.has_core);
    assert_eq!(info.existing_agents, vec!["claude", "codex"]);
}

#[test]
fn renders_core_and_service_scripts_safely() {
    let core = scripts::install_core_script(RemoteOs::Linux, RemoteArch::Aarch64).unwrap();
    assert!(core.contains("herdr-core-linux-aarch64.tar.gz"));
    assert!(core.contains("herdr-core"));

    let mac_core = scripts::install_core_script(RemoteOs::Macos, RemoteArch::Aarch64).unwrap();
    assert!(mac_core.contains("herdr-core-macos-aarch64.tar.gz"));

    let svc = scripts::configure_services_script(
        RemoteOs::Linux,
        &[RelayConfigEntry {
            endpoint: "https://us1.relay.sheprd.org".into(),
            name: Some("US East".into()),
            pin: Some("abc123".into()),
        }],
    )
    .unwrap();
    assert!(svc.contains("https://us1.relay.sheprd.org"));
    assert!(svc.contains("herdr-core.service"));

    assert!(
        scripts::configure_services_script(
            RemoteOs::Linux,
            &[RelayConfigEntry {
                endpoint: "http://insecure.example".into(),
                name: None,
                pin: None,
            }],
        )
        .is_err()
    );

    let agents = scripts::install_agents_script(
        RemoteOs::Linux,
        RemoteArch::X86_64,
        &[CodingAgent::Claude, CodingAgent::Codex],
    );
    assert!(agents.contains("claude-agent-acp"));
    assert!(agents.contains("@openai/codex"));
}

#[derive(Clone)]
struct MockServer {
    allowed_user: String,
    allowed_password: String,
    allowed_pubkey: PublicKey,
}

impl server::Server for MockServer {
    type Handler = MockHandler;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self::Handler {
        MockHandler {
            allowed_user: self.allowed_user.clone(),
            allowed_password: self.allowed_password.clone(),
            allowed_pubkey: self.allowed_pubkey.clone(),
        }
    }
}

struct MockHandler {
    allowed_user: String,
    allowed_password: String,
    allowed_pubkey: PublicKey,
}

impl server::Handler for MockHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == self.allowed_user && password == self.allowed_password {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey_offered(
        &mut self,
        user: &str,
        offer: server::PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        if user == self.allowed_user
            && offer.public_key.key_data() == self.allowed_pubkey.key_data()
        {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        public_key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if user == self.allowed_user
            && public_key.public_key.key_data() == self.allowed_pubkey.key_data()
        {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data);
        let reply = format!("ok:{cmd}\n");
        session.data(channel, reply)?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }
}

#[tokio::test]
async fn probe_pin_mismatch_auth_and_exec_against_mock_ssh_server() {
    let host_seed = [7u8; 32];
    let host_key =
        PrivateKey::new(Ed25519Keypair::from_seed(&host_seed).into(), "mock-host").unwrap();
    let expected_fp = crate::keys::format_public_key(host_key.public_key()).fingerprint_sha256;

    let user_key = generate_ed25519("tester").unwrap();
    let decoded_user =
        crate::keys::decode_private_key(&user_key.private_key_openssh, None).unwrap();

    let mut cfg = server::Config::default();
    cfg.keys.push(host_key);
    let cfg = Arc::new(cfg);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut server = MockServer {
        allowed_user: "alice".into(),
        allowed_password: "secret-password".into(),
        allowed_pubkey: decoded_user.public_key().clone(),
    };

    let server_task = tokio::spawn(async move {
        let _ = server.run_on_socket(cfg, &listener).await;
    });

    // 1. TOFU host key probe.
    let probed = client::probe_host_key("127.0.0.1", addr.port(), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(probed.algorithm, "ssh-ed25519");
    assert_eq!(probed.fingerprint_sha256, expected_fp);

    let target = Target {
        user: "alice".into(),
        host: "127.0.0.1".into(),
        port: addr.port(),
    };

    // 2. Host key mismatch is strictly blocked.
    let mismatch = client::connect_and_auth(
        &target,
        &AuthMethod::Password {
            password: "secret-password".into(),
        },
        "SHA256:wrongfingerprint",
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(mismatch, Err(Error::HostKeyMismatch { .. })));

    // 3. Password auth + exec works when pinned key matches.
    let handle = client::connect_and_auth(
        &target,
        &AuthMethod::Password {
            password: "secret-password".into(),
        },
        &expected_fp,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    let (_tx, rx) = watch::channel(false);
    let mut lines = Vec::new();
    let out = client::exec_script(
        &handle,
        "echo hello",
        None,
        |line| lines.push(line.to_owned()),
        rx,
    )
    .await
    .unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.contains("echo hello"));
    assert!(!lines.is_empty());
    client::disconnect(&handle).await;

    // 4. Private key auth works too.
    let handle = client::connect_and_auth(
        &target,
        &AuthMethod::PrivateKey {
            private_key: user_key.private_key_openssh,
            passphrase: None,
        },
        &expected_fp,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    client::disconnect(&handle).await;

    server_task.abort();
}
