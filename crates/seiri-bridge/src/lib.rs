//! `seiri-bridge`: Android companion LAN HTTPS server, persistent ECDSA TLS certificate,
//! mDNS advertiser, SQLite job/device/backup store, and `seiri-bridge-contract/1.0` REST API.

pub mod cert;
pub mod error;
pub mod mdns;
pub mod models;
pub mod sidecar;
pub mod store;

pub use cert::CertStore;
pub use error::BridgeError;
pub use mdns::{
    MdnsAdvertiser, SERVICE_TYPE, build_host_name, build_instance_name, build_txt_entries,
};
pub use models::*;
pub use store::JobStore;

use std::path::{Path, PathBuf};

/// Standard bridge directory paths derived from the app's data directory.
#[derive(Debug, Clone)]
pub struct BridgePaths {
    pub bridge_dir: PathBuf,
    pub db_path: PathBuf,
    pub spool_dir: PathBuf,
}

impl BridgePaths {
    #[must_use]
    pub fn from_data_dir(data_dir: &Path, custom_spool_dir: &str) -> Self {
        let bridge_dir = data_dir.join("bridge");
        let spool_dir = if custom_spool_dir.trim().is_empty() {
            bridge_dir.join("spool")
        } else {
            PathBuf::from(custom_spool_dir.trim())
        };
        Self {
            db_path: bridge_dir.join("bridge.db"),
            bridge_dir,
            spool_dir,
        }
    }
}
