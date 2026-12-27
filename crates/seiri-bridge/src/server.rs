//! `axum` + `tokio-rustls` HTTPS server implementing `seiri-bridge-contract/1.0`.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Extension, Path as AxumPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, head, post};
use axum::{Json, Router};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as HyperBuilder;
use hyper_util::service::TowerToHyperService;
use seiri_core::Settings;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use time::{Duration as TimeDuration, OffsetDateTime};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use crate::backup::sha256_file_hex;
use crate::cert::CertStore;
use crate::engine::JobEngine;
use crate::error::BridgeError;
use crate::lan::is_allowed_ip;
use crate::mdns::resolve_machine_name;
use crate::models::{
    AckResultsRequestDto, AuthFailureKind, BridgeErrorDetailDto, BridgeErrorResponseDto,
    BridgeInfoBackupDto, BridgeInfoLeaseDto, BridgeInfoLimitsDto, BridgeInfoModelDto,
    BridgeInfoQueueDto, BridgeInfoResponseDto, BridgeInfoTaggerDto, BridgeProtocolRangeDto,
    CreateJobRequestDto, CreateJobResponseDto, CreateJobResponseItemDto, DeviceRecord,
    JobItemInput, JobOptionsSpec, JobResultsResponseDto, JobSourceSpec, JobStatusCountsDto,
    JobStatusQueueDto, JobStatusResponseDto, MAX_ITEMS_PER_JOB, MAX_JSON_BYTES,
    MAX_OPEN_JOBS_PER_DEVICE, MAX_ORIGINAL_BYTES, MAX_PROXY_BYTES, PROTOCOL_MAX, PROTOCOL_MIN,
    PairRequestDto, TAG_INPUT_EDGE, UPLOAD_CHUNK_BYTES, UploadConflictResponseDto,
    UploadProgressResponseDto, item_states,
};
use crate::pairing::PairingService;
use crate::sidecar::PROFILE_ANDROID;
use crate::sniffer::try_validate_proxy;
use crate::spool::SpoolManager;

#[derive(Clone, Copy)]
struct PeerIp(IpAddr);

struct AuthRateLimiter {
    failures: Mutex<HashMap<String, VecDeque<OffsetDateTime>>>,
    lockouts: Mutex<HashMap<String, OffsetDateTime>>,
}

impl AuthRateLimiter {
    fn new() -> Self {
        Self {
            failures: Mutex::new(HashMap::new()),
            lockouts: Mutex::new(HashMap::new()),
        }
    }

    fn check_lockout(&self, ip: &str) -> Option<i32> {
        let now = OffsetDateTime::now_utc();
        let mut lockouts = self.lockouts.lock().ok()?;
        let until = lockouts.get(ip).copied()?;
        if now < until {
            let secs = (until - now).whole_seconds().max(1);
            return Some(i32::try_from(secs).unwrap_or(60));
        }
        lockouts.remove(ip);
        None
    }

    fn record_failure(&self, ip: &str) -> bool {
        let now = OffsetDateTime::now_utc();
        let Ok(mut map) = self.failures.lock() else {
            return false;
        };
        let q = map.entry(ip.to_string()).or_default();
        while let Some(&front) = q.front() {
            if now - front > TimeDuration::minutes(1) {
                q.pop_front();
            } else {
                break;
            }
        }
        q.push_back(now);
        if q.len() >= 10 {
            q.clear();
            if let Ok(mut lockouts) = self.lockouts.lock() {
                lockouts.insert(ip.to_string(), now + TimeDuration::seconds(60));
            }
            return true;
        }
        false
    }
}

#[derive(Clone)]
struct AppState {
    bridge_id: String,
    bridge_name: String,
    engine: Arc<JobEngine>,
    pairing: Arc<PairingService>,
    settings_fn: Arc<dyn Fn() -> Settings + Send + Sync>,
    limiter: Arc<AuthRateLimiter>,
}

