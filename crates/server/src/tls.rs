//! TLS setup: load a certificate/key pair or generate a self-signed one.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};

pub struct TlsSetup {
    pub config: Arc<rustls::ServerConfig>,
    /// SHA-256 fingerprint of the leaf certificate, as colon-separated hex.
    pub fingerprint: String,
    pub cert_path: PathBuf,
}

pub fn fingerprint(cert: &[u8]) -> String {
    let digest = Sha256::digest(cert);
    digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Loads `cert`/`key`; when neither exists, generates a self-signed pair at
/// those paths for `hostnames`.
pub fn load_or_generate(cert: &Path, key: &Path, hostnames: &[String]) -> Result<TlsSetup> {
    match (cert.exists(), key.exists()) {
        (true, true) => {}
        (false, false) => generate(cert, key, hostnames)?,
        _ => bail!(
            "only one of {} and {} exists; provide both or neither",
            cert.display(),
            key.display()
        ),
    }

    let certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut BufReader::new(fs::File::open(cert)?))
            .collect::<Result<_, _>>()
            .with_context(|| format!("reading certificates from {}", cert.display()))?;
    let Some(leaf) = certs.first() else {
        bail!("no certificate found in {}", cert.display());
    };
    let fp = fingerprint(leaf.as_ref());
    let key: PrivateKeyDer<'static> =
        rustls_pemfile::private_key(&mut BufReader::new(fs::File::open(key)?))
            .with_context(|| format!("reading private key from {}", key.display()))?
            .context("no private key found")?;

    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .context("building TLS configuration")?;

    Ok(TlsSetup {
        config: Arc::new(config),
        fingerprint: fp,
        cert_path: cert.to_path_buf(),
    })
}

fn generate(cert: &Path, key: &Path, hostnames: &[String]) -> Result<()> {
    let mut names = hostnames.to_vec();
    for default in ["localhost", "127.0.0.1", "::1"] {
        if !names.iter().any(|n| n == default) {
            names.push(default.to_string());
        }
    }
    let rcgen::CertifiedKey { cert: c, key_pair } =
        rcgen::generate_simple_self_signed(names).context("generating self-signed cert")?;
    for p in [cert, key] {
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir)?;
        }
    }
    fs::write(cert, c.pem())?;
    write_private(key, key_pair.serialize_pem().as_bytes())?;
    tracing::info!("generated self-signed certificate at {}", cert.display());
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    fs::write(path, data)?;
    Ok(())
}
