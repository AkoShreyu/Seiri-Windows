//! Isolated child worker binary (`M6-T02`, `RSK-004`, `Phase C`).
//!
//! Reads newline-delimited [`WorkerRequest`] JSON from stdin and writes
//! [`WorkerResponse`] JSON to stdout. Runs ONNX Runtime with CUDA (when
//! available) / DirectML (`OnnxDmlSanitizer` `allowzero` rewrite) / CPU fallback
//! on Windows so GPU driver faults cannot crash the gallery UI. Never opens
//! `library.db` and never writes `.seiri.json` sidecars.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

use half::f16;
use ort::environment::Environment;
use ort::ep;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{Tensor, TensorElementType, ValueType};
use seiri_core::{ExecutionProvider, MediaKind};
use seiri_media::{RgbaThumb, classify_ext, decode_thumbnail, extract_video_keyframes};
use seiri_tagger::catalog::{
    MediaTargets, PreprocessKind, built_in_catalog, resolve_model_labels_path,
    resolve_model_onnx_path,
};
use seiri_tagger::dml_sanitizer::try_prepare_dml_model;
use seiri_tagger::labels::{
    ModelTag, TagResult, TagThresholdConfig, apply_sigmoid_in_place, load_model_tags,
    merge_video_frame_results, scores_to_tag_result_with_cap, union_max_tag_results,
};
use seiri_tagger::nudenet::{
    NUDENET_DEFAULT_CONF_THRESHOLD, NUDENET_DEFAULT_IOU_THRESHOLD, decode_nudenet_yolov8,
};
use seiri_tagger::preprocess::{decode_edge_for, preprocess_rgba};
use seiri_tagger::protocol::{
    HelloModelSpec, ReadyModelInfo, WorkerRequest, WorkerResponse, encode_line,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveProvider {
    Cuda,
    DirectMl,
    Cpu,
}

impl ActiveProvider {
    const fn label(self) -> &'static str {
        match self {
            Self::Cuda => "CUDA",
            Self::DirectMl => "DirectML",
            Self::Cpu => "CPU",
        }
    }
}

struct LoadedModel {
    id: String,
    onnx_path: PathBuf,
    preprocess: PreprocessKind,
    thresholds: TagThresholdConfig,
    tags: Vec<ModelTag>,
    session: Session,
    input_name: String,
    output_name: String,
    active_provider: ActiveProvider,
    allow_directml: bool,
    provider_note: Option<String>,
    input_is_f16: bool,
    targets: MediaTargets,
}