pub struct BridgeHost {
    cert: Arc<CertStore>,
    engine: Arc<JobEngine>,
    pairing: Arc<PairingService>,
    settings_fn: Arc<dyn Fn() -> Settings + Send + Sync>,
    actual_port: AtomicU16,
    shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl BridgeHost {
    #[must_use]
    pub fn new(
        cert: Arc<CertStore>,
        engine: Arc<JobEngine>,
        pairing: Arc<PairingService>,
        settings_fn: Arc<dyn Fn() -> Settings + Send + Sync>,
    ) -> Self {
        Self {
            cert,
            engine,
            pairing,
            settings_fn,
            actual_port: AtomicU16::new(0),
            shutdown_tx: Mutex::new(None),
            task: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn actual_port(&self) -> u16 {
        self.actual_port.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn is_listening(&self) -> bool {
        self.actual_port() > 0
    }

    #[must_use]
    pub fn bridge_name(&self) -> String {
        resolve_machine_name()
    }

    /// Bind TCP listener on `0.0.0.0:<port>` (or `port_override`) and serve `seiri-bridge-contract/1.0` over TLS.
    pub async fn start(&self, port_override: Option<u16>) -> Result<u16, BridgeError> {
        if self.is_listening() {
            return Ok(self.actual_port());
        }
        let bridge_id = self.engine.store().get_or_create_bridge_id()?;
        let port = port_override.unwrap_or_else(|| (self.settings_fn)().bridge.port);
        let tls_cfg = self.cert.rustls_server_config()?;
        let acceptor = TlsAcceptor::from(tls_cfg);

        let listener = TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await?;
        let bound_port = listener.local_addr()?.port();
        self.actual_port.store(bound_port, Ordering::Relaxed);

        let state = AppState {
            bridge_id,
            bridge_name: self.bridge_name(),
            engine: Arc::clone(&self.engine),
            pairing: Arc::clone(&self.pairing),
            settings_fn: Arc::clone(&self.settings_fn),
            limiter: Arc::new(AuthRateLimiter::new()),
        };

        let router = build_router(state.clone());
        let (tx, mut rx) = watch::channel(false);
        if let Ok(mut g) = self.shutdown_tx.lock() {
            *g = Some(tx);
        }

        let settings_fn = Arc::clone(&self.settings_fn);
        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() || *rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let (tcp, peer) = match accepted {
                            Ok(pair) => pair,
                            Err(err) => {
                                tracing::debug!(error = %err, "bridge accept error");
                                continue;
                            }
                        };
                        let allow_tailscale = (settings_fn)().bridge.allow_tailscale;
                        if !is_allowed_ip(peer.ip(), allow_tailscale) {
                            drop(tcp);
                            continue;
                        }
                        let acceptor = acceptor.clone();
                        let app = router.clone();
                        let mut conn_rx = rx.clone();
                        tokio::spawn(async move {
                            let Ok(tls_stream) = acceptor.accept(tcp).await else {
                                return;
                            };
                            let peer_ip = normalize_ip(peer.ip());
                            let svc = tower::service_fn(
                                move |req: axum::http::Request<hyper::body::Incoming>| {
                                    let mut req = req.map(Body::new);
                                    req.extensions_mut().insert(PeerIp(peer_ip));
                                    app.clone().oneshot(req)
                                },
                            );
                            let io = TokioIo::new(tls_stream);
                            let builder = HyperBuilder::new(TokioExecutor::new());
                            let conn = builder.serve_connection(io, TowerToHyperService::new(svc));
                            tokio::pin!(conn);
                            tokio::select! {
                                _ = conn.as_mut() => {}
                                _ = conn_rx.changed() => {
                                    conn.as_mut().graceful_shutdown();
                                    let _ = conn.await;
                                }
                            }
                        });
                    }
                }
            }
        });

        if let Ok(mut g) = self.task.lock() {
            *g = Some(accept_task);
        }
        tracing::info!(
            port = bound_port,
            spki = %self.cert.spki_fingerprint_short(),
            "BridgeHost listening over HTTPS"
        );
        Ok(bound_port)
    }

    pub async fn stop(&self) {
        self.actual_port.store(0, Ordering::Relaxed);
        if let Some(tx) = self.shutdown_tx.lock().ok().and_then(|mut g| g.take()) {
            let _ = tx.send(true);
        }
        if let Some(handle) = self.task.lock().ok().and_then(|mut g| g.take()) {
            let _ = handle.await;
        }
    }
}

fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/v1/info", get(handle_get_info))
        .route("/v1/pair", post(handle_pair))
        .route("/v1/devices/me", delete(handle_delete_self))
        .route("/v1/jobs", post(handle_create_job))
        .route(
            "/v1/jobs/{job_id}",
            get(handle_get_job).delete(handle_delete_job),
        )
        .route(
            "/v1/jobs/{job_id}/items/{item_key}/proxy",
            head(handle_head_proxy).put(handle_put_proxy),
        )
        .route(
            "/v1/jobs/{job_id}/items/{item_key}/original",
            head(handle_head_original).put(handle_put_original),
        )
        .route("/v1/jobs/{job_id}/results", get(handle_get_results))
        .route("/v1/jobs/{job_id}/ack", post(handle_ack))
        .route("/v1/jobs/{job_id}/cancel", post(handle_cancel_job))
        .layer(middleware::from_fn(protocol_header_middleware))
        .with_state(state)
}

