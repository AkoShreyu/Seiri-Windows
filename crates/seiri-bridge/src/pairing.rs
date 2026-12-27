//! 120-second CSPRNG 6-digit pairing window, HMAC-SHA256 MITM-proof verification,
//! `seiribridge://pair?...` URI builder, and QR RGBA rasterizer.

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, KeyInit, Mac};
use qrcode::{Color as QrColor, EcLevel, QrCode};
use rand::Rng as _;
use sha2::Sha256;
use time::{Duration, OffsetDateTime};

use crate::cert::CertStore;
use crate::error::BridgeError;
use crate::models::{BridgeProtocolRangeDto, DeviceRecord, PairRequestDto, PairResponseDto};
use crate::store::JobStore;

const WINDOW_SECONDS: i64 = 120;
const MAX_WRONG_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingWindowInfo {
    pub code: String,
    pub expires_at_utc: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOutcome {
    pub succeeded: bool,
    pub http_status: u16,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub response: Option<PairResponseDto>,
    pub device: Option<DeviceRecord>,
}

struct ActiveWindow {
    code: String,
    expires_at_utc: OffsetDateTime,
    wrong_attempts: u32,
}

#[derive(Clone)]
pub struct PairingService {
    cert: Arc<CertStore>,
    store: Arc<JobStore>,
    state: Arc<Mutex<Option<ActiveWindow>>>,
    allow_backup_default: Arc<Mutex<bool>>,
}

impl PairingService {
    #[must_use]
    pub fn new(cert: Arc<CertStore>, store: Arc<JobStore>, allow_backup_default: bool) -> Self {
        Self {
            cert,
            store,
            state: Arc::new(Mutex::new(None)),
            allow_backup_default: Arc::new(Mutex::new(allow_backup_default)),
        }
    }

    pub fn set_allow_backup_default(&self, allow: bool) {
        if let Ok(mut g) = self.allow_backup_default.lock() {
            *g = allow;
        }
    }

    #[must_use]
    pub fn is_pairing_open(&self) -> bool {
        self.current_window().is_some()
    }

    #[must_use]
    pub fn remaining_seconds(&self) -> Option<(String, i64)> {
        let win = self.current_window()?;
        let rem = (win.expires_at_utc - OffsetDateTime::now_utc())
            .whole_seconds()
            .max(0);
        Some((win.code, rem))
    }

    #[must_use]
    pub fn current_window(&self) -> Option<PairingWindowInfo> {
        let mut guard = self.state.lock().ok()?;
        let active = guard.as_ref()?;
        if OffsetDateTime::now_utc() >= active.expires_at_utc {
            *guard = None;
            return None;
        }
        Some(PairingWindowInfo {
            code: active.code.clone(),
            expires_at_utc: active.expires_at_utc,
        })
    }

    pub fn start_pairing_window(&self) -> PairingWindowInfo {
        let num: u32 = rand::rng().random_range(0..1_000_000);
        let code = format!("{num:06}");
        let expires = OffsetDateTime::now_utc() + Duration::seconds(WINDOW_SECONDS);
        if let Ok(mut guard) = self.state.lock() {
            *guard = Some(ActiveWindow {
                code: code.clone(),
                expires_at_utc: expires,
                wrong_attempts: 0,
            });
        }
        tracing::info!("bridge pairing window opened for {WINDOW_SECONDS}s");
        PairingWindowInfo {
            code,
            expires_at_utc: expires,
        }
    }

    pub fn close_pairing_window(&self) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = None;
        }
    }

    pub fn verify_and_pair(
        &self,
        request: &PairRequestDto,
        remote_ip: Option<&str>,
        bridge_id: &str,
        bridge_name: &str,
    ) -> Result<PairingOutcome, BridgeError> {
        if request.device_name.trim().is_empty()
            || request.client_nonce.trim().is_empty()
            || request.proof.trim().is_empty()
        {
            return Ok(PairingOutcome {
                succeeded: false,
                http_status: 400,
                error_code: Some("pairing_failed".to_string()),
                error_message: Some("Device name, nonce, and proof are required.".to_string()),
                response: None,
                device: None,
            });
        }

        let Ok(nonce_bytes) = BASE64.decode(request.client_nonce.trim()) else {
            return Ok(PairingOutcome {
                succeeded: false,
                http_status: 400,
                error_code: Some("pairing_failed".to_string()),
                error_message: Some("Malformed base64 nonce or proof.".to_string()),
                response: None,
                device: None,
            });
        };
        let Ok(proof_bytes) = BASE64.decode(request.proof.trim()) else {
            return Ok(PairingOutcome {
                succeeded: false,
                http_status: 400,
                error_code: Some("pairing_failed".to_string()),
                error_message: Some("Malformed base64 nonce or proof.".to_string()),
                response: None,
                device: None,
            });
        };
        if nonce_bytes.len() < 8 || proof_bytes.len() != 32 {
            return Ok(PairingOutcome {
                succeeded: false,
                http_status: 400,
                error_code: Some("pairing_failed".to_string()),
                error_message: Some("Invalid nonce or proof length.".to_string()),
                response: None,
                device: None,
            });
        }

        let matched_code = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BridgeError::Other("pairing mutex poisoned".to_string()))?;
            let now = OffsetDateTime::now_utc();
            let Some(active) = guard.as_mut() else {
                return Ok(closed_outcome());
            };
            if now >= active.expires_at_utc {
                *guard = None;
                return Ok(closed_outcome());
            }

            let expected =
                compute_proof(&active.code, "cli", &nonce_bytes, self.cert.spki_sha256());
            if !ct_eq(&proof_bytes, &expected) {
                active.wrong_attempts += 1;
                if active.wrong_attempts >= MAX_WRONG_ATTEMPTS {
                    *guard = None;
                    tracing::warn!("bridge pairing window closed after 3 failed attempts");
                }
                return Ok(PairingOutcome {
                    succeeded: false,
                    http_status: 403,
                    error_code: Some("pairing_failed".to_string()),
                    error_message: Some("Invalid pairing code.".to_string()),
                    response: None,
                    device: None,
                });
            }

            let code = active.code.clone();
            *guard = None;
            code
        };

        let allow_backup = self
            .allow_backup_default
            .lock()
            .map(|g| *g)
            .unwrap_or(false);
        let platform = if request.platform.trim().is_empty() {
            "android"
        } else {
            request.platform.trim()
        };
        let (device, plain_token) = self.store.register_device(
            request.device_name.trim(),
            platform,
            remote_ip,
            allow_backup,
        )?;

        let server_proof = BASE64.encode(compute_proof(
            &matched_code,
            "srv",
            &nonce_bytes,
            self.cert.spki_sha256(),
        ));
        tracing::info!(device_id = %device.device_id, name = %device.name, "paired bridge device");
        Ok(PairingOutcome {
            succeeded: true,
            http_status: 200,
            error_code: None,
            error_message: None,
            response: Some(PairResponseDto {
                device_id: device.device_id.clone(),
                token: plain_token,
                bridge_id: bridge_id.to_string(),
                bridge_name: bridge_name.to_string(),
                protocol: BridgeProtocolRangeDto::default(),
                server_proof,
            }),
            device: Some(device),
        })
    }
}