impl LoadedModel {
    fn provider_label(&self) -> &'static str {
        self.active_provider.label()
    }

    fn load(
        env: &Environment,
        models_dir: &Path,
        spec: &HelloModelSpec,
        requested: ExecutionProvider,
    ) -> Result<Self, String> {
        let model_dir = seiri_tagger::model_directory(models_dir, &spec.id);
        let entry = built_in_catalog()
            .into_iter()
            .find(|e| e.id.eq_ignore_ascii_case(&spec.id));
        let onnx_path = if let Some(ref e) = entry {
            resolve_model_onnx_path(models_dir, e)
        } else {
            let p = model_dir.join("model.onnx");
            p.is_file().then_some(p)
        }
        .ok_or_else(|| {
            format!(
                "ONNX model file missing for '{}' under {}",
                spec.id,
                model_dir.display()
            )
        })?;

        let tags = if spec.preprocess.requires_label_file() {
            let labels_path = if let Some(ref e) = entry {
                resolve_model_labels_path(models_dir, e)
            } else {
                ["selected_tags.csv", "config.json", "top_tags.txt"]
                    .into_iter()
                    .map(|f| model_dir.join(f))
                    .find(|p| p.is_file())
            }
            .ok_or_else(|| format!("tag label file missing for '{}'", spec.id))?;
            load_model_tags(&labels_path).map_err(|e| format!("failed to load tags: {e}"))?
        } else {
            Vec::new()
        };

        // Quantized CLIP vision towers crash on DirectML in practice; skip DirectML for Clip224.
        let allow_directml = cfg!(windows) && spec.preprocess != PreprocessKind::Clip224;
        let (session, active_provider, provider_note) =
            open_session_with_fallback(env, &onnx_path, requested, allow_directml)?;

        let input_name = session
            .inputs()
            .first()
            .map(|o| o.name().to_string())
            .ok_or_else(|| format!("model '{}' declares no inputs", spec.id))?;
        let input_is_f16 = session.inputs().first().is_some_and(|o| {
            matches!(
                o.dtype(),
                ValueType::Tensor {
                    ty: TensorElementType::Float16,
                    ..
                }
            )
        });
        let output_name = pick_output_name(&session, spec.preprocess)?;

        Ok(Self {
            id: spec.id.clone(),
            onnx_path,
            preprocess: spec.preprocess,
            thresholds: spec.thresholds,
            tags,
            session,
            input_name,
            output_name,
            active_provider,
            allow_directml,
            provider_note,
            input_is_f16,
            targets: spec.targets,
        })
    }

    fn recreate_on_fallback(&mut self, env: &Environment) -> Result<(), String> {
        let next_request = match self.active_provider {
            ActiveProvider::Cuda if self.allow_directml => ExecutionProvider::DirectMl,
            ActiveProvider::Cuda | ActiveProvider::DirectMl => ExecutionProvider::Cpu,
            ActiveProvider::Cpu => ExecutionProvider::Cpu,
        };
        let (session, active_provider, note) =
            open_session_with_fallback(env, &self.onnx_path, next_request, self.allow_directml)?;
        self.session = session;
        self.active_provider = active_provider;
        if note.is_some() {
            self.provider_note = note;
        }
        Ok(())
    }

    fn run_tensor_with_shape(
        &mut self,
        env: &Environment,
        shape: Vec<i64>,
        data: Vec<f32>,
    ) -> Result<(Vec<i64>, Vec<f32>), String> {
        match self.run_once_with_shape(&shape, &data) {
            Ok(out) => Ok(out),
            Err(err) if self.active_provider != ActiveProvider::Cpu => {
                // Runtime GPU inference error: cleanly recreate the session on fallback EP and retry once.
                let from = self.active_provider.label();
                self.recreate_on_fallback(env)?;
                let to = self.active_provider.label();
                log_worker(&format!(
                    "{from} inference failed for '{}', falling back to {to}: {err}",
                    self.id
                ));
                self.run_once_with_shape(&shape, &data)
            }
            Err(err) => Err(err),
        }
    }

    fn run_once_with_shape(
        &mut self,
        shape: &[i64],
        data: &[f32],
    ) -> Result<(Vec<i64>, Vec<f32>), String> {
        let shape_vec = shape.to_vec();
        let input_val = if self.input_is_f16 {
            let f16_data: Vec<f16> = data.iter().copied().map(f16::from_f32).collect();
            Tensor::from_array((shape_vec, f16_data))
                .map_err(|e| format!("create f16 tensor: {e}"))?
                .into_dyn()
        } else {
            Tensor::from_array((shape_vec, data.to_vec()))
                .map_err(|e| format!("create f32 tensor: {e}"))?
                .into_dyn()
        };

        let input_name = self.input_name.clone();
        let output_name = self.output_name.clone();
        let outputs = self
            .session
            .run(vec![(input_name.as_str(), input_val)])
            .map_err(|e| format!("ONNX run '{}': {e}", self.id))?;
        if let Some(out) = outputs.get(&output_name) {
            extract_tensor_with_shape(out, &self.id, &output_name)
        } else if let Some(out) = outputs.values().next() {
            extract_tensor_with_shape(&out, &self.id, &output_name)
        } else {
            Err(format!("model '{}' returned no outputs", self.id))
        }
    }
}

fn extract_tensor_with_shape(
    out: &ort::value::Value,
    model_id: &str,
    output_name: &str,
) -> Result<(Vec<i64>, Vec<f32>), String> {
    if let Ok((shape, slice)) = out.try_extract_tensor::<f32>() {
        return Ok((shape.iter().copied().collect(), slice.to_vec()));
    }
    if let Ok((shape, slice)) = out.try_extract_tensor::<f16>() {
        return Ok((
            shape.iter().copied().collect(),
            slice.iter().map(|v| v.to_f32()).collect(),
        ));
    }
    Err(format!(
        "model '{model_id}' output '{output_name}' is neither float32 nor float16"
    ))
}

