//! A NAS can move between LAN and tunnel addresses. Its authenticated leaf
//! certificate, not the externally assigned DNS name, identifies the server.
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, Error, SignatureScheme,
};
use std::sync::Arc;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct NasEndpoint {
    pub origin: String,
    pub cert: Vec<u8>,
}

#[derive(Debug)]
struct BoundServer {
    leaf: CertificateDer<'static>,
    verifier: Arc<WebPkiServerVerifier>,
}
impl ServerCertVerifier for BoundServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if end_entity.as_ref() != self.leaf.as_ref() {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        // The NAS always issues the internal identity for localhost. Verify
        // validity, usage and signatures with webpki and the sole pinned root.
        self.verifier.verify_server_cert(
            end_entity,
            intermediates,
            &ServerName::try_from("localhost").unwrap(),
            ocsp,
            now,
        )
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verifier.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verifier.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}
impl NasEndpoint {
    pub fn tls_config(&self) -> Result<rustls::ClientConfig, String> {
        super::ensure_ring_crypto_provider();
        let leaf = CertificateDer::from(self.cert.clone());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(leaf.clone()).map_err(|e| e.to_string())?;
        let verifier = WebPkiServerVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(BoundServer { leaf, verifier }))
            .with_no_client_auth())
    }
}

#[cfg(feature = "nas-profile")]
fn path() -> Result<std::path::PathBuf, String> {
    let root = crate::product_storage::user_root_override()
        .or_else(|| dirs::config_dir().map(|p| p.join(crate::product_identity::data_namespace())))
        .ok_or("Missing profile directory")?;
    Ok(root.join("data/nas-endpoint.json"))
}
#[cfg(feature = "nas-profile")]
fn profile() -> &'static std::sync::RwLock<Result<Option<NasEndpoint>, String>> {
    static PROFILE: std::sync::OnceLock<std::sync::RwLock<Result<Option<NasEndpoint>, String>>> =
        std::sync::OnceLock::new();
    PROFILE.get_or_init(|| {
        std::sync::RwLock::new((|| match std::fs::read(path()?) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        })())
    })
}

pub fn nas_endpoint() -> Option<NasEndpoint> {
    #[cfg(feature = "nas-profile")]
    if option_env!("JBOTS_SERVICES") == Some("1") {
        return profile().read().ok()?.as_ref().ok()?.clone();
    }
    None
}

/// The password is never persisted. Refuse replacing an unreadable profile.
#[cfg(feature = "nas-profile")]
pub fn bind_nas(endpoint: NasEndpoint) -> Result<(), String> {
    use std::io::Write;
    if option_env!("JBOTS_SERVICES") != Some("1") {
        return Err("Unsupported product".into());
    }
    endpoint.tls_config()?;
    let mut slot = profile().write().map_err(|_| "Profile busy")?;
    let current = slot.as_mut().map_err(|e| e.clone())?;
    if current.as_ref() == Some(&endpoint) {
        return Ok(());
    }
    let file = path()?;
    let dir = file.parent().ok_or("Missing directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(&serde_json::to_vec(&endpoint).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    tmp.persist(file).map_err(|e| e.to_string())?;
    *current = Some(endpoint);
    Ok(())
}
