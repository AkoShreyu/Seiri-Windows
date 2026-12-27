//! Persistent 10-year ECDSA P-256 HTTPS certificate store & SPKI SHA-256 pinning.
//!
//! Mirrors Legacy `CertStore.cs`:
//! - Reloading keeps the SPKI pin identical across restarts.
//! - On Windows, private key bytes are protected with current-user DPAPI (`cert.key.dpapi`).
//! - On non-Windows platforms, private key bytes are written to `cert.key.pkcs8` (0600 on Unix).
//! - Corrupt or mismatched files refuse to overwrite or mint a new key ("existing certificate files were kept").
//! - Certificates expiring within 30 days are renewed in-place using the same ECDSA keypair.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ::time::{Duration, OffsetDateTime};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use x509_parser::certificate::X509Certificate;
use x509_parser::prelude::FromDer;

use crate::error::BridgeError;

const RENEWAL_MARGIN_DAYS: i64 = 30;
const CERT_VALIDITY_DAYS: i64 = 3652; // ~10 years

#[derive(Clone)]
pub struct CertStore {
    cert_path: PathBuf,
    key_path: PathBuf,
    cert_der: Vec<u8>,
    pkcs8_der: Vec<u8>,
    spki_sha256: [u8; 32],
    spki_sha256_hex: String,
    spki_fingerprint_short: String,
}

impl std::fmt::Debug for CertStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertStore")
            .field("cert_path", &self.cert_path)
            .field("spki_fingerprint_short", &self.spki_fingerprint_short)
            .finish_non_exhaustive()
    }
}

impl CertStore {
    /// Load existing certificate/key pair from `bridge_dir`, or generate a new 10-year ECDSA P-256 certificate.
    pub fn load_or_create(bridge_dir: &Path) -> Result<Self, BridgeError> {
        fs::create_dir_all(bridge_dir)?;
        let cert_path = bridge_dir.join("cert.der");
        let key_path = key_file_path(bridge_dir);

        if !cert_path.exists() {
            if key_path.exists() {
                return Err(BridgeError::Cert(format!(
                    "Bridge certificate '{}' is missing while '{}' still exists. The existing certificate files were kept. Paired phones were not re-paired.",
                    cert_path.display(),
                    key_path.display()
                )));
            }
            return Self::create_new(cert_path, key_path);
        }

        if !key_path.exists() {
            return Err(BridgeError::Cert(format!(
                "Bridge certificate '{}' exists but the key file '{}' is missing. The existing certificate files were kept. Paired phones were not re-paired.",
                cert_path.display(),
                key_path.display()
            )));
        }

        let mut cert_der = fs::read(&cert_path).map_err(|e| {
            BridgeError::Cert(format!(
                "Failed to read '{}'. The existing certificate files were kept: {e}",
                cert_path.display()
            ))
        })?;
        let protected = fs::read(&key_path).map_err(|e| {
            BridgeError::Cert(format!(
                "Failed to read '{}'. The existing certificate files were kept: {e}",
                key_path.display()
            ))
        })?;
        let pkcs8_der = unprotect_key(&protected).map_err(|e| {
            BridgeError::Cert(format!(
                "Bridge key '{}' could not be unprotected. The existing certificate files were kept: {e}",
                key_path.display()
            ))
        })?;

        let (parsed_spki, not_after) = parse_cert_spki_and_expiry(&cert_der).map_err(|e| {
            BridgeError::Cert(format!(
                "Bridge certificate '{}' could not be parsed. The existing certificate files were kept: {e}",
                cert_path.display()
            ))
        })?;

        let key_pair = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(pkcs8_der.clone()),
            &PKCS_ECDSA_P256_SHA256,
        )
        .map_err(|e| {
            BridgeError::Cert(format!(
                "Bridge key '{}' is invalid. The existing certificate files were kept: {e}",
                key_path.display()
            ))
        })?;

        let key_spki = Sha256::digest(key_pair.public_key_der());
        if key_spki.as_slice() != parsed_spki.as_slice() {
            return Err(BridgeError::Cert(
                "Bridge key does not match the certificate public key. The existing certificate files were kept.".to_string(),
            ));
        }

        let renew_threshold = OffsetDateTime::now_utc() + Duration::days(RENEWAL_MARGIN_DAYS);
        if not_after <= renew_threshold {
            cert_der = generate_self_signed_der(&key_pair, CERT_VALIDITY_DAYS)?;
            let new_spki = parse_cert_spki_and_expiry(&cert_der)?.0;
            if new_spki != parsed_spki {
                return Err(BridgeError::Cert(
                    "Renewed certificate key does not match existing key. The existing certificate files were kept.".to_string(),
                ));
            }
            atomic_write(&cert_path, &cert_der)?;
            tracing::info!(spki = %hex::encode(&parsed_spki[..4]), "renewed bridge certificate with same ECDSA key");
        }