async fn protocol_header_middleware(req: Request, next: Next) -> Response {
    if let Some(val) = req.headers().get("X-Seiri-Protocol") {
        let raw = val.to_str().unwrap_or("").trim();
        let ok = raw
            .parse::<i32>()
            .is_ok_and(|ver| (PROTOCOL_MIN..=PROTOCOL_MAX).contains(&ver));
        if !ok {
            return error_response(
                StatusCode::BAD_REQUEST,
                "protocol_unsupported",
                format!(
                    "Unsupported protocol version '{raw}'. Supported: {PROTOCOL_MIN}..{PROTOCOL_MAX}."
                ),
                None,
            );
        }
    }
    next.run(req).await
}

async fn handle_get_info(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
) -> Response {
    let mut dto = BridgeInfoResponseDto {
        bridge_id: state.bridge_id.clone(),
        name: state.bridge_name.clone(),
        protocol: BridgeProtocolRangeDto::default(),
        pairing_open: state.pairing.is_pairing_open(),
        bridge_version: None,
        tagger: None,
        limits: None,
        lease: None,
        queue: None,
        backup: None,
    };

    if let Some(auth_val) = headers.get("Authorization").and_then(|v| v.to_str().ok())
        && !auth_val.trim().is_empty()
    {
        let device = match authenticate(&state, ip, Some(auth_val)) {
            Ok(dev) => dev,
            Err(resp) => return resp,
        };
        let resolved = state.engine.backend().resolve_current_config();
        let pending_jobs = state.engine.store().count_pending_jobs().unwrap_or(0);
        let gate = state.engine.backup().evaluate_gate(&device);

        dto.bridge_version = Some(env!("CARGO_PKG_VERSION").to_string());
        dto.tagger = Some(BridgeInfoTaggerDto {
            ready: resolved.ready(),
            provider: resolved.effective_provider.clone(),
            model_sig: resolved.model_sig.clone(),
            max_tags: resolved.max_tags,
            models: resolved
                .models
                .iter()
                .map(|m| BridgeInfoModelDto {
                    id: m.id.clone(),
                    sha256: m.sha256.clone(),
                    preprocess: m.preprocess.clone(),
                    general: m.general_threshold,
                    character: m.character_threshold,
                })
                .collect(),
        });
        dto.limits = Some(BridgeInfoLimitsDto {
            max_items_per_job: i32::try_from(MAX_ITEMS_PER_JOB).unwrap_or(2000),
            max_proxy_bytes: MAX_PROXY_BYTES,
            max_original_bytes: MAX_ORIGINAL_BYTES,
            tag_input_edge: TAG_INPUT_EDGE,
            upload_chunk_bytes: UPLOAD_CHUNK_BYTES,
        });
        let busy_with = match state.engine.backend().waiting_for().as_deref() {
            Some("app") => Some("app".to_string()),
            _ if state.engine.backend().is_worker_running() => Some("bridge".to_string()),
            _ => None,
        };
        dto.lease = Some(BridgeInfoLeaseDto { busy_with });
        dto.queue = Some(BridgeInfoQueueDto { pending_jobs });
        dto.backup = Some(BridgeInfoBackupDto {
            allowed: gate.allowed,
        });
    }

    (StatusCode::OK, Json(dto)).into_response()
}

async fn handle_pair(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    body: Body,
) -> Response {
    let req: PairRequestDto = match read_json_body(body).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let ip_str = ip.to_string();
    match state
        .pairing
        .verify_and_pair(&req, Some(&ip_str), &state.bridge_id, &state.bridge_name)
    {
        Ok(outcome) if outcome.succeeded => (
            StatusCode::OK,
            Json(outcome.response.expect("pair response")),
        )
            .into_response(),
        Ok(outcome) => error_response(
            StatusCode::from_u16(outcome.http_status).unwrap_or(StatusCode::FORBIDDEN),
            outcome.error_code.as_deref().unwrap_or("pairing_failed"),
            outcome.error_message.unwrap_or_default(),
            None,
        ),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        ),
    }
}

