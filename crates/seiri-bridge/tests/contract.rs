//! Ported `seiri-bridge-contract/1.0` HTTPS integration tests (`M7-T02`),
//! mirroring Legacy `Seiri.Bridge.Tests` (`BridgeContractFixtureTests`,
//! `BridgeEndpointsTests`, `BackupEndpointsTests`, and `SchedulingAndMultiDeviceTests`).

use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::{ImageBuffer, ImageFormat, Rgb};
use reqwest::{Client, StatusCode};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use seiri_bridge::backup::FreeBytesProvider;
use seiri_bridge::{
    AckResultsRequestDto, BackupStore, BridgeErrorResponseDto, BridgeHost, BridgeInfoResponseDto,
    BridgeTagFailure, BridgeTagOutput, BridgeTaggerBackend, CachedTagEntry, CertStore,
    CreateJobItemDto, CreateJobOptionsDto, CreateJobRequestDto, CreateJobResponseDto,
    CreateJobSourceDto, JobEngine, JobResultsResponseDto, JobStatusResponseDto, JobStore,
    PairRequestDto, PairResponseDto, PairingService, ResolvedModelInfo, ResolvedTaggerConfig,
    SpoolManager, UploadConflictResponseDto, UploadProgressResponseDto, compute_model_sig,
    compute_proof, job_states,
};
use seiri_core::Settings;
use sha2::{Digest, Sha256};
use x509_parser::certificate::X509Certificate;
use x509_parser::prelude::FromDer;

#[derive(Debug)]
struct SpkiPinVerifier {
    expected_spki_sha256: [u8; 32],
    inner: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for SpkiPinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let (_, cert) = X509Certificate::from_der(end_entity.as_ref()).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        let actual: [u8; 32] = Sha256::digest(cert.public_key().raw).into();
        if actual == self.expected_spki_sha256 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForName,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.inner.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.inner.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner
            .signature_verification_algorithms
            .supported_schemes()
    }
}

struct FakeTaggerBackend {
    models: Mutex<Vec<ResolvedModelInfo>>,
    fail_keys: Mutex<HashSet<String>>,
}

impl FakeTaggerBackend {
    fn new() -> Self {
        Self {
            models: Mutex::new(vec![ResolvedModelInfo {
                id: "wd-eva02-large-tagger-v3".to_string(),
                sha256: "9e768793a1b2c3d4e5f60718293a4b5c6d7e8f90123456789abcdef012345678"
                    .to_string(),
                preprocess: "WdV3".to_string(),
                general_threshold: 0.35,
                character_threshold: 0.85,
            }]),
            fail_keys: Mutex::new(HashSet::new()),
        }
    }
}

impl BridgeTaggerBackend for FakeTaggerBackend {
    fn resolve_current_config(&self) -> ResolvedTaggerConfig {
        let models = self.models.lock().unwrap().clone();
        let sig = compute_model_sig(&models, 32, "UnionMax");
        ResolvedTaggerConfig {
            models,
            model_sig: sig,
            effective_provider: "CPU".to_string(),
            max_tags: 32,
        }
    }

    fn tag_image(
        &self,
        _job_id: &str,
        item_key: &str,
        path: &Path,
    ) -> Result<BridgeTagOutput, BridgeTagFailure> {
        if self.fail_keys.lock().unwrap().contains(item_key) || !path.is_file() {
            return Err(BridgeTagFailure {
                error_code: "decode_failed".to_string(),
                message: "Simulated decode failure".to_string(),
                retryable: false,
            });
        }
        Ok(BridgeTagOutput {
            rating: Some("general".to_string()),
            tags: vec![
                CachedTagEntry {
                    name: "1girl".to_string(),
                    category: "general".to_string(),
                    confidence: 0.96,
                },
                CachedTagEntry {
                    name: "solo".to_string(),
                    category: "general".to_string(),
                    confidence: 0.88,
                },
                CachedTagEntry {
                    name: "hatsune_miku".to_string(),
                    category: "character".to_string(),
                    confidence: 0.91,
                },
            ],
        })
    }
}

struct TestHarness {
    root: PathBuf,
    backup_root: PathBuf,
    settings: Arc<Mutex<Settings>>,
    simulated_free_bytes: Arc<Mutex<u64>>,
    low_disk_warnings: Arc<Mutex<Vec<String>>>,
    cert: Arc<CertStore>,
    store: Arc<JobStore>,
    spool: Arc<SpoolManager>,
    pairing: Arc<PairingService>,
    engine: Arc<JobEngine>,
    host: BridgeHost,
    port: u16,
}