        Ok(Self::from_parts(
            cert_path,
            key_path,
            cert_der,
            pkcs8_der,
            parsed_spki,
        ))
    }

    /// Re-sign the existing keypair with a custom validity window (primarily for certificate renewal tests).
    pub fn resign_with_validity_days(&self, validity_days: i64) -> Result<(), BridgeError> {
        let key_pair = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(self.pkcs8_der.clone()),
            &PKCS_ECDSA_P256_SHA256,
        )
        .map_err(|e| BridgeError::Cert(format!("invalid ECDSA key: {e}")))?;
        let cert_der = generate_self_signed_der(&key_pair, validity_days)?;
        atomic_write(&self.cert_path, &cert_der)
    }

    fn create_new(cert_path: PathBuf, key_path: PathBuf) -> Result<Self, BridgeError> {
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| BridgeError::Cert(format!("ECDSA keygen failed: {e}")))?;
        let cert_der = generate_self_signed_der(&key_pair, CERT_VALIDITY_DAYS)?;
        let pkcs8_der = key_pair.serialize_der();
        let spki_sha256: [u8; 32] = Sha256::digest(key_pair.public_key_der()).into();

        let protected = protect_key(&pkcs8_der)?;
        atomic_write(&cert_path, &cert_der)?;
        atomic_write_restricted(&key_path, &protected)?;

        let store = Self::from_parts(cert_path, key_path, cert_der, pkcs8_der, spki_sha256);
        tracing::info!(spki = %store.spki_fingerprint_short, "generated new ECDSA P-256 bridge certificate");
        Ok(store)
    }

    fn from_parts(
        cert_path: PathBuf,
        key_path: PathBuf,
        cert_der: Vec<u8>,
        pkcs8_der: Vec<u8>,
        spki_sha256: [u8; 32],
    ) -> Self {
        let spki_sha256_hex = hex::encode(spki_sha256);
        let spki_fingerprint_short = spki_sha256_hex[..8].to_string();
        Self {
            cert_path,
            key_path,
            cert_der,
            pkcs8_der,
            spki_sha256,
            spki_sha256_hex,
            spki_fingerprint_short,
        }
    }

    #[must_use]
    pub fn cert_path(&self) -> &Path {
        &self.cert_path
    }

    #[must_use]
    pub fn key_path(&self) -> &Path {
        &self.key_path
    }

    #[must_use]
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    #[must_use]
    pub fn spki_sha256(&self) -> &[u8; 32] {
        &self.spki_sha256
    }

    #[must_use]
    pub fn spki_sha256_hex(&self) -> &str {
        &self.spki_sha256_hex
    }

    #[must_use]
    pub fn spki_fingerprint_short(&self) -> &str {
        &self.spki_fingerprint_short
    }

    /// Build a `rustls::ServerConfig` presenting this certificate.
    pub fn rustls_server_config(&self) -> Result<Arc<ServerConfig>, BridgeError> {
        let certs = vec![CertificateDer::from(self.cert_der.clone())];
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.pkcs8_der.clone()));
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| BridgeError::Tls(format!("TLS protocol init: {e}")))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| BridgeError::Tls(format!("TLS server cert config: {e}")))?;
        Ok(Arc::new(cfg))
    }
}

fn key_file_path(bridge_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        bridge_dir.join("cert.key.dpapi")
    }
    #[cfg(not(windows))]
    {
        bridge_dir.join("cert.key.pkcs8")
    }
}

fn generate_self_signed_der(
    key_pair: &KeyPair,
    validity_days: i64,
) -> Result<Vec<u8>, BridgeError> {
    let now = OffsetDateTime::now_utc();
    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| BridgeError::Cert(format!("cert params: {e}")))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Seiri Bridge");
    params.distinguished_name = dn;
    params.not_before = now - Duration::minutes(5);
    params.not_after = now + Duration::days(validity_days);
    params.is_ca = IsCa::ExplicitNoCa;
    // BasicConstraints CA=false, KeyUsage, EKU ServerAuth
    let _ = BasicConstraints::Unconstrained;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params
        .self_signed(key_pair)
        .map_err(|e| BridgeError::Cert(format!("self-signed cert generation: {e}")))?;
    Ok(cert.der().to_vec())
}

fn parse_cert_spki_and_expiry(cert_der: &[u8]) -> Result<([u8; 32], OffsetDateTime), BridgeError> {
    let (_, cert) = X509Certificate::from_der(cert_der)
        .map_err(|e| BridgeError::Cert(format!("X.509 parse failed: {e}")))?;
    let spki_hash: [u8; 32] = Sha256::digest(cert.public_key().raw).into();
    let not_after_ts = cert.validity().not_after.timestamp();
    let not_after = OffsetDateTime::from_unix_timestamp(not_after_ts)
        .map_err(|e| BridgeError::Cert(format!("invalid cert not_after: {e}")))?;
    Ok((spki_hash, not_after))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), BridgeError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn atomic_write_restricted(path: &Path, bytes: &[u8]) -> Result<(), BridgeError> {
    atomic_write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(windows)]
fn protect_key(plain: &[u8]) -> Result<Vec<u8>, BridgeError> {
    win_dpapi::protect(plain)
}