async fn handle_delete_self(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if let Err(err) = state.engine.store().revoke_device(&device.device_id) {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }
    tracing::info!(device_id = %device.device_id, name = %device.name, "device self-unpaired");
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_create_job(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let req: CreateJobRequestDto = match read_json_body(body).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if req.client_job_id.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "clientJobId is required.",
            None,
        );
    }
    if req.items.len() > MAX_ITEMS_PER_JOB {
        return error_response(
            StatusCode::BAD_REQUEST,
            "too_large",
            format!("Job exceeds maxItemsPerJob ({MAX_ITEMS_PER_JOB})."),
            None,
        );
    }

    let open_jobs = state
        .engine
        .store()
        .count_open_jobs_for_device(&device.device_id)
        .unwrap_or(0);
    if open_jobs >= i32::try_from(MAX_OPEN_JOBS_PER_DEVICE).unwrap_or(3) {
        let existing = state
            .engine
            .store()
            .find_job_id_by_client_job_id(&device.device_id, &req.client_job_id)
            .ok()
            .flatten();
        if existing.is_none() {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_jobs",
                format!("Too many open jobs (limit {MAX_OPEN_JOBS_PER_DEVICE})."),
                Some(15),
            );
        }
    }

    let mut incoming_bytes = 0u64;
    for item in &req.items {
        if item.proxy_bytes < 0 || item.proxy_bytes > MAX_PROXY_BYTES {
            return error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                format!(
                    "Proxy size {} exceeds {MAX_PROXY_BYTES} bytes.",
                    item.proxy_bytes
                ),
                None,
            );
        }
        incoming_bytes =
            incoming_bytes.saturating_add(u64::try_from(item.proxy_bytes).unwrap_or(0));
    }

    let settings = (state.settings_fn)();
    let cap_bytes = u64::from(settings.bridge.spool_cap_gb.max(1)) * 1024 * 1024 * 1024;
    if state
        .engine
        .spool()
        .total_spool_bytes()
        .saturating_add(incoming_bytes)
        > cap_bytes
        || !state.engine.spool().has_enough_disk_space(incoming_bytes)
    {
        return error_response(
            StatusCode::INSUFFICIENT_STORAGE,
            "disk_full",
            "Insufficient spool or disk space on PC.",
            None,
        );
    }

    let inputs: Vec<JobItemInput> = req
        .items
        .into_iter()
        .map(|i| JobItemInput {
            item_key: i.item_key,
            ext: i.ext,
            orig_name: i.orig_name,
            orig_bytes: i.orig_bytes,
            proxy_bytes: i.proxy_bytes,
            width: i.width,
            height: i.height,
            local_source_path: None,
        })
        .collect();
    let source = JobSourceSpec {
        album_path: req.source.as_ref().and_then(|s| s.album_path.clone()),
        album_name: req.source.as_ref().and_then(|s| s.album_name.clone()),
    };
    let options = JobOptionsSpec {
        profile: req
            .options
            .as_ref()
            .map(|o| o.profile.clone())
            .unwrap_or_else(|| PROFILE_ANDROID.to_string()),
        backup: req.options.as_ref().is_some_and(|o| o.backup),
        policy: req
            .options
            .as_ref()
            .map(|o| o.policy.clone())
            .unwrap_or_else(|| "merge".to_string()),
    };

    let outcome = match state.engine.create_job(
        &device.device_id,
        &req.client_job_id,
        &source,
        &options,
        &inputs,
        device.require_approval,
    ) {
        Ok(o) => o,
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
                None,
            );
        }
    };

    let status = if outcome.is_existing {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    let dto = CreateJobResponseDto {
        job_id: outcome.job_id,
        state: outcome.state,
        upload_chunk_bytes: outcome.upload_chunk_bytes,
        items: outcome
            .items
            .into_iter()
            .map(|i| CreateJobResponseItemDto {
                item_key: i.item_key,
                state: i.state,
                error: i.error,
            })
            .collect(),
    };
    (status, Json(dto)).into_response()
}

async fn handle_get_job(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let Ok(Some(st)) = state.engine.get_job_status(&job_id) else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    };
    if st.device_id != device.device_id {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let dto = JobStatusResponseDto {
        job_id: st.job_id,
        state: st.state,
        counts: JobStatusCountsDto {
            total: st.counts.total,
            uploaded: st.counts.uploaded,
            tagged: st.counts.tagged,
            failed: st.counts.failed,
            skipped: st.counts.skipped,
        },
        queue: JobStatusQueueDto {
            position: st.queue.position,
            waiting_for: st.queue.waiting_for,
        },
        last_seq: st.last_seq,
        model_sig: st.model_sig,
        message: st.message,
    };
    (StatusCode::OK, Json(dto)).into_response()
}

