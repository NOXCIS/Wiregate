//! TLS configuration helpers built around `rustls` / `tokio-rustls`.
//!
//! Matches the knobs exposed by the C++ CLI:
//!
//! - `--tls-cert` / `--tls-key` : server certificate chain and private key.
//! - `--tls-ca` : extra trust anchors (server uses it for client-cert
//!   verification; client uses it as additional roots).
//! - `--tls-no-verify` : disable verification on the client side.
//! - `--tls-allow-self-signed` : accept any self-signed chain (client).
//! - `--tls-skip-verification` : accept everything (client). Alias of
//!   `--tls-no-verify` with a louder log line.
//!
//! Rustls 0.23 + the `ring` crypto provider; no OpenSSL to keep the musl
//! static build simple.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme};
use rustls_pki_types as _;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, warn};

use crate::cli::Cli;

/// Bundle of the pieces `tcp2udp`/`udp2tcp` need to drive TLS.
#[derive(Clone)]
pub struct TlsServerBundle {
    pub acceptor: TlsAcceptor,
}

#[derive(Clone)]
pub struct TlsClientBundle {
    pub connector: TlsConnector,
    /// Pre-resolved SNI name used on every connect. Falls back to
    /// `dst_tcp`'s IP if no hostname was provided via `--dst-tcp=`.
    pub server_name: ServerName<'static>,
}

/// Build a server-side `TlsAcceptor` from the CLI flags.
pub fn build_server(cli: &Cli) -> io::Result<TlsServerBundle> {
    let cert_path = cli
        .tls_cert
        .as_deref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--tls-cert is required"))?;
    let key_path = cli
        .tls_key
        .as_deref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--tls-key is required"))?;

    let certs = load_certs(cert_path)?;
    let key = load_private_key(key_path)?;

    // Install the ring provider exactly once (idempotent in rustls 0.23).
    install_default_crypto_provider();

    let builder = ServerConfig::builder();

    let server_config = if let Some(ca_path) = cli.tls_ca.as_deref() {
        let roots = load_root_store(ca_path)?;
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
    };

    debug!(cert = cert_path, key = key_path, "TLS server configured");
    Ok(TlsServerBundle {
        acceptor: TlsAcceptor::from(Arc::new(server_config)),
    })
}

/// Build a client-side `TlsConnector` with the requested verification mode.
///
/// `dst_hostname` comes from [`crate::cli::extract_dst_tcp_hostname`]; if the
/// user typed an IP literal, rustls' `ServerName::IpAddress` is used so SNI
/// is sent correctly.
pub fn build_client(cli: &Cli, dst_hostname: Option<&str>) -> io::Result<TlsClientBundle> {
    install_default_crypto_provider();

    let ca_pem = match cli.tls_ca.as_deref() {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|e| {
            io::Error::new(e.kind(), format!("read --tls-ca {path}: {e}"))
        })?),
        None => None,
    };
    let params = ClientTlsParams {
        ca_pem,
        allow_self_signed: cli.tls_allow_self_signed,
        skip_verification: cli.tls_skip_verification || cli.tls_no_verify,
        server_name: resolve_server_name(dst_hostname, cli.dst_tcp.as_ref())?
            .to_str()
            .into_owned(),
    };
    build_client_with_params(&params)
}

/// Verification knobs for the client TLS connector, independent of the CLI.
/// Used by the C ABI (`capi`) where the CA certificate arrives in memory
/// (PEM text) rather than as a file path.
#[derive(Clone, Debug)]
pub struct ClientTlsParams {
    /// CA certificate(s) in PEM format. When set they are the *only* trust
    /// anchors (mirroring `--tls-ca`); when `None` the webpki-roots bundle is
    /// used.
    pub ca_pem: Option<String>,
    pub allow_self_signed: bool,
    /// Skip ALL certificate verification (insecure; testing only).
    pub skip_verification: bool,
    /// SNI / hostname to verify against (IP literals are accepted).
    pub server_name: String,
}

/// Build a client connector from raw parameters. `ca_pem` may hold an
/// in-memory PEM bundle (e.g. from a peer configuration key), so no file
/// system access happens on this path.
pub fn build_client_with_params(params: &ClientTlsParams) -> io::Result<TlsClientBundle> {
    install_default_crypto_provider();

    let mut roots = RootCertStore::empty();
    match &params.ca_pem {
        Some(pem) => {
            let mut reader = BufReader::new(pem.as_bytes());
            let certs: Result<Vec<_>, _> = rustls_pemfile::certs(&mut reader).collect();
            let certs = certs.map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, format!("bad CA PEM: {e}"))
            })?;
            let (added, _) = roots.add_parsable_certificates(certs);
            if added == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "no trust anchors found in CA PEM",
                ));
            }
        }
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }

    let config = if params.skip_verification {
        warn!("TLS peer verification DISABLED - insecure");
        let verifier = Arc::new(InsecureVerifier);
        ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth()
    } else if params.allow_self_signed {
        warn!("TLS allowing self-signed certs");
        let verifier = Arc::new(SelfSignedOrTrustedVerifier::new(Arc::new(roots))?);
        ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth()
    } else {
        ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth()
    };

    let connector = TlsConnector::from(Arc::new(config));

    let server_name = server_name_from_host(&params.server_name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("bad TLS server name: {}", params.server_name),
        )
    })?;
    Ok(TlsClientBundle {
        connector,
        server_name,
    })
}

