// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! SSL certificate discovery and self-signed generation.
//!
//! Mirrors `wiregate/modules/Config/SSLCertManager.py`: explicit CLI paths,
//! then `SSL_CERTFILE`/`SSL_KEYFILE`, then the standard WireGate locations,
//! and finally an auto-generated self-signed certificate in `/WireGate/SSL_CERT`
//! (or `./SSL_CERT` when that directory is not writable).

use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use time::{Duration, OffsetDateTime};
use x509_parser::pem::parse_x509_pem;
use x509_parser::prelude::{FromDer, X509Certificate};

pub const CERT_FILENAME: &str = "cert.pem";
pub const KEY_FILENAME: &str = "key.pem";
pub const DEFAULT_SSL_DIR: &str = "/WireGate/SSL_CERT";

/// A validated certificate/key pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificatePaths {
    pub cert: PathBuf,
    pub key: PathBuf,
    /// True when the pair was produced by the self-signed generator.
    pub generated: bool,
}

impl CertificatePaths {
    pub fn new(cert: impl Into<PathBuf>, key: impl Into<PathBuf>) -> Self {
        Self {
            cert: cert.into(),
            key: key.into(),
            generated: false,
        }
    }
}

/// Standard search locations, in the same order as the Python implementation.
pub fn standard_locations() -> Vec<PathBuf> {
    vec![
        PathBuf::from(DEFAULT_SSL_DIR),
        PathBuf::from("./SSL_CERT"),
        PathBuf::from("./configs/ssl"),
        PathBuf::from("/etc/ssl/wiregate"),
    ]
}

/// Both files must exist, be regular files and be readable.
pub fn validate_pair(cert: impl AsRef<Path>, key: impl AsRef<Path>) -> bool {
    fn readable(path: &Path) -> bool {
        path.is_file() && std::fs::File::open(path).is_ok()
    }
    readable(cert.as_ref()) && readable(key.as_ref())
}

fn explicit_pair(cert: Option<&Path>, key: Option<&Path>) -> Option<CertificatePaths> {
    let cert = cert?;
    let key = key?;
    validate_pair(cert, key).then(|| CertificatePaths::new(cert, key))
}

/// Locate an existing certificate pair without generating anything.
pub fn discover_certificates(
    explicit_cert: Option<&Path>,
    explicit_key: Option<&Path>,
    env_cert: Option<&Path>,
    env_key: Option<&Path>,
) -> Option<CertificatePaths> {
    if let Some(paths) = explicit_pair(explicit_cert, explicit_key) {
        return Some(paths);
    }
    if let Some(paths) = explicit_pair(env_cert, env_key) {
        return Some(paths);
    }
    standard_locations().into_iter().find_map(|directory| {
        let cert = directory.join(CERT_FILENAME);
        let key = directory.join(KEY_FILENAME);
        validate_pair(&cert, &key).then(|| CertificatePaths::new(cert, key))
    })
}

/// Discover a pair, generating a self-signed certificate when none exists.
pub fn ensure_certificates(
    explicit_cert: Option<&Path>,
    explicit_key: Option<&Path>,
    env_cert: Option<&Path>,
    env_key: Option<&Path>,
) -> Result<CertificatePaths> {
    if let Some(paths) = discover_certificates(explicit_cert, explicit_key, env_cert, env_key) {
        return Ok(paths);
    }
    generate_self_signed()
}