fn closed_outcome() -> PairingOutcome {
    PairingOutcome {
        succeeded: false,
        http_status: 403,
        error_code: Some("pairing_closed".to_string()),
        error_message: Some("Pairing window is closed on this PC.".to_string()),
        response: None,
        device: None,
    }
}

/// Compute SPKI-bound pairing proof `HMAC-SHA256(code, label || client_nonce || spki_sha256)`.
#[must_use]
pub fn compute_proof(
    six_digit_code: &str,
    label: &str,
    client_nonce: &[u8],
    spki_sha256: &[u8],
) -> [u8; 32] {
    let normalized_code = six_digit_code.trim().replace('-', "");
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(normalized_code.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(label.as_bytes());
    mac.update(client_nonce);
    mac.update(spki_sha256);
    mac.finalize().into_bytes().into()
}

/// Build `seiribridge://pair?h=<ip>&p=<port>&c=<6digits>&fp=<hex>` matching Legacy `PairingQrBuilder.cs`.
pub fn build_pairing_uri(
    host_ip: &str,
    port: u16,
    code: &str,
    spki_sha256_hex: &str,
) -> Result<String, BridgeError> {
    let host = host_ip.trim();
    if host.is_empty() {
        return Err(BridgeError::InvalidArgument(
            "Host IP is required.".to_string(),
        ));
    }
    if port == 0 {
        return Err(BridgeError::InvalidArgument(
            "Port must be > 0.".to_string(),
        ));
    }
    let normalized_code = code.trim().replace('-', "");
    if normalized_code.len() != 6 || !normalized_code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BridgeError::InvalidArgument(
            "Pairing code must be 6 ASCII digits.".to_string(),
        ));
    }
    let normalized_fp = spki_sha256_hex.trim().to_ascii_lowercase();
    if normalized_fp.is_empty() {
        return Err(BridgeError::InvalidArgument(
            "SPKI SHA-256 fingerprint is required.".to_string(),
        ));
    }
    Ok(format!(
        "seiribridge://pair?h={}&p={port}&c={normalized_code}&fp={}",
        percent_encode_query(host),
        percent_encode_query(&normalized_fp)
    ))
}

