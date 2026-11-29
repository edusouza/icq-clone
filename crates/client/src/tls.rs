//! TLS with trust-on-first-use certificate pinning.
//!
//! Servers usually run with a self-signed certificate, so instead of a CA
//! chain we remember the SHA-256 fingerprint of the certificate the first time
//! we connect to a server (like SSH's known_hosts) and refuse connections if
//! it later changes, unless the user explicitly accepts the new one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

/// Information about the TLS session that was established.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsInfo {
    pub fingerprint: String,
    /// The fingerprint was not known before and has now been pinned.
    pub newly_trusted: bool,
}

pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Persistent map of `host:port` to pinned certificate fingerprint.
#[derive(Debug, Default)]
pub struct KnownServers {
    path: Option<PathBuf>,
    map: BTreeMap<String, String>,
}

impl KnownServers {
    pub fn load(path: Option<&Path>) -> KnownServers {
        let map = path
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        KnownServers {
            path: path.map(Path::to_path_buf),
            map,
        }
    }

    pub fn get(&self, server: &str) -> Option<&String> {
        self.map.get(server)
    }

    pub fn set(&mut self, server: &str, fingerprint: &str) -> Result<()> {
        self.map.insert(server.to_string(), fingerprint.to_string());
        self.save()
    }

    pub fn remove(&mut self, server: &str) -> Result<()> {
        self.map.remove(server);
        self.save()
    }

    fn save(&self) -> Result<()> {
        if let Some(path) = &self.path {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(path, serde_json::to_string_pretty(&self.map)?)
                .with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Seen {
    fingerprint: Option<String>,
    mismatch: bool,
}

#[derive(Debug)]
struct PinningVerifier {
    expected: Option<String>,
    accept_changed: bool,
    seen: Arc<Mutex<Seen>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity.as_ref());
        let mut seen = self.seen.lock().unwrap();
        seen.fingerprint = Some(fp.clone());
        match &self.expected {
            Some(expected) if *expected != fp && !self.accept_changed => {
                seen.mismatch = true;
                Err(rustls::Error::General(
                    "server certificate does not match the pinned fingerprint".into(),
                ))
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn host_of(addr: &str) -> &str {
    if let Some(rest) = addr.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        addr.rsplit_once(':').map_or(addr, |(h, _)| h)
    }
}

/// Performs the TLS handshake over `tcp`, pinning the certificate in `known`.
pub async fn connect(
    tcp: TcpStream,
    addr: &str,
    known: &mut KnownServers,
    accept_changed: bool,
) -> Result<(TlsStream<TcpStream>, TlsInfo)> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let expected = known.get(addr).cloned();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let verifier = PinningVerifier {
        expected: expected.clone(),
        accept_changed,
        seen: seen.clone(),
        provider: provider.clone(),
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let name = ServerName::try_from(host_of(addr).to_string())
        .map_err(|e| anyhow!("invalid server name: {e}"))?;

    let stream = match TlsConnector::from(Arc::new(config)).connect(name, tcp).await {
        Ok(s) => s,
        Err(e) => {
            let seen = seen.lock().unwrap();
            if seen.mismatch {
                return Err(anyhow!(
                    "SECURITY WARNING: the certificate of {addr} has changed!\n\
                     Pinned:    {}\nPresented: {}\n\
                     Someone may be intercepting the connection. If the server \
                     operator really replaced the certificate, connect again with \
                     \"trust new certificate\" enabled.",
                    expected.unwrap_or_default(),
                    seen.fingerprint.clone().unwrap_or_default()
                ));
            }
            return Err(anyhow!("TLS handshake with {addr} failed: {e}"));
        }
    };

    let fp = seen
        .lock()
        .unwrap()
        .fingerprint
        .clone()
        .ok_or_else(|| anyhow!("server sent no certificate"))?;
    let newly_trusted = expected.as_deref() != Some(fp.as_str());
    if newly_trusted {
        known.set(addr, &fp)?;
    }
    Ok((
        stream,
        TlsInfo {
            fingerprint: fp,
            newly_trusted,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::host_of;

    #[test]
    fn hosts() {
        assert_eq!(host_of("localhost:5190"), "localhost");
        assert_eq!(host_of("[::1]:5190"), "::1");
        assert_eq!(host_of("10.0.0.1:1"), "10.0.0.1");
    }
}
