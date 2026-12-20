//! Shared certificate checks for PostgreSQL and network drivers. The CQL
//! transport connects to the resolved IP. Check the original profile name.
use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_cert_signed_by_trust_anchor,
    },
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::ParsedCertificate,
};
use std::{fs, path::Path, sync::Arc};

#[allow(
    deprecated,
    reason = "Use the same crypto provider as the MySQL and PostgreSQL drivers"
)]
pub fn init() {
    // The dependency graph enables two rustls providers. Make the selection
    // explicit before a driver calls ClientConfig::builder().
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = crypto::ring::default_provider().install_default();
    });
}

pub(super) fn certs(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let bytes = fs::read(path).context(tr::read_cert())?;
    let certs = rustls_pemfile::certs(&mut &bytes[..]).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(!certs.is_empty(), tr::no_pem());
    Ok(certs)
}

// PostgreSQL's verify-ca checks the certificate chain without matching the DNS name.
// Encryption-only modes still verify the handshake signature with the peer's public key.
#[derive(Debug)]
pub(super) struct Verifier {
    pub name: Option<ServerName<'static>>,
    pub roots: Option<RootCertStore>,
    pub algorithms: WebPkiSupportedAlgorithms,
}
impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(roots) = &self.roots {
            let cert = ParsedCertificate::try_from(end)?;
            verify_server_cert_signed_by_trust_anchor(
                &cert,
                roots,
                chain,
                now,
                self.algorithms.all,
            )?;
            if let Some(name) = &self.name {
                rustls::client::verify_server_name(&cert, name)?;
            }
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
pub(super) fn roots(path: Option<&Path>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    if let Some(path) = path {
        for cert in certs(path).context(tr::root_ca())? {
            roots.add(cert).context(tr::invalid_ca())?
        }
    } else {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    }
    ensure!(!roots.is_empty(), tr::no_trust());
    Ok(roots)
}

#[cfg_attr(not(feature = "cassandra"), allow(dead_code))]
pub(super) fn for_endpoint(o: &super::server::Options) -> Result<Option<Arc<ClientConfig>>> {
    use super::server::Tls;
    if o.tls == Tls::Disable {
        return Ok(None);
    }
    init();
    let provider = crypto::CryptoProvider::get_default().context(tr::no_trust())?;
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let algorithms = builder.crypto_provider().signature_verification_algorithms;
    let (name, roots) = match o.tls {
        Tls::VerifyFull => (
            Some(ServerName::try_from(o.host.clone())?),
            Some(roots(o.ca.as_deref())?),
        ),
        Tls::Require => (None, None),
        Tls::Disable => unreachable!(),
    };
    let config = builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Verifier {
            name,
            roots,
            algorithms,
        }))
        .with_no_client_auth();
    Ok(Some(Arc::new(config)))
}
