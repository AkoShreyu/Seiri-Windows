//! LAN mDNS / DNS-SD advertisement matching `_seiribridge._tcp.local`.

use std::sync::Mutex;

use mdns_sd::{ServiceDaemon, ServiceInfo};

use crate::error::BridgeError;

pub const SERVICE_TYPE: &str = "_seiribridge._tcp.local";
pub const SERVICE_TYPE_FQDN: &str = "_seiribridge._tcp.local.";

/// Build `<sanitized-name>._seiribridge._tcp.local` (DNS label capped at 63 UTF-8 bytes).
#[must_use]
pub fn build_instance_name(display_name: Option<&str>) -> String {
    let raw = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(resolve_machine_name);
    let label = sanitize_dns_label(&raw, "seiri-bridge");
    format!("{label}.{SERVICE_TYPE}")
}

/// Build `<sanitized-host>.local`.
#[must_use]
pub fn build_host_name(host_name: Option<&str>) -> String {
    let mut raw = host_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(resolve_machine_name);
    for suffix in [".local.", ".local"] {
        if raw.len() >= suffix.len() && raw[raw.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            raw.truncate(raw.len() - suffix.len());
            break;
        }
    }
    let label = sanitize_dns_label(&raw, "localhost");
    format!("{label}.local")
}

/// Build TXT record pairs `v`, `id`, `name`, `fp` matching Legacy §3.1.
#[must_use]
pub fn build_txt_entries(
    bridge_id: &str,
    display_name: &str,
    short_fingerprint: &str,
) -> Vec<(&'static str, String)> {
    let trimmed_name = display_name.trim();
    let mut clean_name = if trimmed_name.is_empty() {
        resolve_machine_name()
    } else {
        trimmed_name.to_string()
    };
    if clean_name.chars().count() > 64 {
        clean_name = clean_name.chars().take(64).collect();
    }
    let fp: String = short_fingerprint
        .trim()
        .to_ascii_lowercase()
        .chars()
        .take(8)
        .collect();
    vec![
        ("v", "1".to_string()),
        ("id", bridge_id.to_string()),
        ("name", clean_name),
        ("fp", fp),
    ]
}

struct ActiveRegistration {
    daemon: ServiceDaemon,
    fullname: String,
}

/// Cross-platform LAN mDNS advertiser backed by `mdns-sd`.
/// Degrades cleanly to a logged no-op if mDNS socket binding fails.
pub struct MdnsAdvertiser {
    active: Mutex<Option<ActiveRegistration>>,
}

impl Default for MdnsAdvertiser {
    fn default() -> Self {
        Self::new()
    }
}

impl MdnsAdvertiser {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn is_advertising(&self) -> bool {
        self.active.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// Start or restart advertising `_seiribridge._tcp.local.` on `port`.
    pub fn start(
        &self,
        bridge_id: &str,
        display_name: &str,
        port: u16,
        short_fingerprint: &str,
    ) -> Result<(), BridgeError> {
        if port == 0 {
            return Err(BridgeError::InvalidArgument(
                "mDNS port must be non-zero".to_string(),
            ));
        }
        self.stop();

        let instance_full = build_instance_name(Some(display_name));
        let instance_label = instance_full
            .split('.')
            .next()
            .unwrap_or("seiri-bridge")
            .to_string();
        let host_fqdn = format!("{}.", build_host_name(None));
        let txt_pairs = build_txt_entries(bridge_id, display_name, short_fingerprint);
        let props: Vec<(&str, &str)> = txt_pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let daemon = match ServiceDaemon::new() {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!(error = %err, "mDNS daemon unavailable; manual IP pairing still works");
                return Ok(());
            }
        };

        let info = match ServiceInfo::new(
            SERVICE_TYPE_FQDN,
            &instance_label,
            &host_fqdn,
            "",
            port,
            props.as_slice(),
        ) {
            Ok(i) => i.enable_addr_auto(),
            Err(err) => {
                tracing::warn!(error = %err, "failed to construct mDNS service info");
                let _ = daemon.shutdown();
                return Ok(());
            }
        };

        let fullname = info.get_fullname().to_string();
        if let Err(err) = daemon.register(info) {
            tracing::warn!(error = %err, "mDNS register failed; manual IP pairing still works");
            let _ = daemon.shutdown();
            return Ok(());
        }

        if let Ok(mut guard) = self.active.lock() {
            *guard = Some(ActiveRegistration {
                daemon,
                fullname: fullname.clone(),
            });
        }
        tracing::info!(service = %fullname, port, "mDNS advertising _seiribridge._tcp.local");
        Ok(())
    }

    pub fn stop(&self) {
        let prev = self.active.lock().ok().and_then(|mut g| g.take());
        if let Some(reg) = prev {
            let _ = reg.daemon.unregister(&reg.fullname);
            let _ = reg.daemon.shutdown();
        }
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        self.stop();
    }
}

#[must_use]
pub fn resolve_machine_name() -> String {
    if let Ok(name) = std::env::var("COMPUTERNAME")
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    if let Ok(name) = std::env::var("HOSTNAME")
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    "Seiri-PC".to_string()
}

fn sanitize_dns_label(input: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        if ch.is_control() || ch == '.' {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    let mut trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        trimmed = fallback.to_string();
    }
    while trimmed.len() > 63 && trimmed.chars().count() > 1 {
        trimmed.pop();
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_instance_name_sanitizes_and_appends_service_type() {
        let name = build_instance_name(Some("Aura.Desktop\nPC"));
        assert_eq!(name, "Aura-Desktop-PC._seiribridge._tcp.local");

        let long_name = "x".repeat(90);
        let built = build_instance_name(Some(&long_name));
        let label = built.split('.').next().unwrap();
        assert!(label.len() <= 63);
        assert!(built.ends_with(&format!(".{SERVICE_TYPE}")));
    }

    #[test]
    fn build_host_name_normalizes_local_suffix() {
        assert_eq!(build_host_name(Some("my-pc")), "my-pc.local");
        assert_eq!(build_host_name(Some("my-pc.local")), "my-pc.local");
        assert_eq!(build_host_name(Some("my-pc.local.")), "my-pc.local");
    }

    #[test]
    fn build_txt_entries_matches_spec() {
        let entries = build_txt_entries(
            "7a9d3b2c-0000-4000-8000-000000000001",
            "Workstation",
            "ABCDEF0123456789",
        );
        assert_eq!(
            entries,
            vec![
                ("v", "1".to_string()),
                ("id", "7a9d3b2c-0000-4000-8000-000000000001".to_string()),
                ("name", "Workstation".to_string()),
                ("fp", "abcdef01".to_string()),
            ]
        );
    }

    #[test]
    fn mdns_advertiser_start_restart_stop_lifecycle_does_not_fail() {
        let adv = MdnsAdvertiser::new();
        adv.start("bridge-1", "SeiriTestPC", 47821, "0123abcd")
            .unwrap();
        adv.start("bridge-1", "SeiriTestPC", 47822, "0123abcd")
            .unwrap();
        adv.stop();
        assert!(!adv.is_advertising());
    }
}