#[cfg(windows)]
fn unprotect_key(blob: &[u8]) -> Result<Vec<u8>, BridgeError> {
    win_dpapi::unprotect(blob)
}

#[cfg(not(windows))]
fn protect_key(plain: &[u8]) -> Result<Vec<u8>, BridgeError> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn unprotect_key(blob: &[u8]) -> Result<Vec<u8>, BridgeError> {
    Ok(blob.to_vec())
}

#[cfg(windows)]
mod win_dpapi {
    #![expect(
        unsafe_code,
        reason = "Windows DPAPI CryptProtectData / CryptUnprotectData has no safe wrapper"
    )]

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    use crate::error::BridgeError;

    pub(super) fn protect(plain: &[u8]) -> Result<Vec<u8>, BridgeError> {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(plain.len())
                .map_err(|_| BridgeError::Cert("key too large".into()))?,
            pbData: plain.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // SAFETY: in_blob points to `plain` for the duration of the synchronous call; out_blob receives a LocalAlloc buffer freed below.
        unsafe {
            CryptProtectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
        .map_err(|e| BridgeError::Cert(format!("DPAPI CryptProtectData failed: {e}")))?;

        // SAFETY: out_blob.pbData is valid for out_blob.cbData bytes allocated by LocalAlloc.
        let result = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let vec = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
            vec
        };
        Ok(result)
    }

    pub(super) fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, BridgeError> {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(cipher.len())
                .map_err(|_| BridgeError::Cert("key blob too large".into()))?,
            pbData: cipher.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // SAFETY: in_blob points to `cipher` for the duration of the synchronous call; out_blob is freed below.
        unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
        .map_err(|e| BridgeError::Cert(format!("DPAPI CryptUnprotectData failed: {e}")))?;

        // SAFETY: out_blob.pbData is valid for out_blob.cbData bytes allocated by LocalAlloc.
        let result = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let vec = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
            vec
        };
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-cert-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cert_store_generates_ecdsa_p256_and_reloads_same_spki() {
        let dir = temp_dir("reload");
        let hex1 = {
            let store1 = CertStore::load_or_create(&dir).unwrap();
            assert!(store1.cert_path().is_file());
            assert!(store1.key_path().is_file());
            assert_eq!(store1.spki_sha256().len(), 32);
            assert_eq!(store1.spki_fingerprint_short().len(), 8);
            assert!(store1.rustls_server_config().is_ok());
            store1.spki_sha256_hex().to_string()
        };

        let store2 = CertStore::load_or_create(&dir).unwrap();
        assert_eq!(hex1, store2.spki_sha256_hex());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cert_store_load_failure_keeps_files_and_refuses_new_key() {
        let dir = temp_dir("corrupt");
        let created = CertStore::load_or_create(&dir).unwrap();
        let key_bytes = fs::read(created.key_path()).unwrap();
        let cert_path = created.cert_path().to_path_buf();
        let key_path = created.key_path().to_path_buf();

        let garbage = vec![1u8, 2, 3, 4, 5];
        fs::write(&cert_path, &garbage).unwrap();

        let err = CertStore::load_or_create(&dir).unwrap_err();
        assert!(err.to_string().contains("were kept"), "{err}");
        assert_eq!(fs::read(&cert_path).unwrap(), garbage);
        assert_eq!(fs::read(&key_path).unwrap(), key_bytes);

        fs::remove_file(&key_path).unwrap();
        let err2 = CertStore::load_or_create(&dir).unwrap_err();
        assert!(err2.to_string().contains("were kept"), "{err2}");
        assert_eq!(fs::read(&cert_path).unwrap(), garbage);
        assert!(!key_path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cert_store_missing_cert_with_existing_key_refuses_new_key() {
        let dir = temp_dir("missing-cert");
        let created = CertStore::load_or_create(&dir).unwrap();
        let key_bytes = fs::read(created.key_path()).unwrap();
        let cert_path = created.cert_path().to_path_buf();
        let key_path = created.key_path().to_path_buf();

        fs::remove_file(&cert_path).unwrap();
        let err = CertStore::load_or_create(&dir).unwrap_err();
        assert!(err.to_string().contains("were kept"), "{err}");
        assert!(!cert_path.exists());
        assert_eq!(fs::read(&key_path).unwrap(), key_bytes);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cert_store_renews_expiring_certificate_with_same_key() {
        let dir = temp_dir("renew");
        let created = CertStore::load_or_create(&dir).unwrap();
        let hex = created.spki_sha256_hex().to_string();
        let key_bytes = fs::read(created.key_path()).unwrap();
        created.resign_with_validity_days(1).unwrap();

        let renewed = CertStore::load_or_create(&dir).unwrap();
        assert_eq!(hex, renewed.spki_sha256_hex());
        let (_, not_after) = parse_cert_spki_and_expiry(renewed.cert_der()).unwrap();
        assert!(not_after > OffsetDateTime::now_utc() + Duration::days(365 * 5));
        assert_eq!(fs::read(renewed.key_path()).unwrap(), key_bytes);
        let _ = fs::remove_dir_all(dir);
    }
}