async fn handle_head_proxy(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath((job_id, item_key)): AxumPath<(String, String)>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) || !SpoolManager::is_valid_item_key(&item_key) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "not_found",
            "Invalid jobId or itemKey.",
            None,
        );
    }
    let Ok(Some(item)) =
        state
            .engine
            .store()
            .get_upload_item(&job_id, &device.device_id, &item_key)
    else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Item not found.", None);
    };
    let offset = if matches!(
        item.state.as_str(),
        item_states::QUEUED | item_states::TAGGING | item_states::TAGGED
    ) {
        item.proxy_bytes
    } else {
        let final_path = item.spool_path.map(std::path::PathBuf::from).or_else(|| {
            state
                .engine
                .spool()
                .get_proxy_path(&job_id, &item_key, ".png")
                .ok()
        });
        final_path
            .and_then(|p| state.engine.spool().get_part_path(&p).ok())
            .and_then(|part| fs::metadata(part).ok())
            .map(|m| i64::try_from(m.len()).unwrap_or(0))
            .unwrap_or(0)
    };
    let mut resp = StatusCode::OK.into_response();
    if let Ok(val) = HeaderValue::from_str(&offset.to_string()) {
        resp.headers_mut().insert("Upload-Offset", val);
    }
    resp
}

#[derive(Deserialize, Default)]
struct OffsetQuery {
    offset: Option<i64>,
}

async fn handle_put_proxy(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath((job_id, item_key)): AxumPath<(String, String)>,
    Query(query): Query<OffsetQuery>,
    body: Body,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) || !SpoolManager::is_valid_item_key(&item_key) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "not_found",
            "Invalid jobId or itemKey.",
            None,
        );
    }
    let Ok(Some(item)) =
        state
            .engine
            .store()
            .get_upload_item(&job_id, &device.device_id, &item_key)
    else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Item not found.", None);
    };

    if matches!(
        item.state.as_str(),
        item_states::QUEUED | item_states::TAGGING | item_states::TAGGED
    ) {
        return (
            StatusCode::OK,
            Json(UploadProgressResponseDto {
                offset: item.proxy_bytes,
                complete: true,
                state: None,
                deduplicated: None,
                rel_path: None,
            }),
        )
            .into_response();
    }
    if item.proxy_bytes <= 0 || item.proxy_bytes > MAX_PROXY_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Proxy exceeds allowed maximum size.",
            None,
        );
    }

    let final_path = match item
        .spool_path
        .map(std::path::PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| {
            state
                .engine
                .spool()
                .get_proxy_path(&job_id, &item_key, ".png")
        }) {
        Ok(p) => p,
        Err(err) => {
            return error_response(StatusCode::BAD_REQUEST, "not_found", err.to_string(), None);
        }
    };
    let part_path = match state.engine.spool().get_part_path(&final_path) {
        Ok(p) => p,
        Err(err) => {
            return error_response(StatusCode::BAD_REQUEST, "not_found", err.to_string(), None);
        }
    };
    if let Some(parent) = part_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let current_len = fs::metadata(&part_path)
        .map(|m| i64::try_from(m.len()).unwrap_or(0))
        .unwrap_or(0);
    let requested_offset = query.offset.unwrap_or(0).max(0);
    if requested_offset != current_len {
        return (
            StatusCode::CONFLICT,
            Json(UploadConflictResponseDto {
                offset: current_len,
            }),
        )
            .into_response();
    }

    let remaining = u64::try_from((item.proxy_bytes - current_len).max(0)).unwrap_or(0);
    if !state.engine.spool().has_enough_disk_space(remaining) {
        return error_response(
            StatusCode::INSUFFICIENT_STORAGE,
            "disk_full",
            "Insufficient free disk space on PC.",
            None,
        );
    }

    let new_len = match stream_body_to_part(
        body,
        &part_path,
        current_len,
        item.proxy_bytes.min(MAX_PROXY_BYTES),
        "Uploaded bytes exceed declared proxy size or limit.",
    )
    .await
    {
        Ok(len) => len,
        Err(resp) => return resp,
    };

    if new_len < item.proxy_bytes {
        let _ = state.engine.store().mark_item_uploading(
            &job_id,
            &item_key,
            &final_path.to_string_lossy(),
        );
        return (
            StatusCode::OK,
            Json(UploadProgressResponseDto {
                offset: new_len,
                complete: false,
                state: None,
                deduplicated: None,
                rel_path: None,
            }),
        )
            .into_response();
    }

    let actual_hash = match sha256_file_hex(&part_path) {
        Ok(h) => h,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
                None,
            );
        }
    };
    let declared_sha = headers
        .get("X-Content-SHA256")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if actual_hash != item_key || (!declared_sha.is_empty() && actual_hash != declared_sha) {
        let _ = fs::remove_file(&part_path);
        return error_response(
            StatusCode::BAD_REQUEST,
            "hash_mismatch",
            "Uploaded proxy SHA-256 did not match itemKey.",
            None,
        );
    }

    let sniffed = match try_validate_proxy(&part_path) {
        Ok(s) => s,
        Err(msg) => {
            let _ = fs::remove_file(&part_path);
            return error_response(StatusCode::BAD_REQUEST, "unsupported_type", msg, None);
        }
    };
    let typed_final =
        match state
            .engine
            .spool()
            .get_proxy_path(&job_id, &item_key, sniffed.extension)
        {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                return error_response(StatusCode::BAD_REQUEST, "not_found", err.to_string(), None);
            }
        };
    if let Err(err) = fs::rename(&part_path, &typed_final) {
        let _ = fs::remove_file(&part_path);
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }
    if let Err(err) = state
        .engine
        .mark_item_uploaded(&job_id, &item_key, &typed_final)
    {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }

    (
        StatusCode::OK,
        Json(UploadProgressResponseDto {
            offset: new_len,
            complete: true,
            state: None,
            deduplicated: None,
            rel_path: None,
        }),
    )
        .into_response()
}