impl TestHarness {
    async fn start(name: &str, backup_enabled: bool) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("seiri-bridge-int-{name}-{nanos}"));
        let bridge_dir = root.join("bridge");
        let spool_dir = bridge_dir.join("spool");
        let backup_root = root.join("PhoneBackup");
        std::fs::create_dir_all(&bridge_dir).unwrap();

        let mut cfg = Settings::default();
        cfg.bridge.enabled = true;
        cfg.bridge.port = 0;
        cfg.bridge.backup_enabled = backup_enabled;
        cfg.bridge.backup_root = backup_root.to_string_lossy().into_owned();
        cfg.bridge.backup_min_free_gb = 5;
        let settings = Arc::new(Mutex::new(cfg));

        let simulated_free = Arc::new(Mutex::new(50u64 * 1024 * 1024 * 1024));
        let free_ref = Arc::clone(&simulated_free);
        let free_provider: FreeBytesProvider = Arc::new(move |_| *free_ref.lock().unwrap());

        let cert = Arc::new(CertStore::load_or_create(&bridge_dir).unwrap());
        let store = Arc::new(JobStore::open(&bridge_dir.join("bridge.db")).unwrap());
        let spool = Arc::new(SpoolManager::new(&spool_dir).unwrap());

        let s_backup = Arc::clone(&settings);
        let backup = Arc::new(
            BackupStore::new(
                Arc::clone(&store),
                Arc::new(move || s_backup.lock().unwrap().bridge.clone()),
            )
            .with_free_bytes_provider(free_provider),
        );
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let w_ref = Arc::clone(&warnings);
        backup.set_low_disk_callback(Arc::new(move |msg| {
            w_ref.lock().unwrap().push(msg);
        }));

        let pairing = Arc::new(PairingService::new(
            Arc::clone(&cert),
            Arc::clone(&store),
            backup_enabled,
        ));
        let backend: Arc<dyn BridgeTaggerBackend> = Arc::new(FakeTaggerBackend::new());
        let s_eng = Arc::clone(&settings);
        let engine = Arc::new(JobEngine::new(
            Arc::clone(&store),
            Arc::clone(&spool),
            backup,
            backend,
            Arc::new(move || s_eng.lock().unwrap().clone()),
        ));
        engine.start(&tokio::runtime::Handle::current()).unwrap();

        let s_host = Arc::clone(&settings);
        let host = BridgeHost::new(
            Arc::clone(&cert),
            Arc::clone(&engine),
            Arc::clone(&pairing),
            Arc::new(move || s_host.lock().unwrap().clone()),
        );
        let port = host.start(Some(0)).await.unwrap();

        Self {
            root,
            backup_root,
            settings,
            simulated_free_bytes: simulated_free,
            low_disk_warnings: warnings,
            cert,
            store,
            spool,
            pairing,
            engine,
            host,
            port,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.port)
    }

    fn pinned_client(&self) -> Client {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = Arc::new(SpkiPinVerifier {
            expected_spki_sha256: *self.cert.spki_sha256(),
            inner: Arc::clone(&provider),
        });
        let tls_config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Client::builder()
            .use_preconfigured_tls(tls_config)
            .build()
            .unwrap()
    }

    async fn pair_phone(&self, client: &Client, name: &str) -> PairResponseDto {
        let win = self.pairing.start_pairing_window();
        let nonce = [42u8; 16];
        let req = PairRequestDto {
            device_name: name.to_string(),
            platform: "android".to_string(),
            app_version: "1.0.0".to_string(),
            client_nonce: BASE64.encode(nonce),
            proof: BASE64.encode(compute_proof(
                &win.code,
                "cli",
                &nonce,
                self.cert.spki_sha256(),
            )),
        };
        let resp = client
            .post(self.url("/v1/pair"))
            .header("X-Seiri-Protocol", "1")
            .json(&req)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.unwrap()
    }

    async fn shutdown(self) {
        self.host.stop().await;
        self.engine.stop().await;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn make_png(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(w, h, |_, _| Rgb(color));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn fixtures_deserialize_cleanly_into_wire_dtos() {
    let info_json = r#"{
      "bridgeId": "7f3a9c12-4b8e-4d1a-9f2b-1c3d4e5f6a7b",
      "name": "AURA-PC",
      "protocol": { "min": 1, "max": 1 },
      "pairingOpen": false,
      "bridgeVersion": "1.0.0",
      "tagger": {
        "ready": true,
        "provider": "DirectML",
        "models": [{ "id": "wd-eva02-large-tagger-v3", "sha256": "abc", "preprocess": "WdV3", "general": 0.35, "character": 0.85 }],
        "modelSig": "wd-eva02-large-tagger-v3@abc:g0.35:c0.85:max128",
        "maxTags": 128
      },
      "limits": { "maxItemsPerJob": 2000, "maxProxyBytes": 5242880, "maxOriginalBytes": 524288000, "tagInputEdge": 448, "uploadChunkBytes": 1048576 },
      "lease": { "busyWith": null },
      "queue": { "pendingJobs": 0 },
      "backup": { "allowed": false }
    }"#;
    let info: BridgeInfoResponseDto = serde_json::from_str(info_json).unwrap();
    assert_eq!(info.protocol.min, 1);
    assert_eq!(info.limits.unwrap().tag_input_edge, 448);

    let results_json = r#"{
      "lastSeq": 415,
      "done": false,
      "results": [
        { "seq": 413, "itemKey": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", "status": "tagged", "sidecar": "rating: general\n1girl\n", "tagCount": 1, "rating": "general", "modelSig": "sig" },
        { "seq": 414, "itemKey": "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef", "status": "failed", "error": "decode_failed", "message": "Could not decode image", "retryable": false }
      ]
    }"#;
    let res: JobResultsResponseDto = serde_json::from_str(results_json).unwrap();
    assert_eq!(res.results.len(), 2);
    assert_eq!(res.results[1].retryable, Some(false));

    let err_json =
        r#"{"error":{"code":"hash_mismatch","message":"bad hash","retryAfterSec":null}}"#;
    let err: BridgeErrorResponseDto = serde_json::from_str(err_json).unwrap();
    assert_eq!(err.error.code, "hash_mismatch");
}

#[tokio::test]
async fn fake_phone_end_to_end_pair_chunked_upload_resume_results_ack_and_dedupe() {
    let h = TestHarness::start("e2e", false).await;
    let client = h.pinned_client();

    // 1. Public /v1/info omits authenticated fields.
    let pub_info: BridgeInfoResponseDto = client
        .get(h.url("/v1/info"))
        .header("X-Seiri-Protocol", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pub_info.tagger.is_none());
    assert!(!pub_info.pairing_open);

    // 2. Pair phone & query authenticated /v1/info.
    let pair = h.pair_phone(&client, "moto g45").await;
    let bearer = format!("Bearer {}.{}", pair.device_id, pair.token);
    let auth_info: BridgeInfoResponseDto = client
        .get(h.url("/v1/info"))
        .header("Authorization", &bearer)
        .header("X-Seiri-Protocol", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(auth_info.tagger.as_ref().unwrap().ready);
    assert_eq!(auth_info.limits.as_ref().unwrap().tag_input_edge, 448);

    // 3. Create job with valid PNG, duplicate key, and invalid traversal key.
    let png = make_png(64, 64, [240, 20, 20]);
    let key = sha256_hex(&png);
    let req = CreateJobRequestDto {
        client_job_id: uuid::Uuid::new_v4().to_string(),
        source: Some(CreateJobSourceDto {
            album_path: Some("Pictures/Test".into()),
            album_name: Some("Test".into()),
        }),
        options: Some(CreateJobOptionsDto {
            profile: "android".into(),
            backup: false,
            policy: "merge".into(),
        }),
        items: vec![
            CreateJobItemDto {
                item_key: key.clone(),
                ext: "png".into(),
                orig_name: "a.png".into(),
                orig_bytes: png.len() as i64,
                proxy_bytes: png.len() as i64,
                width: 64,
                height: 64,
            },
            CreateJobItemDto {
                item_key: key.clone(),
                ext: "png".into(),
                orig_name: "a_dup.png".into(),
                orig_bytes: png.len() as i64,
                proxy_bytes: png.len() as i64,
                width: 64,
                height: 64,
            },
            CreateJobItemDto {
                item_key: "../bad".into(),
                ext: "png".into(),
                orig_name: "evil.png".into(),
                orig_bytes: 10,
                proxy_bytes: 10,
                width: 1,
                height: 1,
            },
        ],
    };

    let c1 = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&req)
        .send()
        .await
        .unwrap();
    assert_eq!(c1.status(), StatusCode::CREATED);
    let created: CreateJobResponseDto = c1.json().await.unwrap();
    assert_eq!(created.items[0].state, "needUpload");
    assert_eq!(created.items[1].state, "needUpload");
    assert_eq!(created.items[2].state, "rejected");

    // Idempotent retry returns 200 with same jobId.
    let c2 = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&req)
        .send()
        .await
        .unwrap();
    assert_eq!(c2.status(), StatusCode::OK);
    let retried: CreateJobResponseDto = c2.json().await.unwrap();
    assert_eq!(retried.job_id, created.job_id);

    // 4. Chunked proxy upload: chunk 1 -> 409 conflict on wrong offset -> HEAD -> chunk 2.
    let split = png.len() / 2;
    let p1: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key}/proxy?offset=0",
            created.job_id
        )))
        .header("Authorization", &bearer)
        .body(png[..split].to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!p1.complete);
    assert_eq!(p1.offset, split as i64);

    let conflict = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key}/proxy?offset=0",
            created.job_id
        )))
        .header("Authorization", &bearer)
        .body(png[split..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let c_body: UploadConflictResponseDto = conflict.json().await.unwrap();
    assert_eq!(c_body.offset, split as i64);

    let head = client
        .head(h.url(&format!("/v1/jobs/{}/items/{key}/proxy", created.job_id)))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        head.headers()
            .get("Upload-Offset")
            .unwrap()
            .to_str()
            .unwrap(),
        split.to_string()
    );

    let p2: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key}/proxy?offset={split}",
            created.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &key)
        .body(png[split..].to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(p2.complete);
    assert_eq!(p2.offset, png.len() as i64);

    // 5. Wait for tagging completion & query GET /v1/jobs/{jobId} + results + ack.
    let status = h.engine.wait_for_job(&created.job_id).await.unwrap();
    assert_eq!(status.state, job_states::COMPLETED);
    assert_eq!(status.counts.tagged, 1);

    let http_status: JobStatusResponseDto = client
        .get(h.url(&format!("/v1/jobs/{}", created.job_id)))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(http_status.state, job_states::COMPLETED);
    assert_eq!(http_status.counts.tagged, 1);

    let results: JobResultsResponseDto = client
        .get(h.url(&format!(
            "/v1/jobs/{}/results?after=0&limit=500",
            created.job_id
        )))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(results.done);
    assert_eq!(results.results.len(), 1);
    assert_eq!(results.results[0].status, "tagged");
    assert!(
        results.results[0]
            .sidecar
            .as_ref()
            .unwrap()
            .contains("rating: general\n")
    );

    let ack = client
        .post(h.url(&format!("/v1/jobs/{}/ack", created.job_id)))
        .header("Authorization", &bearer)
        .json(&AckResultsRequestDto {
            up_to_seq: results.last_seq,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(ack.status(), StatusCode::NO_CONTENT);
    assert!(!h.spool.get_job_directory(&created.job_id).unwrap().exists());

    // 6. Second job hits result cache immediately (`haveResult`).
    let second: CreateJobResponseDto = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: None,
            options: None,
            items: vec![CreateJobItemDto {
                item_key: key,
                ext: "png".into(),
                orig_name: "b.png".into(),
                orig_bytes: png.len() as i64,
                proxy_bytes: png.len() as i64,
                width: 64,
                height: 64,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second.items[0].state, "haveResult");
    assert_eq!(second.state, job_states::COMPLETED);

    h.shutdown().await;
}

#[tokio::test]
async fn security_auth_revocation_rate_limit_hash_isolation_and_cancel() {
    let h = TestHarness::start("sec", false).await;
    let c1 = h.pinned_client();
    let c2 = h.pinned_client();

    // Missing auth -> 401
    let unauth = c1
        .post(h.url("/v1/jobs"))
        .json(&CreateJobRequestDto::default())
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Unsupported protocol -> 400
    let bad_proto = c1
        .get(h.url("/v1/info"))
        .header("X-Seiri-Protocol", "99")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_proto.status(), StatusCode::BAD_REQUEST);

    let p1 = h.pair_phone(&c1, "Phone 1").await;
    let p2 = h.pair_phone(&c2, "Phone 2").await;
    let b1 = format!("Bearer {}.{}", p1.device_id, p1.token);
    let b2 = format!("Bearer {}.{}", p2.device_id, p2.token);

    let png = make_png(32, 32, [0, 200, 0]);
    let key_png = sha256_hex(&png);
    let bad_bytes = b"not-a-png-payload".to_vec();
    let key_bad = sha256_hex(&bad_bytes);

    let created: CreateJobResponseDto = c1
        .post(h.url("/v1/jobs"))
        .header("Authorization", &b1)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: None,
            options: None,
            items: vec![
                CreateJobItemDto {
                    item_key: key_png.clone(),
                    ext: "png".into(),
                    orig_name: "a.png".into(),
                    orig_bytes: png.len() as i64,
                    proxy_bytes: png.len() as i64,
                    width: 32,
                    height: 32,
                },
                CreateJobItemDto {
                    item_key: key_bad.clone(),
                    ext: "png".into(),
                    orig_name: "bad.png".into(),
                    orig_bytes: bad_bytes.len() as i64,
                    proxy_bytes: bad_bytes.len() as i64,
                    width: 32,
                    height: 32,
                },
            ],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Cross-device isolation -> 404
    let cross = c2
        .get(h.url(&format!("/v1/jobs/{}", created.job_id)))
        .header("Authorization", &b2)
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), StatusCode::NOT_FOUND);

    // Wrong SHA-256 -> 400 hash_mismatch
    let wrong_png = make_png(32, 32, [255, 255, 0]);
    if wrong_png.len() == png.len() {
        let mismatch = c1
            .put(h.url(&format!(
                "/v1/jobs/{}/items/{key_png}/proxy?offset=0",
                created.job_id
            )))
            .header("Authorization", &b1)
            .body(wrong_png)
            .send()
            .await
            .unwrap();
        assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);
        let err: BridgeErrorResponseDto = mismatch.json().await.unwrap();
        assert_eq!(err.error.code, "hash_mismatch");
    }

    // Non-PNG/JPEG -> 400 unsupported_type
    let bad_type = c1
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key_bad}/proxy?offset=0",
            created.job_id
        )))
        .header("Authorization", &b1)
        .body(bad_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_type.status(), StatusCode::BAD_REQUEST);
    let err: BridgeErrorResponseDto = bad_type.json().await.unwrap();
    assert_eq!(err.error.code, "unsupported_type");

    // Cancel & Delete job
    assert_eq!(
        c1.post(h.url(&format!("/v1/jobs/{}/cancel", created.job_id)))
            .header("Authorization", &b1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c1.delete(h.url(&format!("/v1/jobs/{}", created.job_id)))
            .header("Authorization", &b1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    // Self-unpair -> subsequent call gets 401 device_revoked
    assert_eq!(
        c2.delete(h.url("/v1/devices/me"))
            .header("Authorization", &b2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    let after_revoke = c2
        .get(h.url("/v1/info"))
        .header("Authorization", &b2)
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
    let rev_err: BridgeErrorResponseDto = after_revoke.json().await.unwrap();
    assert_eq!(rev_err.error.code, "device_revoked");

    // 10 auth failures trigger 429 rate limit
    let mut last_status = StatusCode::OK;
    for _ in 0..10 {
        last_status = c1
            .get(h.url("/v1/info"))
            .header("Authorization", "Bearer fake.invalid")
            .send()
            .await
            .unwrap()
            .status();
    }
    assert_eq!(last_status, StatusCode::TOO_MANY_REQUESTS);

    h.shutdown().await;
}

#[tokio::test]
async fn backup_gates_resume_dedupe_collision_disk_full_and_large_original() {
    let h = TestHarness::start("backup", true).await;
    let client = h.pinned_client();
    let pair = h.pair_phone(&client, "MyPhone").await;
    let bearer = format!("Bearer {}.{}", pair.device_id, pair.token);

    let proxy1 = make_png(64, 64, [20, 40, 240]);
    let key1 = sha256_hex(&proxy1);
    let orig1 = make_png(160, 120, [20, 40, 240]);
    let orig1_sha = sha256_hex(&orig1);

    let job1: CreateJobResponseDto = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: Some(CreateJobSourceDto {
                album_path: Some("Pictures/Reddit".into()),
                album_name: Some("Reddit".into()),
            }),
            options: Some(CreateJobOptionsDto {
                profile: "android".into(),
                backup: true,
                policy: "merge".into(),
            }),
            items: vec![CreateJobItemDto {
                item_key: key1.clone(),
                ext: "png".into(),
                orig_name: "IMG_0001.png".into(),
                orig_bytes: orig1.len() as i64,
                proxy_bytes: proxy1.len() as i64,
                width: 64,
                height: 64,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Disable per-device backup -> 403 backup_unavailable
    h.store
        .set_device_flags(&pair.device_id, false, false)
        .unwrap();
    let denied = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset=0",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .body(orig1.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let err: BridgeErrorResponseDto = denied.json().await.unwrap();
    assert_eq!(err.error.code, "backup_unavailable");

    // Disable global backup while per-device allowed -> still 403 backup_unavailable
    h.store
        .set_device_flags(&pair.device_id, true, false)
        .unwrap();
    h.settings.lock().unwrap().bridge.backup_enabled = false;
    let global_off = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset=0",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .body(orig1.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(global_off.status(), StatusCode::FORBIDDEN);
    h.settings.lock().unwrap().bridge.backup_enabled = true;

    // Re-enable device & global backup, upload proxy, wait for tag completion
    h.store
        .set_device_flags(&pair.device_id, true, false)
        .unwrap();
    client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/proxy?offset=0",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .body(proxy1.clone())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let st = h.engine.wait_for_job(&job1.job_id).await.unwrap();
    assert_eq!(st.state, job_states::COMPLETED);

    // 2-chunk original upload + HEAD + 409 check
    let split = orig1.len() / 2;
    let d1: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset=0",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &orig1_sha)
        .body(orig1[..split].to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!d1.complete);

    let conflict = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset=0",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &orig1_sha)
        .body(orig1[split..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    let d2: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset={split}",
            job1.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &orig1_sha)
        .body(orig1[split..].to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(d2.complete);
    assert_eq!(d2.deduplicated, Some(false));

    let expected_img = h
        .backup_root
        .join("MyPhone")
        .join("Pictures")
        .join("Reddit")
        .join("IMG_0001.png");
    let expected_sidecar = expected_img.with_extension("seiri.json");
    assert_eq!(std::fs::read(&expected_img).unwrap(), orig1);
    let sidecar_text = std::fs::read_to_string(&expected_sidecar).unwrap();
    assert!(sidecar_text.contains("hatsune miku"));
    assert!(!sidecar_text.contains("\"version\""));

    // Deduplicate same SHA in another album without writing a duplicate image
    let job2: CreateJobResponseDto = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: Some(CreateJobSourceDto {
                album_path: Some("Download".into()),
                album_name: Some("Download".into()),
            }),
            options: Some(CreateJobOptionsDto {
                profile: "android".into(),
                backup: true,
                policy: "merge".into(),
            }),
            items: vec![CreateJobItemDto {
                item_key: key1.clone(),
                ext: "png".into(),
                orig_name: "IMG_0001.png".into(),
                orig_bytes: orig1.len() as i64,
                proxy_bytes: proxy1.len() as i64,
                width: 64,
                height: 64,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dedupe: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key1}/original?offset=0",
            job2.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &orig1_sha)
        .body(Vec::<u8>::new())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(dedupe.complete);
    assert_eq!(dedupe.deduplicated, Some(true));
    assert!(
        !h.backup_root
            .join("MyPhone")
            .join("Download")
            .join("IMG_0001.png")
            .exists()
    );
    assert_eq!(h.store.find_backups_by_hash(&orig1_sha).unwrap().len(), 2);

    // Same filename with different hash -> disambiguates to IMG_0001 (2).png
    let orig2 = make_png(200, 150, [20, 220, 40]);
    let proxy2 = make_png(64, 64, [20, 220, 40]);
    let key2 = sha256_hex(&proxy2);
    let job3: CreateJobResponseDto = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: Some(CreateJobSourceDto {
                album_path: Some("Pictures/Reddit".into()),
                album_name: Some("Reddit".into()),
            }),
            options: Some(CreateJobOptionsDto {
                profile: "android".into(),
                backup: true,
                policy: "merge".into(),
            }),
            items: vec![CreateJobItemDto {
                item_key: key2.clone(),
                ext: "png".into(),
                orig_name: "IMG_0001.png".into(),
                orig_bytes: orig2.len() as i64,
                proxy_bytes: proxy2.len() as i64,
                width: 64,
                height: 64,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key2}/proxy?offset=0",
            job3.job_id
        )))
        .header("Authorization", &bearer)
        .body(proxy2)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    h.engine.wait_for_job(&job3.job_id).await.unwrap();
    client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key2}/original?offset=0",
            job3.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &sha256_hex(&orig2))
        .body(orig2)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(
        h.backup_root
            .join("MyPhone")
            .join("Pictures")
            .join("Reddit")
            .join("IMG_0001 (2).png")
            .is_file()
    );

    // >5 MB valid BMP original succeeds; low free disk triggers 507 disk_full + callback
    let mut big_bmp = vec![0u8; 6 * 1024 * 1024];
    big_bmp[0] = b'B';
    big_bmp[1] = b'M';
    let big_sha = sha256_hex(&big_bmp);
    let proxy3 = make_png(64, 64, [150, 30, 200]);
    let key3 = sha256_hex(&proxy3);
    let job4: CreateJobResponseDto = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: uuid::Uuid::new_v4().to_string(),
            source: Some(CreateJobSourceDto {
                album_path: Some("DCIM/Camera".into()),
                album_name: Some("Camera".into()),
            }),
            options: Some(CreateJobOptionsDto {
                profile: "android".into(),
                backup: true,
                policy: "merge".into(),
            }),
            items: vec![CreateJobItemDto {
                item_key: key3.clone(),
                ext: "bmp".into(),
                orig_name: "big.bmp".into(),
                orig_bytes: big_bmp.len() as i64,
                proxy_bytes: proxy3.len() as i64,
                width: 64,
                height: 64,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Test low-disk 507 first (chunk 0)
    *h.simulated_free_bytes.lock().unwrap() = 2u64 * 1024 * 1024 * 1024;
    let low_resp = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key3}/original?offset=0",
            job4.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &big_sha)
        .body(big_bmp[..1024].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(low_resp.status(), StatusCode::INSUFFICIENT_STORAGE);
    assert!(!h.low_disk_warnings.lock().unwrap().is_empty());

    // Restore free space & upload >5 MB BMP
    *h.simulated_free_bytes.lock().unwrap() = 50u64 * 1024 * 1024 * 1024;
    let big_ok: UploadProgressResponseDto = client
        .put(h.url(&format!(
            "/v1/jobs/{}/items/{key3}/original?offset=0",
            job4.job_id
        )))
        .header("Authorization", &bearer)
        .header("X-Content-SHA256", &big_sha)
        .body(big_bmp)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(big_ok.complete);
    assert!(
        h.backup_root
            .join("MyPhone")
            .join("DCIM")
            .join("Camera")
            .join("big.bmp")
            .is_file()
    );

    h.shutdown().await;
}

#[tokio::test]
async fn open_job_limit_returns_429_while_idempotent_retry_succeeds() {
    let h = TestHarness::start("limit", false).await;
    let client = h.pinned_client();
    let pair = h.pair_phone(&client, "Pixel").await;
    let bearer = format!("Bearer {}.{}", pair.device_id, pair.token);

    let png = make_png(32, 32, [10, 10, 10]);
    let key = sha256_hex(&png);

    let mut first_req = None;
    for idx in 0..3 {
        let req = CreateJobRequestDto {
            client_job_id: format!("job-{idx}"),
            source: None,
            options: None,
            items: vec![CreateJobItemDto {
                item_key: key.clone(),
                ext: "png".into(),
                orig_name: format!("p{idx}.png"),
                orig_bytes: png.len() as i64,
                proxy_bytes: png.len() as i64,
                width: 32,
                height: 32,
            }],
        };
        if first_req.is_none() {
            first_req = Some(req.clone());
        }
        let resp = client
            .post(h.url("/v1/jobs"))
            .header("Authorization", &bearer)
            .json(&req)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    // 4th distinct open job -> 429 too_many_jobs
    let fourth = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&CreateJobRequestDto {
            client_job_id: "job-overflow".into(),
            source: None,
            options: None,
            items: vec![CreateJobItemDto {
                item_key: key,
                ext: "png".into(),
                orig_name: "over.png".into(),
                orig_bytes: png.len() as i64,
                proxy_bytes: png.len() as i64,
                width: 32,
                height: 32,
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(fourth.status(), StatusCode::TOO_MANY_REQUESTS);

    // Idempotent retry of job-0 still succeeds -> 200
    let retry = client
        .post(h.url("/v1/jobs"))
        .header("Authorization", &bearer)
        .json(&first_req.unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(retry.status(), StatusCode::OK);

    h.shutdown().await;
}
