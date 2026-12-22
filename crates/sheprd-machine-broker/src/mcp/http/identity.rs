//! A stable, per-owner leaf certificate lets clients authenticate the server
//! before sending even a temporary host key. Never install a system trust root.
use crate::{Error, Result, auth};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
    sync::Arc,
};

pub(super) struct Identity {
    pub(super) tls: Arc<rustls::ServerConfig>,
    pub(super) certificate: CertificateDer<'static>,
}

pub(super) fn load(dir: &Path) -> Result<Identity> {
    // Never change the mode of a caller-supplied existing directory.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let parent = fs::symlink_metadata(dir)?;
    let uid = rustix::process::geteuid().as_raw();
    if !parent.is_dir() || parent.uid() != uid || parent.mode() & 0o077 != 0 {
        return Err(Error::InvalidRequest(
            "host identity requires a private directory".into(),
        ));
    }
    let path = dir.join("host-identity.pem");
    if let Err(err) = fs::symlink_metadata(&path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(err.into());
        }
        let identity = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
            .map_err(std::io::Error::other)?;
        let pem = identity.cert.pem() + &identity.signing_key.serialize_pem();
        auth::write_private_file(&path, pem.as_bytes())?;
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o077 != 0 || meta.len() > 16384 {
        return Err(Error::InvalidRequest(
            "invalid host identity file or permissions".into(),
        ));
    }
    let pem = fs::read(path)?;
    let certificate = CertificateDer::from_pem_slice(&pem).map_err(std::io::Error::other)?;
    let key = PrivateKeyDer::from_pem_slice(&pem).map_err(std::io::Error::other)?;
    let tls = rustls::ServerConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .map_err(std::io::Error::other)?
    .with_no_client_auth()
    .with_single_cert(vec![certificate.clone()], key)
    .map_err(std::io::Error::other)?;
    Ok(Identity {
        tls: Arc::new(tls),
        certificate,
    })
}

/// Re-encode only the public certificate. The file also contains a private key.
pub fn certificate(dir: &Path) -> Result<String> {
    let der = load(dir)?.certificate;
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in der.chunks(48) {
        STANDARD.encode_string(chunk, &mut pem);
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    Ok(pem)
}