/// Render a monochrome square QR RGBA image (`width`, `height`, `rgba`).
pub fn render_qr_rgba(
    payload: &str,
    pixels_per_module: u32,
    border_modules: u32,
) -> Result<(u32, u32, Vec<u8>), BridgeError> {
    if payload.is_empty() {
        return Err(BridgeError::InvalidArgument(
            "QR payload cannot be empty.".to_string(),
        ));
    }
    if pixels_per_module == 0 {
        return Err(BridgeError::InvalidArgument(
            "pixels_per_module must be >= 1.".to_string(),
        ));
    }
    let qr = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M)
        .map_err(|e| BridgeError::InvalidArgument(format!("QR encode failed: {e}")))?;
    let modules = u32::try_from(qr.width()).unwrap_or(0);
    let total_modules = modules + border_modules * 2;
    let side = total_modules * pixels_per_module;
    let mut rgba = vec![255u8; (side as usize) * (side as usize) * 4];

    for qy in 0..modules {
        for qx in 0..modules {
            if qr[(qx as usize, qy as usize)] == QrColor::Dark {
                let x0 = (qx + border_modules) * pixels_per_module;
                let y0 = (qy + border_modules) * pixels_per_module;
                for py in y0..y0 + pixels_per_module {
                    for px in x0..x0 + pixels_per_module {
                        let off = ((py * side + px) as usize) * 4;
                        rgba[off] = 0;
                        rgba[off + 1] = 0;
                        rgba[off + 2] = 0;
                        rgba[off + 3] = 255;
                    }
                }
            }
        }
    }
    Ok((side, side, rgba))
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_service_verifies_hmac_single_use_and_lockout_on_3_failures() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-pair-test-{}",
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        let cert = Arc::new(CertStore::load_or_create(&dir).unwrap());
        let store = Arc::new(JobStore::open_in_memory().unwrap());
        let svc = PairingService::new(cert.clone(), store, false);

        let nonce = [7u8; 16];
        let closed_req = PairRequestDto {
            device_name: "moto g45".into(),
            platform: "android".into(),
            app_version: "1.0".into(),
            client_nonce: BASE64.encode(nonce),
            proof: BASE64.encode(compute_proof("000000", "cli", &nonce, cert.spki_sha256())),
        };
        let closed = svc
            .verify_and_pair(&closed_req, Some("192.168.1.50"), "bridge-1", "PC")
            .unwrap();
        assert!(!closed.succeeded);
        assert_eq!(closed.error_code.as_deref(), Some("pairing_closed"));

        let win1 = svc.start_pairing_window();
        let bad_code = if win1.code == "999999" {
            "111111"
        } else {
            "999999"
        };
        let bad_req = PairRequestDto {
            device_name: "moto g45".into(),
            platform: "android".into(),
            app_version: "1.0".into(),
            client_nonce: BASE64.encode(nonce),
            proof: BASE64.encode(compute_proof(bad_code, "cli", &nonce, cert.spki_sha256())),
        };
        for _ in 0..3 {
            let wrong = svc
                .verify_and_pair(&bad_req, Some("192.168.1.50"), "bridge-1", "PC")
                .unwrap();
            assert!(!wrong.succeeded);
            assert_eq!(wrong.error_code.as_deref(), Some("pairing_failed"));
        }
        assert!(!svc.is_pairing_open());

        let win2 = svc.start_pairing_window();
        let good_req = PairRequestDto {
            device_name: "Pixel 9".into(),
            platform: "android".into(),
            app_version: "1.0".into(),
            client_nonce: BASE64.encode(nonce),
            proof: BASE64.encode(compute_proof(&win2.code, "cli", &nonce, cert.spki_sha256())),
        };
        let ok = svc
            .verify_and_pair(&good_req, Some("192.168.1.51"), "bridge-1", "PC")
            .unwrap();
        assert!(ok.succeeded);
        assert!(!svc.is_pairing_open());
        let expected_srv =
            BASE64.encode(compute_proof(&win2.code, "srv", &nonce, cert.spki_sha256()));
        assert_eq!(ok.response.unwrap().server_proof, expected_srv);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pairing_qr_uri_and_rgba_match_spec() {
        let fp = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let uri = build_pairing_uri("192.168.1.42", 47821, "123-456", fp).unwrap();
        assert_eq!(
            uri,
            format!("seiribridge://pair?h=192.168.1.42&p=47821&c=123456&fp={fp}")
        );

        let (w, h, rgba) = render_qr_rgba(&uri, 4, 2).unwrap();
        assert_eq!(w, h);
        assert!(w > 80);
        assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[0] == 0));
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[0] == 255));
    }
}
