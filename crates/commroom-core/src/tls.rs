//! Trust settings: the built-in public roots plus an optional extra CA bundle (PEM) for a private
//! gateway CA. The extra CA only ADDS trust anchors: verification stays on, names are still checked.
use crate::error::{Error, Result};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use rustls::{ClientConfig, RootCertStore};
use std::{io::Read, path::Path, sync::Arc};

/// A CA bundle is a few KiB; anything bigger is not a certificate file.
const MAX_PEM: u64 = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsConfig {
    extra_ca: Vec<CertificateDer<'static>>,
}

impl TlsConfig {
    /// Parse a PEM bundle: at least one certificate, nothing else allowed to be broken.
    pub fn from_pem(pem: &[u8]) -> Result<Self> {
        let extra_ca = CertificateDer::pem_slice_iter(pem)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| Error::Tls("The file has a damaged certificate. It must be a PEM text file (-----BEGIN CERTIFICATE-----).".into()))?;
        if extra_ca.is_empty() {
            return Err(Error::Tls("The file contains no certificate. It must be a PEM text file (-----BEGIN CERTIFICATE-----).".into()));
        }
        let t = Self { extra_ca };
        t.roots()?; // every certificate must be usable as a trust anchor
        Ok(t)
    }

    /// Read and validate a PEM file. Messages never carry the path.
    pub fn from_pem_file(path: &Path) -> Result<Self> {
        let unreadable = || Error::Tls("The certificate file could not be read. Check the path and that you may open it.".into());
        let f = std::fs::File::open(path).map_err(|_| unreadable())?;
        if !f.metadata().map_err(|_| unreadable())?.is_file() {
            return Err(Error::Tls("The path is not a file.".into()));
        }
        let mut buf = Vec::new();
        f.take(MAX_PEM + 1).read_to_end(&mut buf).map_err(|_| unreadable())?;
        if buf.len() as u64 > MAX_PEM {
            return Err(Error::Tls("The file is too large to be a certificate bundle.".into()));
        }
        Self::from_pem(&buf)
    }

    pub fn has_extra_ca(&self) -> bool {
        !self.extra_ca.is_empty()
    }

    pub(crate) fn extra_ca(&self) -> &[CertificateDer<'static>] {
        &self.extra_ca
    }

    fn roots(&self) -> Result<RootCertStore> {
        let mut r = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        for c in &self.extra_ca {
            r.add(c.clone()).map_err(|_| Error::Tls("The file has a certificate this app cannot use.".into()))?;
        }
        Ok(r)
    }

    /// rustls client config for the WebSocket connector (same trust as the HTTP client).
    pub(crate) fn client_config(&self) -> Result<Arc<ClientConfig>> {
        #[allow(deprecated)] // only the pre-quantum ring provider is built here; same suites reqwest uses
        let provider = rustls::crypto::ring::default_provider();
        let cfg = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Tls("TLS setup failed.".into()))?
            .with_root_certificates(self.roots()?)
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    }
}