async fn handle_head_original(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath((job_id, item_key)): AxumPath<(String, String)>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let gate = state.engine.backup().evaluate_gate(&device);
    if !gate.allowed {
        return error_response(
            StatusCode::from_u16(gate.http_status).unwrap_or(StatusCode::FORBIDDEN),
            &gate.error_code,
            gate.error_message,
            None,
        );
    }
    if !SpoolManager::is_valid_job_id(&job_id) || !SpoolManager::is_valid_item_key(&item_key) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "not_found",
            "Invalid jobId or itemKey.",
            None,
        );
    }
    let Ok(Some(item)) =
        state
            .engine
            .store()
            .get_backup_upload_item(&job_id, &device.device_id, &item_key)
    else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Item not found.", None);
    };
    let offset = if item.backup_state.as_deref() == Some("stored") {
        item.orig_bytes
    } else {
        state
            .engine
            .spool()
            .get_original_part_path(&job_id, &item_key)
            .ok()
            .and_then(|part| fs::metadata(part).ok())
            .map(|m| i64::try_from(m.len()).unwrap_or(0))
            .unwrap_or(0)
    };
    let mut resp = StatusCode::OK.into_response();
    if let Ok(val) = HeaderValue::from_str(&offset.to_string()) {
        resp.headers_mut().insert("Upload-Offset", val);
    }
    resp
}

async fn handle_put_original(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath((job_id, item_key)): AxumPath<(String, String)>,
    Query(query): Query<OffsetQuery>,
    body: Body,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let gate = state.engine.backup().evaluate_gate(&device);
    if !gate.allowed {
        return error_response(
            StatusCode::from_u16(gate.http_status).unwrap_or(StatusCode::FORBIDDEN),
            &gate.error_code,
            gate.error_message,
            None,
        );
    }
    if !SpoolManager::is_valid_job_id(&job_id) || !SpoolManager::is_valid_item_key(&item_key) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "not_found",
            "Invalid jobId or itemKey.",
            None,
        );
    }
    let Ok(Some(item)) =
        state
            .engine
            .store()
            .get_backup_upload_item(&job_id, &device.device_id, &item_key)
    else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Item not found.", None);
    };

    if item.backup_state.as_deref() == Some("stored") {
        return (
            StatusCode::OK,
            Json(UploadProgressResponseDto {
                offset: item.orig_bytes,
                complete: true,
                state: Some("stored".to_string()),
                deduplicated: None,
                rel_path: item.backup_rel_path,
            }),
        )
            .into_response();
    }
    if item.orig_bytes <= 0 || item.orig_bytes > MAX_ORIGINAL_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Original exceeds allowed maximum size.",
            None,
        );
    }

    let part_path = match state
        .engine
        .spool()
        .get_original_part_path(&job_id, &item_key)
    {
        Ok(p) => p,
        Err(err) => {
            return error_response(StatusCode::BAD_REQUEST, "not_found", err.to_string(), None);
        }
    };
    let current_len = fs::metadata(&part_path)
        .map(|m| i64::try_from(m.len()).unwrap_or(0))
        .unwrap_or(0);
    let requested_offset = query.offset.unwrap_or(0).max(0);
    if requested_offset != current_len {
        return (
            StatusCode::CONFLICT,
            Json(UploadConflictResponseDto {
                offset: current_len,
            }),
        )
            .into_response();
    }

    let declared_sha = headers
        .get("X-Content-SHA256")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    if current_len == 0 {
        if !SpoolManager::is_valid_item_key(&declared_sha) {
            return error_response(
                StatusCode::BAD_REQUEST,
                "hash_mismatch",
                "X-Content-SHA256 is required on the first chunk.",
                None,
            );
        }
        if let Ok(Some(deduped)) = state.engine.backup().try_deduplicate_by_header(
            &item,
            &device,
            &gate.backup_root,
            &declared_sha,
            &part_path,
        ) {
            return (
                StatusCode::OK,
                Json(UploadProgressResponseDto {
                    offset: deduped.offset,
                    complete: true,
                    state: deduped.state,
                    deduplicated: Some(deduped.deduplicated),
                    rel_path: deduped.rel_path,
                }),
            )
                .into_response();
        }
    }

    if let Some(parent) = part_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let remaining = u64::try_from((item.orig_bytes - current_len).max(0)).unwrap_or(0);
    if !state.engine.spool().has_enough_disk_space(remaining)
        || !state.engine.backup().has_enough_disk_space(
            &gate.backup_root,
            remaining,
            gate.min_free_gb,
        )
    {
        return error_response(
            StatusCode::INSUFFICIENT_STORAGE,
            "disk_full",
            "Insufficient free disk space on PC for backup.",
            None,
        );
    }

    let new_len = match stream_body_to_part(
        body,
        &part_path,
        current_len,
        item.orig_bytes.min(MAX_ORIGINAL_BYTES),
        "Uploaded bytes exceed declared original size or limit.",
    )
    .await
    {
        Ok(len) => len,
        Err(resp) => return resp,
    };

    if new_len < item.orig_bytes {
        let _ = state
            .engine
            .store()
            .mark_backup_uploading(&job_id, &item_key);
        return (
            StatusCode::OK,
            Json(UploadProgressResponseDto {
                offset: new_len,
                complete: false,
                state: Some("uploading".to_string()),
                deduplicated: None,
                rel_path: None,
            }),
        )
            .into_response();
    }

    let declared_opt = (!declared_sha.is_empty()).then_some(declared_sha.as_str());
    match state.engine.backup().commit_uploaded_original(
        &item,
        &device,
        &gate.backup_root,
        gate.min_free_gb,
        &part_path,
        declared_opt,
    ) {
        Ok(outcome) if outcome.succeeded => (
            StatusCode::OK,
            Json(UploadProgressResponseDto {
                offset: outcome.offset,
                complete: true,
                state: outcome.state,
                deduplicated: Some(outcome.deduplicated),
                rel_path: outcome.rel_path,
            }),
        )
            .into_response(),
        Ok(outcome) => error_response(
            StatusCode::from_u16(outcome.http_status).unwrap_or(StatusCode::BAD_REQUEST),
            outcome.error_code.as_deref().unwrap_or("backup_failed"),
            outcome.error_message.unwrap_or_default(),
            None,
        ),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        ),
    }
}