fn pick_output_name(session: &Session, preprocess: PreprocessKind) -> Result<String, String> {
    let names: Vec<&str> = session.outputs().iter().map(|o| o.name()).collect();
    if names.is_empty() {
        return Err("model declares no outputs".to_string());
    }
    if preprocess == PreprocessKind::Clip224 {
        for needle in ["embed", "pool", "last_hidden"] {
            if let Some(found) = names
                .iter()
                .find(|n| n.to_ascii_lowercase().contains(needle))
            {
                return Ok((*found).to_string());
            }
        }
        return Ok(names[names.len() - 1].to_string());
    }

    for wanted in ["prediction", "output", "probs"] {
        if let Some(found) = names.iter().find(|n| n.eq_ignore_ascii_case(wanted)) {
            return Ok((*found).to_string());
        }
    }
    if let Some(found) = names
        .iter()
        .find(|n| !n.eq_ignore_ascii_case("embedding") && !n.eq_ignore_ascii_case("logits"))
    {
        return Ok((*found).to_string());
    }
    Ok(names[0].to_string())
}

fn classify_cuda_failure(err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("cudnn")
        || lower.contains("cublas")
        || lower.contains("cudart")
        || lower.contains("specified module could not be found")
        || lower.contains("error 126")
        || lower.contains("cannot open shared object file")
        || lower.contains("cuda")
            && (lower.contains("dll") || lower.contains("library") || lower.contains("loadlibrary"))
    {
        "CUDA runtime DLLs (CUDA 13 / cuDNN 9) were not found; drop them in %LOCALAPPDATA%\\Seiri\\cuda or install CUDA/cuDNN".to_string()
    } else if lower.contains("no cuda") || lower.contains("insufficient driver") {
        "No compatible NVIDIA CUDA device or driver detected".to_string()
    } else {
        format!("CUDA initialization failed ({err})")
    }
}

fn open_session_with_fallback(
    env: &Environment,
    onnx_path: &Path,
    requested: ExecutionProvider,
    allow_directml: bool,
) -> Result<(Session, ActiveProvider, Option<String>), String> {
    let mut notes: Vec<String> = Vec::new();

    if cfg!(windows) && matches!(requested, ExecutionProvider::Auto | ExecutionProvider::Cuda) {
        match try_load_cuda(env, onnx_path) {
            Ok(session) => return Ok((session, ActiveProvider::Cuda, None)),
            Err(cuda_err) => {
                let diag = classify_cuda_failure(&cuda_err);
                log_worker(&format!(
                    "CUDA EP unavailable ({cuda_err}); attempting fallback"
                ));
                if requested == ExecutionProvider::Cuda || !cuda_err.is_empty() {
                    notes.push(diag);
                }
            }
        }
    }

    let want_dml = cfg!(windows)
        && allow_directml
        && matches!(
            requested,
            ExecutionProvider::Auto | ExecutionProvider::Cuda | ExecutionProvider::DirectMl
        );
    if want_dml {
        match build_dml_session(env, onnx_path) {
            Ok(session) => {
                let note = notes
                    .into_iter()
                    .next()
                    .map(|n| format!("{n}; using DirectML"));
                return Ok((session, ActiveProvider::DirectMl, note));
            }
            Err(first_err) => {
                if let Some(dml_onnx) = try_prepare_dml_model(onnx_path) {
                    match build_dml_session(env, &dml_onnx) {
                        Ok(session) => {
                            let note = notes
                                .into_iter()
                                .next()
                                .map(|n| format!("{n}; using DirectML"));
                            return Ok((session, ActiveProvider::DirectMl, note));
                        }
                        Err(san_err) => {
                            log_worker(&format!(
                                "DirectML load failed even after Reshape allowzero sanitization ({san_err}); falling back to CPU"
                            ));
                            notes.push("DirectML initialization failed; using CPU".to_string());
                        }
                    }
                } else {
                    log_worker(&format!(
                        "DirectML load failed ({first_err}); falling back to CPU"
                    ));
                    notes.push("DirectML initialization failed; using CPU".to_string());
                }
            }
        }
    }

    let session = build_cpu_session(env, onnx_path)?;
    let note = if notes.is_empty() {
        None
    } else {
        Some(notes.join("; "))
    };
    Ok((session, ActiveProvider::Cpu, note))
}

