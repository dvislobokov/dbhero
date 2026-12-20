use crate::tls::{Verifier, certs, roots};
use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use rustls::{
    ClientConfig, crypto,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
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

fn private_key(path: &Path, password: &str) -> Result<PrivateKeyDer<'static>> {
    use pkcs8::{
        EncryptedPrivateKeyInfoRef,
        der::{Decode, SecretDocument},
    };
    let bytes = Zeroizing::new(fs::read(path).context(tr::read_key())?);
    if bytes
        .windows(b"-----BEGIN ENCRYPTED PRIVATE KEY-----".len())
        .any(|s| s == b"-----BEGIN ENCRYPTED PRIVATE KEY-----")
    {
        let (_, doc) =
            SecretDocument::from_pem(std::str::from_utf8(&bytes)?).context(tr::invalid_pem())?;
        let encrypted =
            EncryptedPrivateKeyInfoRef::from_der(doc.as_bytes()).context(tr::invalid_pkcs8())?;
        let key = encrypted
            .decrypt(password)
            .map_err(|_| anyhow::anyhow!(tr::check_pkcs8()))?;
        Ok(PrivatePkcs8KeyDer::from(key.as_bytes().to_vec()).into())
    } else {
        rustls_pemfile::private_key(&mut &bytes[..])?.context(tr::pem_required())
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
                    tr::provide_cert()
                );
                Ok(Some((
                    certs(cert).context(tr::client_certificate())?,
                    private_key(key, password)?,
                )))
            }
            Self::Pfx { file, password } => {
                let bytes = Zeroizing::new(fs::read(file).context(tr::read_pfx())?);
                let store = p12_keystore::KeyStore::from_pkcs12(
                    &bytes,
                    password,
                    p12_keystore::Pkcs12ImportPolicy::Strict,
                )
                .map_err(|_| anyhow::anyhow!(tr::open_pkcs12()))?;
                let (_, chain) = store.private_key_chain().context(tr::no_keypair())?;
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
                .with_custom_certificate_verifier(Arc::new(Verifier {
                    roots,
                    algorithms,
                    name: None,
                }))
        }
    };
    let mut cfg = match identity.load()? {
        None => builder.with_no_client_auth(),
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .context(tr::key_mismatch())?,
    };
    cfg.enable_sni = sni;
    Ok(Some(MakeRustlsConnect::new(cfg)))
}
