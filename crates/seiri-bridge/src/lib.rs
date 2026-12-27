//! `seiri-bridge`: Android companion LAN HTTPS server, persistent ECDSA TLS certificate,
//! mDNS advertiser, SQLite job/device/backup store, and `seiri-bridge-contract/1.0` REST API.

pub mod backup;
pub mod cert;
pub mod engine;
pub mod error;
pub mod lan;
pub mod mdns;
pub mod models;
pub mod pairing;
pub mod server;
pub mod sidecar;
pub mod sniffer;
pub mod spool;
pub mod store;

pub use backup::{BackupCommitOutcome, BackupGate, BackupStore};
pub use cert::CertStore;
pub use engine::{
    BridgeTagFailure, BridgeTagOutput, BridgeTaggerBackend, JobEngine, ResolvedModelInfo,
    ResolvedTaggerConfig, WorkerTaggerBackend, compute_model_sig,
};
pub use error::BridgeError;
pub use mdns::{
    MdnsAdvertiser, SERVICE_TYPE, build_host_name, build_instance_name, build_txt_entries,
    resolve_machine_name,
};
pub use models::*;
pub use pairing::{
    PairingOutcome, PairingService, PairingWindowInfo, build_pairing_uri, compute_proof,
    render_qr_rgba,
};
pub use server::{BridgeHost, detect_lan_ipv4};
pub use spool::SpoolManager;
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