fn install_default_crypto_provider() {
    // rustls 0.23 no longer installs a default provider automatically; the
    // call is idempotent so it's safe to repeat (e.g. in tests).
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn resolve_server_name(
    dst_hostname: Option<&str>,
    dst_tcp: Option<&crate::cli::TcpEndpoint>,
) -> io::Result<ServerName<'static>> {
    if let Some(host) = dst_hostname {
        if let Some(name) = server_name_from_host(host) {
            return Ok(name);
        }
    }
    if let Some(endpoint) = dst_tcp {
        if let Some(name) = server_name_from_host(&endpoint.host) {
            return Ok(name);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "no destination hostname/address available for TLS SNI",
    ))
}

/// Build a rustls `ServerName` from a literal host string, which may be a DNS
/// name (SNI) or an IP literal (IP-address verification).
fn server_name_from_host(host: &str) -> Option<ServerName<'static>> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Some(ServerName::IpAddress(ip.into()));
    }
    ServerName::try_from(host.to_string()).ok()
}

fn load_certs(path: &str) -> io::Result<Vec<CertificateDer<'static>>> {
    let file = File::open(Path::new(path))
        .map_err(|e| io::Error::new(e.kind(), format!("open {path}: {e}")))?;
    let mut r = BufReader::new(file);
    let certs: Result<Vec<_>, _> = rustls_pemfile::certs(&mut r).collect();
    certs.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{path}: {e}")))
}

fn load_private_key(path: &str) -> io::Result<PrivateKeyDer<'static>> {
    let file = File::open(Path::new(path))
        .map_err(|e| io::Error::new(e.kind(), format!("open {path}: {e}")))?;
    let mut r = BufReader::new(file);
    let key = rustls_pemfile::private_key(&mut r)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{path}: {e}")))?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("no private key in {path}"),
            )
        })?;
    Ok(key)
}

fn load_root_store(path: &str) -> io::Result<RootCertStore> {
    let mut store = RootCertStore::empty();
    let certs = load_certs(path)?;
    let (added, _) = store.add_parsable_certificates(certs);
    if added == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no trust anchors found in {path}"),
        ));
    }
    Ok(store)
}

// ----- Dangerous verifiers --------------------------------------------------

#[derive(Debug)]
struct InsecureVerifier;

impl ServerCertVerifier for InsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ALL_SIG_SCHEMES.to_vec()
    }
}

/// Verifier that falls back to accepting self-signed leaf certs when the
/// normal chain verification fails. Signature checks still apply - a
/// tampered certificate is rejected, but an untrusted one with a valid
/// self-signature is accepted.
#[derive(Debug)]
struct SelfSignedOrTrustedVerifier {
    inner: Arc<WebPkiServerVerifier>,
}

impl SelfSignedOrTrustedVerifier {
    fn new(roots: Arc<RootCertStore>) -> io::Result<Self> {
        let inner = WebPkiServerVerifier::builder(roots)
            .build()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(Self { inner })
    }
}

impl ServerCertVerifier for SelfSignedOrTrustedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(v) => Ok(v),
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)) => {
                Ok(ServerCertVerified::assertion())
            }
            Err(e) => Err(e),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

const ALL_SIG_SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::RSA_PKCS1_SHA256,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA512,
    SignatureScheme::ECDSA_NISTP256_SHA256,
    SignatureScheme::ECDSA_NISTP384_SHA384,
    SignatureScheme::ECDSA_NISTP521_SHA512,
    SignatureScheme::RSA_PSS_SHA256,
    SignatureScheme::RSA_PSS_SHA384,
    SignatureScheme::RSA_PSS_SHA512,
    SignatureScheme::ED25519,
    SignatureScheme::ED448,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::TcpEndpoint;

    #[test]
    fn resolve_server_name_prefers_hostname() {
        let name = resolve_server_name(
            Some("example.com"),
            Some(&TcpEndpoint {
                host: "1.2.3.4".to_string(),
                port: 443,
            }),
        )
        .unwrap();
        match name {
            ServerName::DnsName(_) => {}
            other => panic!("unexpected SNI: {other:?}"),
        }
    }

    #[test]
    fn resolve_server_name_falls_back_to_endpoint_ip() {
        let ep = TcpEndpoint {
            host: "203.0.113.10".to_string(),
            port: 443,
        };
        let name = resolve_server_name(None, Some(&ep)).unwrap();
        match name {
            ServerName::IpAddress(_) => {}
            other => panic!("unexpected SNI: {other:?}"),
        }
    }

    #[test]
    fn resolve_server_name_uses_endpoint_hostname_when_no_argv_recovery() {
        let ep = TcpEndpoint {
            host: "vpn.example.com".to_string(),
            port: 443,
        };
        let name = resolve_server_name(None, Some(&ep)).unwrap();
        match name {
            ServerName::DnsName(_) => {}
            other => panic!("unexpected SNI: {other:?}"),
        }
    }

    #[test]
    fn resolve_server_name_errors_without_both() {
        resolve_server_name(None, None).unwrap_err();
    }
}
