use anyhow::{Context, Result, ensure};
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_cert_signed_by_trust_anchor,
    },
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    server::ParsedCertificate,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_postgres_rustls::MakeRustlsConnect;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Disable,
    Allow,
    Prefer,
    Require,
    VerifyCa,
    #[default]
    VerifyFull,
}
impl Mode {
    pub const ALL: [Self; 6] = [
        Self::Disable,
        Self::Allow,
        Self::Prefer,
        Self::Require,
        Self::VerifyCa,
        Self::VerifyFull,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Allow => "allow",
            Self::Prefer => "prefer",
            Self::Require => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }
}
#[derive(Default)]
pub enum Identity {
    #[default]
    None,
    Pem {
        cert: PathBuf,
        key: PathBuf,
        password: Zeroizing<String>,
    },
    Pfx {
        file: PathBuf,
        password: Zeroizing<String>,
    },
}

fn certs(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let bytes = fs::read(path).context("Не удалось прочитать файл сертификатов")?;
    let certs = rustls_pemfile::certs(&mut &bytes[..]).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(!certs.is_empty(), "В файле нет сертификатов PEM");
    Ok(certs)
}
fn private_key(path: &Path, password: &str) -> Result<PrivateKeyDer<'static>> {
    use pkcs8::{
        EncryptedPrivateKeyInfoRef,
        der::{Decode, SecretDocument},
    };
    let bytes = Zeroizing::new(fs::read(path).context("Не удалось прочитать закрытый ключ")?);
    if bytes
        .windows(b"-----BEGIN ENCRYPTED PRIVATE KEY-----".len())
        .any(|s| s == b"-----BEGIN ENCRYPTED PRIVATE KEY-----")
    {
        let (_, doc) = SecretDocument::from_pem(std::str::from_utf8(&bytes)?)
            .context("Повреждён PEM закрытого ключа")?;
        let encrypted = EncryptedPrivateKeyInfoRef::from_der(doc.as_bytes())
            .context("Неверный формат PKCS#8")?;
        let key = encrypted.decrypt(password).map_err(|_| {
            anyhow::anyhow!("Проверьте пароль и формат зашифрованного ключа PKCS#8")
        })?;
        Ok(PrivatePkcs8KeyDer::from(key.as_bytes().to_vec()).into())
    } else {
        rustls_pemfile::private_key(&mut &bytes[..])?
            .context("Нужен ключ PEM (PKCS#8, RSA или EC). Для шифрования используйте PKCS#8.")
    }
}

impl Identity {
    fn load(&self) -> Result<Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>> {
        match self {
            Self::None => Ok(None),
            Self::Pem {
                cert,
                key,
                password,
            } => {
                ensure!(
                    !cert.as_os_str().is_empty() && !key.as_os_str().is_empty(),
                    "Укажите клиентский сертификат и закрытый ключ"
                );
                Ok(Some((
                    certs(cert).context("Клиентский сертификат")?,
                    private_key(key, password)?,
                )))
            }
            Self::Pfx { file, password } => {
                let bytes = Zeroizing::new(
                    fs::read(file).context("Не удалось прочитать контейнер PFX / P12")?,
                );
                let store = p12_keystore::KeyStore::from_pkcs12(
                    &bytes,
                    password,
                    p12_keystore::Pkcs12ImportPolicy::Strict,
                )
                .map_err(|_| {
                    anyhow::anyhow!("Невозможно открыть PKCS#12. Проверьте файл и пароль.")
                })?;
                let (_, chain) = store
                    .private_key_chain()
                    .context("В PKCS#12 нет сертификата с закрытым ключом")?;
                let certs = chain
                    .certs()
                    .iter()
                    .map(|cert| CertificateDer::from(cert.as_der().to_vec()))
                    .collect();
                let key = PrivatePkcs8KeyDer::from(chain.key().as_der().to_vec());
                Ok(Some((certs, key.into())))
            }
        }
    }
}

// PostgreSQL's verify-ca checks the certificate chain without matching the DNS name.
// Encryption-only modes still verify the handshake signature with the peer's public key.
#[derive(Debug)]
struct WithoutHostname {
    roots: Option<RootCertStore>,
    algorithms: WebPkiSupportedAlgorithms,
}
impl ServerCertVerifier for WithoutHostname {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(roots) = &self.roots {
            verify_server_cert_signed_by_trust_anchor(
                &ParsedCertificate::try_from(end)?,
                roots,
                chain,
                now,
                self.algorithms.all,
            )?;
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
fn roots(path: Option<&Path>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    if let Some(path) = path {
        for cert in certs(path).context("Корневой CA")? {
            roots.add(cert).context("Недопустимый CA")?
        }
    } else {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    }
    ensure!(
        !roots.is_empty(),
        "Не найдены доверенные сертификаты. Укажите файл CA."
    );
    Ok(roots)
}
pub(super) fn build(
    mode: Mode,
    ca: Option<&Path>,
    identity: Identity,
    sni: bool,
) -> Result<Option<MakeRustlsConnect>> {
    if mode == Mode::Disable {
        return Ok(None);
    }
    #[allow(
        deprecated,
        reason = "The Windows build uses ring without post-quantum key exchange"
    )]
    let provider = crypto::ring::default_provider();
    let builder = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?;
    let algorithms = builder.crypto_provider().signature_verification_algorithms;
    let builder = match mode {
        Mode::VerifyFull => builder.with_root_certificates(roots(ca)?),
        _ => {
            let roots = if mode == Mode::VerifyCa || ca.is_some() {
                Some(roots(ca)?)
            } else {
                None
            };
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(WithoutHostname { roots, algorithms }))
        }
    };
    let mut cfg = match identity.load()? {
        None => builder.with_no_client_auth(),
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .context("Клиентский сертификат и ключ несовместимы")?,
    };
    cfg.enable_sni = sni;
    Ok(Some(MakeRustlsConnect::new(cfg)))
}