#[derive(Deserialize, Default)]
struct ResultsQuery {
    after: Option<i32>,
    limit: Option<i32>,
}

async fn handle_get_results(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
    Query(query): Query<ResultsQuery>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let owner = state.engine.store().get_job_owner(&job_id).ok().flatten();
    if owner.as_deref() != Some(device.device_id.as_str()) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let after = query.after.unwrap_or(0).max(0);
    let limit = query.limit.unwrap_or(500).clamp(1, 500);
    let Ok(Some(page)) = state.engine.get_results(&job_id, after, limit) else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    };
    (
        StatusCode::OK,
        Json(JobResultsResponseDto {
            last_seq: page.last_seq,
            done: page.done,
            results: page.results,
        }),
    )
        .into_response()
}

async fn handle_ack(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
    body: Body,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let owner = state.engine.store().get_job_owner(&job_id).ok().flatten();
    if owner.as_deref() != Some(device.device_id.as_str()) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let req: AckResultsRequestDto = match read_json_body(body).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if let Err(err) = state.engine.ack_results(&job_id, req.up_to_seq) {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_cancel_job(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let owner = state.engine.store().get_job_owner(&job_id).ok().flatten();
    if owner.as_deref() != Some(device.device_id.as_str()) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    if let Err(err) = state.engine.cancel_job(&job_id) {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_delete_job(
    State(state): State<AppState>,
    Extension(PeerIp(ip)): Extension<PeerIp>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
) -> Response {
    let device = match require_device(&state, ip, &headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    if !SpoolManager::is_valid_job_id(&job_id) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    let owner = state.engine.store().get_job_owner(&job_id).ok().flatten();
    if owner.as_deref() != Some(device.device_id.as_str()) {
        return error_response(StatusCode::NOT_FOUND, "not_found", "Job not found.", None);
    }
    if let Err(err) = state.engine.delete_job(&job_id) {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            err.to_string(),
            None,
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

// ---------------------------------------------------------------------------
// Auth, JSON body, and streaming upload helpers
// ---------------------------------------------------------------------------

fn require_device(
    state: &AppState,
    ip: IpAddr,
    headers: &HeaderMap,
) -> Result<DeviceRecord, Response> {
    let header = headers.get("Authorization").and_then(|v| v.to_str().ok());
    authenticate(state, ip, header)
}

fn authenticate(
    state: &AppState,
    ip: IpAddr,
    auth_header: Option<&str>,
) -> Result<DeviceRecord, Response> {
    let ip_key = ip.to_string();
    if let Some(retry) = state.limiter.check_lockout(&ip_key) {
        return Err(error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "unauthorized",
            "Too many authentication failures. Back off.",
            Some(retry),
        ));
    }

    let result = match state
        .engine
        .store()
        .authenticate_device(auth_header, Some(&ip_key))
    {
        Ok(r) => r,
        Err(err) => {
            return Err(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
                None,
            ));
        }
    };

    if result.succeeded
        && let Some(device) = result.device
    {
        return Ok(device);
    }

    if state.limiter.record_failure(&ip_key) {
        return Err(error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "unauthorized",
            "Too many authentication failures. Back off.",
            Some(60),
        ));
    }

    if result.failure_kind == AuthFailureKind::DeviceRevoked {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "device_revoked",
            "This device has been revoked on the PC.",
            None,
        ))
    } else {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Missing or invalid bearer token.",
            None,
        ))
    }
}