/// Generate (or reuse) a self-signed certificate in the standard writable
/// directory. The private key is written with mode 0600 and the certificate
/// with mode 0644, matching the Python implementation.
pub fn generate_self_signed() -> Result<CertificatePaths> {
    let mut last_error = None;
    for directory in [
        PathBuf::from(DEFAULT_SSL_DIR),
        PathBuf::from("./SSL_CERT"),
        PathBuf::from("./configs/ssl"),
    ] {
        match generate_in(&directory) {
            Ok(paths) => return Ok(paths),
            Err(error) => {
                last_error = Some(error.context(format!(
                    "failed to generate certificates in {}",
                    directory.display()
                )));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no writable SSL certificate directory")))
}

fn generate_in(directory: &Path) -> Result<CertificatePaths> {
    std::fs::create_dir_all(directory)
        .with_context(|| format!("cannot create {}", directory.display()))?;
    let cert_path = directory.join(CERT_FILENAME);
    let key_path = directory.join(KEY_FILENAME);

    // The generator is only reached when discovery did not find a usable pair,
    // but a directly-invoked generation should still reuse a fresh pair.
    if validate_pair(&cert_path, &key_path) && !expires_within(&cert_path, 30 * 24 * 60 * 60) {
        return Ok(CertificatePaths {
            cert: cert_path,
            key: key_path,
            generated: true,
        });
    }

    let names = vec![
        "localhost".to_string(),
        "wiregate".to_string(),
        "wiregate.local".to_string(),
        "*.local".to_string(),
        "127.0.0.1".to_string(),
        "10.2.0.3".to_string(),
        "0.0.0.0".to_string(),
    ];
    let mut params = CertificateParams::new(names)?;
    params.distinguished_name.push(DnType::CountryName, "US");
    params
        .distinguished_name
        .push(DnType::StateOrProvinceName, "State");
    params.distinguished_name.push(DnType::LocalityName, "City");
    params
        .distinguished_name
        .push(DnType::OrganizationName, "WireGate");
    params
        .distinguished_name
        .push(DnType::CommonName, "wiregate.local");
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::hours(1);
    params.not_after = now + Duration::days(365);
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));

    let key = KeyPair::generate().context("failed to generate a private key")?;
    let certificate = params
        .self_signed(&key)
        .context("failed to sign the self-signed certificate")?;

    wiregate_system::fsutil::atomic_write_sync(&cert_path, certificate.pem().as_bytes())
        .with_context(|| format!("cannot write {}", cert_path.display()))?;
    wiregate_system::fsutil::atomic_write_sync(&key_path, key.serialize_pem().as_bytes())
        .with_context(|| format!("cannot write {}", key_path.display()))?;
    set_mode(&cert_path, 0o644);
    set_mode(&key_path, 0o600);

    Ok(CertificatePaths {
        cert: cert_path,
        key: key_path,
        generated: true,
    })
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

/// True when the certificate is invalid, unreadable, or expires within
/// `seconds`. Python regenerates self-signed certificates with less than
/// 30 days of validity left.
pub fn expires_within(cert_path: &Path, seconds: i64) -> bool {
    let Ok(bytes) = std::fs::read(cert_path) else {
        return true;
    };
    let Ok((_, pem)) = parse_x509_pem(&bytes) else {
        return true;
    };
    let Ok((_, certificate)) = X509Certificate::from_der(&pem.contents) else {
        return true;
    };
    let expires = certificate.validity().not_after.timestamp();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(StdDuration::ZERO)
        .as_secs() as i64;
    expires <= now.saturating_add(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pairs() {
        let directory = tempfile::tempdir().unwrap();
        let cert = directory.path().join(CERT_FILENAME);
        let key = directory.path().join(KEY_FILENAME);
        assert!(!validate_pair(&cert, &key));
        std::fs::write(&cert, b"cert").unwrap();
        std::fs::write(&key, b"key").unwrap();
        assert!(validate_pair(&cert, &key));
        let discovered = discover_certificates(None, None, Some(&cert), Some(&key)).unwrap();
        assert_eq!(discovered.cert, cert);
        assert!(!discovered.generated);
    }

    #[test]
    fn generates_and_reuses_a_self_signed_pair() {
        let directory = tempfile::tempdir().unwrap();
        let paths = generate_in(directory.path()).unwrap();
        assert!(paths.generated);
        assert!(validate_pair(&paths.cert, &paths.key));
        assert!(!expires_within(&paths.cert, 24 * 60 * 60));
        let cert = std::fs::read_to_string(&paths.cert).unwrap();
        assert!(cert.contains("BEGIN CERTIFICATE"));
        let key = std::fs::read_to_string(&paths.key).unwrap();
        assert!(key.contains("PRIVATE KEY"));
        let reused = generate_in(directory.path()).unwrap();
        assert_eq!(reused.cert, paths.cert);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&paths.key).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