#[cfg(windows)]
fn try_load_cuda(env: &Environment, onnx_path: &Path) -> Result<Session, String> {
    // 4 GiB arena cap with SameAsRequested prevents doubling OOM spikes on 8 GB GPUs (RTX 3060 Ti / 3070).
    let cuda_ep = ep::CUDA::default()
        .with_device_id(0)
        .with_memory_limit(4 * 1024 * 1024 * 1024)
        .with_arena_extend_strategy(ep::ArenaExtendStrategy::SameAsRequested)
        .with_conv_algorithm_search(ep::cuda::ConvAlgorithmSearch::Heuristic)
        .with_conv_max_workspace(false)
        .build()
        .error_on_failure();
    Session::builder(env)
        .map_err(|e| format!("Session::builder: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level1)
        .map_err(|e| format!("with_optimization_level: {e}"))?
        .with_execution_providers([cuda_ep])
        .map_err(|e| format!("with_execution_providers CUDA: {e}"))?
        .commit_from_file(onnx_path)
        .map_err(|e| format!("commit_from_file CUDA: {e}"))
}

#[cfg(not(windows))]
fn try_load_cuda(_env: &Environment, _onnx_path: &Path) -> Result<Session, String> {
    Err("CUDA worker bundle is only configured for Windows".to_string())
}

#[cfg(windows)]
fn build_dml_session(env: &Environment, onnx_path: &Path) -> Result<Session, String> {
    Session::builder(env)
        .map_err(|e| format!("Session::builder: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level1)
        .map_err(|e| format!("with_optimization_level: {e}"))?
        .with_memory_pattern(false)
        .map_err(|e| format!("with_memory_pattern: {e}"))?
        .with_intra_threads(1)
        .map_err(|e| format!("with_intra_threads: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| format!("with_inter_threads: {e}"))?
        .with_config_entry("ep.dml.enable_graph_capture", "0")
        .map_err(|e| format!("ep.dml.enable_graph_capture: {e}"))?
        .with_config_entry("ep.dml.enable_dynamic_graph_fusion", "0")
        .map_err(|e| format!("ep.dml.enable_dynamic_graph_fusion: {e}"))?
        .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
        .map_err(|e| format!("with_execution_providers DML: {e}"))?
        .commit_from_file(onnx_path)
        .map_err(|e| format!("commit_from_file DML: {e}"))
}

#[cfg(not(windows))]
fn build_dml_session(_env: &Environment, _onnx_path: &Path) -> Result<Session, String> {
    Err("DirectML is only available on Windows".to_string())
}

fn build_cpu_session(env: &Environment, onnx_path: &Path) -> Result<Session, String> {
    Session::builder(env)
        .map_err(|e| format!("Session::builder: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level1)
        .map_err(|e| format!("with_optimization_level: {e}"))?
        .with_execution_providers([ep::CPU::default().with_arena_allocator(false).build()])
        .map_err(|e| format!("with_execution_providers CPU: {e}"))?
        .commit_from_file(onnx_path)
        .map_err(|e| format!("commit_from_file CPU: {e}"))
}

fn extract_clip_vector(scores: &[f32]) -> Vec<f32> {
    let dim = if scores.len() >= 768 && scores.len().is_multiple_of(768) {
        768
    } else if scores.len() >= 512 && scores.len().is_multiple_of(512) {
        512
    } else {
        scores.len()
    };
    let mut vec = scores[..dim].to_vec();
    let norm_sq: f64 = vec.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    let norm = norm_sq.sqrt();
    if norm >= 1e-8 {
        let scale = (1.0 / norm) as f32;
        for v in &mut vec {
            *v *= scale;
        }
    }
    vec
}

fn send(out: &mut BufWriter<io::StdoutLock<'_>>, resp: &WorkerResponse) {
    if let Ok(line) = encode_line(resp) {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

static WORKER_LOG_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn log_worker(msg: &str) {
    if let Some(dir) = WORKER_LOG_DIR.get() {
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("seiri-tagger-worker.log"))
        {
            let _ = writeln!(f, "[pid:{}] {msg}", std::process::id());
        }
    }
    eprintln!("[seiri-tagger-worker] {msg}");
}

fn decode_frames_for_request(
    path: &Path,
    video_keyframes: u32,
    decode_edge: u32,
) -> Result<Vec<RgbaThumb>, String> {
    if !path.is_file() {
        return Err(format!("media file not found: {}", path.display()));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if classify_ext(ext) == Some(MediaKind::Video) {
        extract_video_keyframes(path, video_keyframes.max(1), decode_edge)
            .map_err(|e| format!("decode video frames: {e}"))
    } else {
        decode_thumbnail(path, decode_edge)
            .map(|frame| vec![frame])
            .map_err(|e| format!("decode image: {e}"))
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "AddDllDirectory/SetDefaultDllDirectories and single-threaded startup PATH update register %LOCALAPPDATA%\\Seiri\\cuda for transitive CUDA/cuDNN sub-DLLs before ort::init()"
)]
fn configure_cuda_dll_search_path() {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::LibraryLoader::{
        AddDllDirectory, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories,
        SetDllDirectoryW,
    };
    use windows::core::PCWSTR;

    let cuda_dir = if let Some(over) = std::env::var_os("SEIRI_DATA_DIR") {
        PathBuf::from(over).join("cuda")
    } else if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local).join("Seiri").join("cuda")
    } else {
        return;
    };
    if !cuda_dir.is_dir() {
        return;
    }

    let to_wide = |p: &Path| -> Vec<u16> {
        let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
        w.push(0);
        w
    };

    let wide_cuda = to_wide(&cuda_dir);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    // SAFETY: called once on main thread before ort::init(). Keeping both AddDllDirectory
    // (with LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) and SetDllDirectoryW/PATH guarantees every
    // LoadLibrary / LoadLibraryEx call resolves transitive cublas/cudnn/nvrtc/nvjitlink DLLs.
    unsafe {
        if SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS).is_ok() {
            if let Some(ref ed) = exe_dir {
                let wide_exe = to_wide(ed);
                let _ = AddDllDirectory(PCWSTR(wide_exe.as_ptr()));
            }
            let _ = AddDllDirectory(PCWSTR(wide_cuda.as_ptr()));
        } else {
            let _ = SetDllDirectoryW(PCWSTR(wide_cuda.as_ptr()));
        }
    }

    if let Some(existing) = std::env::var_os("PATH") {
        let mut combined = std::ffi::OsString::from(cuda_dir.as_os_str());
        combined.push(";");
        combined.push(existing);
        // SAFETY: called once at startup on the single main thread before worker threads or ort::init().
        unsafe {
            std::env::set_var("PATH", combined);
        }
    }
}

#[cfg(not(windows))]
fn configure_cuda_dll_search_path() {}

fn main() {
    configure_cuda_dll_search_path();
    let ort_env = match ort::init().with_name("seiri-tagger-worker").build() {
        Ok(e) => e,
        Err(err) => {
            let stdout = io::stdout();
            let mut out = BufWriter::new(stdout.lock());
            send(
                &mut out,
                &WorkerResponse::Fatal {
                    message: format!("failed to initialize ONNX Runtime environment: {err}"),
                },
            );
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    let mut loaded: Vec<LoadedModel> = Vec::new();
    let mut max_tags = 0usize;
    let mut decode_edge = 448u32;
    let mut video_keyframes = 8u32;
    let mut saw_hello = false;

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: WorkerRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                send(
                    &mut out,
                    &WorkerResponse::Fail {
                        id: String::new(),
                        file_name: String::new(),
                        message: format!("invalid request JSON: {err}"),
                        retryable: false,
                    },
                );
                continue;
            }
        };

        if !saw_hello {
            match req {
                WorkerRequest::Hello {
                    models_dir,
                    log_dir,
                    provider,
                    max_tags: mt,
                    video_keyframes: vk,
                    models,
                } => {
                    if let Some(dir) = log_dir {
                        let _ = WORKER_LOG_DIR.set(dir);
                    }
                    if models.is_empty() {
                        send(
                            &mut out,
                            &WorkerResponse::Fatal {
                                message: "hello must list at least one model".to_string(),
                            },
                        );
                        std::process::exit(1);
                    }
                    max_tags = mt;
                    video_keyframes = vk.clamp(1, 16);
                    loaded.clear();
                    let mut ready_models = Vec::with_capacity(models.len());
                    let mut kinds = Vec::with_capacity(models.len());
                    for spec in &models {
                        kinds.push(spec.preprocess);
                        match LoadedModel::load(&ort_env, &models_dir, spec, provider) {
                            Ok(m) => {
                                ready_models.push(ReadyModelInfo {
                                    id: m.id.clone(),
                                    provider: m.provider_label().to_string(),
                                    note: m.provider_note.clone(),
                                });
                                loaded.push(m);
                            }
                            Err(err) => {
                                send(&mut out, &WorkerResponse::Fatal { message: err });
                                std::process::exit(1);
                            }
                        }
                    }
                    decode_edge = decode_edge_for(&kinds);
                    saw_hello = true;
                    send(
                        &mut out,
                        &WorkerResponse::Ready {
                            pid: std::process::id(),
                            models: ready_models,
                        },
                    );
                }
                _ => {
                    send(
                        &mut out,
                        &WorkerResponse::Fatal {
                            message: "first worker message must be hello".to_string(),
                        },
                    );
                    std::process::exit(1);
                }
            }
            continue;
        }

        match req {
            WorkerRequest::Cancel | WorkerRequest::Bye => break,
            WorkerRequest::Hello { .. } => {
                send(
                    &mut out,
                    &WorkerResponse::Fatal {
                        message: "unexpected duplicate hello".to_string(),
                    },
                );
                break;
            }
            WorkerRequest::Tag {
                id,
                path,
                media_kind,
                min_confidence_override,
                max_tags_override,
            } => {
                let effective_max_tags = max_tags_override.unwrap_or(max_tags);
                let hard_cap = if effective_max_tags == 0 {
                    usize::MAX
                } else {
                    effective_max_tags
                };
                let file_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if !loaded
                    .iter()
                    .any(|m| m.preprocess.is_tagger() && m.targets.supports(media_kind))
                {
                    send(
                        &mut out,
                        &WorkerResponse::Ok {
                            id,
                            file_name,
                            rating: None,
                            tags: Vec::new(),
                        },
                    );
                    continue;
                }
                let frames = match decode_frames_for_request(&path, video_keyframes, decode_edge) {
                    Ok(f) => f,
                    Err(msg) => {
                        send(
                            &mut out,
                            &WorkerResponse::Fail {
                                id,
                                file_name,
                                message: msg,
                                retryable: false,
                            },
                        );
                        continue;
                    }
                };
                send(
                    &mut out,
                    &WorkerResponse::Decoded {
                        id: id.clone(),
                        file_name: file_name.clone(),
                        width: frames[0].width,
                        height: frames[0].height,
                    },
                );

                let mut frame_results: Vec<TagResult> = Vec::with_capacity(frames.len());
                let mut err_out: Option<(String, bool)> = None;
                'frames: for frame in &frames {
                    let mut per_model_results = Vec::new();
                    for model in &mut loaded {
                        if !model.preprocess.is_tagger() || !model.targets.supports(media_kind) {
                            continue;
                        }
                        let (shape, data) = match preprocess_rgba(
                            model.preprocess,
                            &frame.pixels,
                            frame.width,
                            frame.height,
                        ) {
                            Ok(t) => t,
                            Err(e) => {
                                err_out = Some((e.to_string(), false));
                                break 'frames;
                            }
                        };
                        match model.run_tensor_with_shape(&ort_env, shape, data) {
                            Ok((out_shape, mut scores)) => {
                                let res = if model.preprocess.is_nudenet() {
                                    decode_nudenet_yolov8(
                                        &model.id,
                                        &scores,
                                        &out_shape,
                                        NUDENET_DEFAULT_CONF_THRESHOLD,
                                        NUDENET_DEFAULT_IOU_THRESHOLD,
                                    )
                                } else {
                                    if model.preprocess == PreprocessKind::JoyTag448 {
                                        apply_sigmoid_in_place(&mut scores);
                                    }
                                    let eff_thresholds =
                                        if let Some(floor) = min_confidence_override {
                                            let f = floor.clamp(0.01, 0.99);
                                            TagThresholdConfig {
                                                general: f,
                                                character: f,
                                                franchise: f,
                                                artist: f,
                                                meta: f,
                                                max_tags: effective_max_tags,
                                            }
                                        } else {
                                            model.thresholds
                                        };
                                    scores_to_tag_result_with_cap(
                                        &model.id,
                                        &scores,
                                        &model.tags,
                                        eff_thresholds,
                                        hard_cap,
                                    )
                                };
                                per_model_results.push(res);
                            }
                            Err(msg) => {
                                err_out = Some((msg, true));
                                break 'frames;
                            }
                        }
                    }
                    frame_results.push(union_max_tag_results(
                        &per_model_results,
                        effective_max_tags,
                    ));
                }
                if let Some((message, retryable)) = err_out {
                    send(
                        &mut out,
                        &WorkerResponse::Fail {
                            id,
                            file_name,
                            message,
                            retryable,
                        },
                    );
                } else {
                    let merged = merge_video_frame_results(&frame_results, effective_max_tags);
                    send(
                        &mut out,
                        &WorkerResponse::Ok {
                            id,
                            file_name,
                            rating: merged.rating,
                            tags: merged.tags,
                        },
                    );
                }
            }
            WorkerRequest::Embed { id, path, model_id } => {
                let file_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let Some(model) = loaded
                    .iter_mut()
                    .find(|m| m.id.eq_ignore_ascii_case(&model_id))
                else {
                    send(
                        &mut out,
                        &WorkerResponse::Fail {
                            id,
                            file_name,
                            message: format!("embedding model '{model_id}' is not loaded"),
                            retryable: false,
                        },
                    );
                    continue;
                };
                let frames = match decode_frames_for_request(&path, 1, 448) {
                    Ok(f) => f,
                    Err(msg) => {
                        send(
                            &mut out,
                            &WorkerResponse::Fail {
                                id,
                                file_name,
                                message: msg,
                                retryable: false,
                            },
                        );
                        continue;
                    }
                };
                let (shape, data) = match preprocess_rgba(
                    model.preprocess,
                    &frames[0].pixels,
                    frames[0].width,
                    frames[0].height,
                ) {
                    Ok(t) => t,
                    Err(e) => {
                        send(
                            &mut out,
                            &WorkerResponse::Fail {
                                id,
                                file_name,
                                message: e.to_string(),
                                retryable: false,
                            },
                        );
                        continue;
                    }
                };
                match model.run_tensor_with_shape(&ort_env, shape, data) {
                    Ok((_, raw)) => {
                        let vector = extract_clip_vector(&raw);
                        send(
                            &mut out,
                            &WorkerResponse::EmbedOk {
                                id,
                                file_name,
                                model_id: model.id.clone(),
                                vector,
                            },
                        );
                    }
                    Err(msg) => {
                        send(
                            &mut out,
                            &WorkerResponse::Fail {
                                id,
                                file_name,
                                message: msg,
                                retryable: true,
                            },
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_varint(out: &mut Vec<u8>, mut val: u64) {
        while val >= 0x80 {
            out.push(((val as u8) & 0x7F) | 0x80);
            val >>= 7;
        }
        out.push(val as u8);
    }

    fn pb_bytes(fn_num: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint(&mut out, ((fn_num as u64) << 3) | 2);
        write_varint(&mut out, data.len() as u64);
        out.extend_from_slice(data);
        out
    }

    fn pb_varint(fn_num: u32, val: u64) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint(&mut out, (fn_num as u64) << 3);
        write_varint(&mut out, val);
        out
    }

    fn pb_value_info(name: &[u8], dims: &[u64]) -> Vec<u8> {
        let mut shape = Vec::new();
        for &d in dims {
            shape.extend_from_slice(&pb_bytes(1, &pb_varint(1, d)));
        }
        let mut tensor_type = Vec::new();
        tensor_type.extend_from_slice(&pb_varint(1, 1)); // FLOAT
        tensor_type.extend_from_slice(&pb_bytes(2, &shape));
        let mut type_proto = Vec::new();
        type_proto.extend_from_slice(&pb_bytes(1, &tensor_type));
        let mut vi = Vec::new();
        vi.extend_from_slice(&pb_bytes(1, name));
        vi.extend_from_slice(&pb_bytes(2, &type_proto));
        vi
    }

    fn tiny_identity_onnx() -> Vec<u8> {
        let mut node = Vec::new();
        node.extend_from_slice(&pb_bytes(1, b"x"));
        node.extend_from_slice(&pb_bytes(2, b"y"));
        node.extend_from_slice(&pb_bytes(4, b"Identity"));

        let mut graph = Vec::new();
        graph.extend_from_slice(&pb_bytes(1, &node));
        graph.extend_from_slice(&pb_bytes(2, b"tiny"));
        graph.extend_from_slice(&pb_bytes(11, &pb_value_info(b"x", &[1, 4])));
        graph.extend_from_slice(&pb_bytes(12, &pb_value_info(b"y", &[1, 4])));

        let opset = pb_varint(2, 19);

        let mut model = Vec::new();
        model.extend_from_slice(&pb_varint(1, 9));
        model.extend_from_slice(&pb_bytes(8, &opset));
        model.extend_from_slice(&pb_bytes(7, &graph));
        model
    }

    #[test]
    fn real_ort_session_loads_and_runs_with_auto_cuda_dml_or_cpu_fallback() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-ort-smoke-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let onnx = dir.join("tiny.onnx");
        std::fs::write(&onnx, tiny_identity_onnx()).unwrap();

        let env = ort::init().with_name("seiri-ort-test").build().unwrap();
        for requested in [
            ExecutionProvider::Auto,
            ExecutionProvider::Cuda,
            ExecutionProvider::DirectMl,
            ExecutionProvider::Cpu,
        ] {
            let (mut session, active, _note) =
                open_session_with_fallback(&env, &onnx, requested, true).unwrap();
            let info = ReadyModelInfo {
                id: "tiny".to_string(),
                provider: active.label().to_string(),
                note: _note,
            };
            assert!(matches!(
                info.provider.as_str(),
                "CUDA" | "DirectML" | "CPU"
            ));
            if requested == ExecutionProvider::Cpu {
                assert_eq!(active, ActiveProvider::Cpu);
            }
            let tensor = Tensor::from_array((vec![1i64, 4], vec![0.25f32, 0.5, 0.75, 1.0]))
                .unwrap()
                .into_dyn();
            let outputs = session.run(vec![("x", tensor)]).unwrap();
            let val = outputs.get("y").unwrap();
            let (_, slice) = val.try_extract_tensor::<f32>().unwrap();
            assert_eq!(slice, &[0.25f32, 0.5, 0.75, 1.0]);
        }

        // Also confirm L2 normalization on CLIP vector extraction.
        let clip = extract_clip_vector(&[3.0, 4.0]);
        assert!((clip[0] - 0.6).abs() < 1e-5);
        assert!((clip[1] - 0.8).abs() < 1e-5);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cuda_diagnostic_and_worker_ready_response_report_provider() {
        let missing_dll = classify_cuda_failure("LoadLibrary failed: error 126 cudnn64_9.dll");
        assert!(missing_dll.contains("cuDNN 9"));

        let no_gpu = classify_cuda_failure("no CUDA-capable device is detected");
        assert!(no_gpu.contains("NVIDIA CUDA device"));

        let resp = WorkerResponse::Ready {
            pid: 42,
            models: vec![ReadyModelInfo {
                id: "pixai-tagger-v1.0".to_string(),
                provider: "DirectML".to_string(),
                note: Some(missing_dll),
            }],
        };
        let encoded = encode_line(&resp).unwrap();
        let parsed: WorkerResponse = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed, resp);
    }
}