async fn read_json_body<T: DeserializeOwned>(body: Body) -> Result<T, Response> {
    use http_body_util::BodyExt as _;
    let mut collected = Vec::new();
    let mut body = body;
    while let Some(frame_res) = body.frame().await {
        let frame = frame_res.map_err(|e| {
            error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("Failed reading body: {e}"),
                None,
            )
        })?;
        if let Some(chunk) = frame.data_ref() {
            if collected.len() + chunk.len() > MAX_JSON_BYTES {
                return Err(error_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    format!("JSON body exceeds {MAX_JSON_BYTES} bytes."),
                    None,
                ));
            }
            collected.extend_from_slice(chunk);
        }
    }
    if collected.is_empty() {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Empty JSON body.",
            None,
        ));
    }
    serde_json::from_slice(&collected).map_err(|e| {
        error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("Invalid JSON: {e}"),
            None,
        )
    })
}

async fn stream_body_to_part(
    mut body: Body,
    part_path: &std::path::Path,
    current_len: i64,
    max_allowed_total: i64,
    too_large_msg: &str,
) -> Result<i64, Response> {
    use http_body_util::BodyExt as _;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(part_path)
        .map_err(|e| {
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                e.to_string(),
                None,
            )
        })?;
    file.seek(SeekFrom::Start(
        u64::try_from(current_len.max(0)).unwrap_or(0),
    ))
    .map_err(|e| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            e.to_string(),
            None,
        )
    })?;

    let mut written = 0i64;
    while let Some(frame_res) = body.frame().await {
        let frame = frame_res.map_err(|e| {
            error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("Stream error: {e}"),
                None,
            )
        })?;
        if let Some(chunk) = frame.data_ref() {
            let chunk_len = i64::try_from(chunk.len()).unwrap_or(i64::MAX);
            if current_len
                .saturating_add(written)
                .saturating_add(chunk_len)
                > max_allowed_total
            {
                drop(file);
                let _ = fs::remove_file(part_path);
                return Err(error_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    too_large_msg,
                    None,
                ));
            }
            file.write_all(chunk).map_err(|e| {
                error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    e.to_string(),
                    None,
                )
            })?;
            written += chunk_len;
        }
    }
    file.sync_all().map_err(|e| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            e.to_string(),
            None,
        )
    })?;
    let total = file
        .metadata()
        .map(|m| i64::try_from(m.len()).unwrap_or(current_len + written))
        .unwrap_or(current_len + written);
    Ok(total)
}

fn error_response(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
    retry_after_sec: Option<i32>,
) -> Response {
    let body = BridgeErrorResponseDto {
        error: BridgeErrorDetailDto {
            code: code.to_string(),
            message: message.into(),
            retry_after_sec,
        },
    };
    let mut resp = (status, Json(body)).into_response();
    if let Some(sec) = retry_after_sec
        && sec > 0
        && let Ok(val) = HeaderValue::from_str(&sec.to_string())
    {
        resp.headers_mut().insert("Retry-After", val);
    }
    resp
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        other => other,
    }
}

/// Detect local LAN IPv4 addresses suitable for displaying in the QR pairing URI.
#[must_use]
pub fn detect_lan_ipv4() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    if socket.connect("8.8.8.8:80").is_ok()
        && let Ok(addr) = socket.local_addr()
        && let IpAddr::V4(v4) = addr.ip()
        && !v4.is_loopback()
    {
        return Some(v4.to_string());
    }
    None
}
