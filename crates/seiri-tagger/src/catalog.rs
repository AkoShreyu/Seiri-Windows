//! Model catalog (`ModelCatalog.cs` parity) & custom ONNX model registration (`M6-T01`).

use std::fs;
use std::path::{Path, PathBuf};

use seiri_core::{CustomModelSetting, MediaKind};
use serde::{Deserialize, Serialize};

use crate::labels::parse_labels_file;
use crate::{TaggerError, model_directory};

pub const MIN_CUSTOM_ONNX_BYTES: u64 = 256 * 1024;
pub const MAX_CUSTOM_ONNX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Functional role of a model in the built-in or custom catalog.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelRole {
    #[default]
    ImageTagger,
    VideoTagger,
    Captioner,
    Transcriber,
    Embedding,
}

/// Exact media kind attached to work items for strict model routing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TagMediaKind {
    #[default]
    Image,
    Gif,
    Video,
}

impl TagMediaKind {
    #[must_use]
    pub fn from_ext_and_kind(ext: &str, kind: MediaKind) -> Self {
        match kind {
            MediaKind::Video => Self::Video,
            MediaKind::Image => {
                if ext.trim_start_matches('.').eq_ignore_ascii_case("gif") {
                    Self::Gif
                } else {
                    Self::Image
                }
            }
        }
    }

    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "gif" {
            return Self::Gif;
        }
        match seiri_media::classify_ext(&ext) {
            Some(MediaKind::Video) => Self::Video,
            _ => Self::Image,
        }
    }
}

/// Capabilities declared by a model entry or runtime selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaTargets {
    pub image: bool,
    pub video: bool,
    pub audio: bool,
}

impl MediaTargets {
    #[must_use]
    pub const fn image_only() -> Self {
        Self {
            image: true,
            video: false,
            audio: false,
        }
    }

    #[must_use]
    pub const fn image_and_video() -> Self {
        Self {
            image: true,
            video: true,
            audio: false,
        }
    }

    #[must_use]
    pub const fn video_audio() -> Self {
        Self {
            image: false,
            video: false,
            audio: true,
        }
    }

    #[must_use]
    pub const fn supports(self, kind: TagMediaKind) -> bool {
        match kind {
            TagMediaKind::Image | TagMediaKind::Gif => self.image,
            TagMediaKind::Video => self.video || self.audio,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreprocessKind {
    #[default]
    WdV3,
    PixaiV09,
    PixaiV10,
    JoyTag448,
    NudeNet320,
    NudeNet640,
    Clip224,
    LlamaMmproj,
    WhisperGgml,
}

impl PreprocessKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WdV3 => "WdV3",
            Self::PixaiV09 => "PixaiV09",
            Self::PixaiV10 => "PixaiV10",
            Self::JoyTag448 => "JoyTag448",
            Self::NudeNet320 => "NudeNet320",
            Self::NudeNet640 => "NudeNet640",
            Self::Clip224 => "Clip224",
            Self::LlamaMmproj => "LlamaMmproj",
            Self::WhisperGgml => "WhisperGgml",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "wdv3" | "wd-v3" | "wd_v3" => Some(Self::WdV3),
            "pixaiv09" | "pixai-v0.9" | "pixai_v09" => Some(Self::PixaiV09),
            "pixaiv10" | "pixai-v1.0" | "pixai_v10" => Some(Self::PixaiV10),
            "joytag448" | "joytag_448" | "joytag-448" | "joytag" => Some(Self::JoyTag448),
            "nudenet320" | "nudenet_320" | "nudenet-320" | "nudenet_320n" => Some(Self::NudeNet320),
            "nudenet640" | "nudenet_640" | "nudenet-640" | "nudenet_640m" => Some(Self::NudeNet640),
            "clip224" | "clip" => Some(Self::Clip224),
            "llamammproj" | "llama-mmproj" | "gguf" => Some(Self::LlamaMmproj),
            "whisperggml" | "whisper-ggml" | "whisper" => Some(Self::WhisperGgml),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_tagger(self) -> bool {
        !matches!(self, Self::Clip224 | Self::LlamaMmproj | Self::WhisperGgml)
    }

    /// Whether this model requires an external label file (`selected_tags.csv`, `config.json`, or `top_tags.txt`).
    #[must_use]
    pub fn requires_label_file(self) -> bool {
        !matches!(
            self,
            Self::Clip224
                | Self::NudeNet320
                | Self::NudeNet640
                | Self::LlamaMmproj
                | Self::WhisperGgml
        )
    }

    #[must_use]
    pub fn is_nudenet(self) -> bool {
        matches!(self, Self::NudeNet320 | Self::NudeNet640)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThresholdPreset {
    #[default]
    ModelDefault,
    MoreAccurate,
    MoreTags,
}

impl ThresholdPreset {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ModelDefault => "Model default",
            Self::MoreAccurate => "More accurate",
            Self::MoreTags => "More tags",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub repo: String,
    pub license: String,
    pub description: String,
    pub role: ModelRole,
    pub targets: MediaTargets,
    pub approx_vram: String,
    pub preprocess: PreprocessKind,
    pub size_bytes: u64,
    pub files: Vec<ModelFile>,
    pub balanced_general: f32,
    pub balanced_character: f32,
    pub precise_general: f32,
    pub precise_character: f32,
    pub recall_general: f32,
    pub recall_character: f32,
}

impl ModelCatalogEntry {
    #[must_use]
    pub fn is_tagger(&self) -> bool {
        matches!(self.role, ModelRole::ImageTagger | ModelRole::VideoTagger)
    }

    #[must_use]
    pub fn is_captioner(&self) -> bool {
        self.role == ModelRole::Captioner
    }

    #[must_use]
    pub fn is_transcriber(&self) -> bool {
        self.role == ModelRole::Transcriber
    }

    #[must_use]
    pub fn supports_media(&self, kind: TagMediaKind) -> bool {
        self.targets.supports(kind)
    }

    #[must_use]
    pub fn is_custom(&self) -> bool {
        self.id.starts_with("custom-")
    }

    #[must_use]
    pub fn thresholds_for_preset(&self, preset: ThresholdPreset) -> (f32, f32) {
        match preset {
            ThresholdPreset::ModelDefault => (self.balanced_general, self.balanced_character),
            ThresholdPreset::MoreAccurate => (self.precise_general, self.precise_character),
            ThresholdPreset::MoreTags => (self.recall_general, self.recall_character),
        }
    }

    #[must_use]
    pub fn to_custom_setting(&self) -> CustomModelSetting {
        let onnx_rel = self
            .files
            .iter()
            .find(|f| f.name.to_ascii_lowercase().ends_with(".onnx"))
            .map(|f| f.name.clone());
        let labels_rel = self
            .files
            .iter()
            .find(|f| {
                let low = f.name.to_ascii_lowercase();
                low.ends_with(".csv") || low.ends_with(".json") || low.ends_with(".txt")
            })
            .map(|f| f.name.clone());
        CustomModelSetting {
            id: self.id.clone(),
            display_name: self.display_name.clone(),
            repo: (!self.repo.is_empty()).then(|| self.repo.clone()),
            preprocess: self.preprocess.as_str().to_string(),
            size_bytes: self.size_bytes,
            onnx_rel,
            labels_rel,
        }
    }

    #[must_use]
    pub fn from_custom_setting(custom: &CustomModelSetting) -> Self {
        let mut files = Vec::new();
        files.push(ModelFile {
            name: custom
                .onnx_rel
                .clone()
                .unwrap_or_else(|| "model.onnx".to_string()),
            sha256: None,
            url: None,
        });
        let preprocess = PreprocessKind::parse(&custom.preprocess).unwrap_or_default();
        if let Some(labels) = custom.labels_rel.as_ref() {
            files.push(ModelFile {
                name: labels.clone(),
                sha256: None,
                url: None,
            });
        } else if preprocess.requires_label_file() {
            files.push(ModelFile {
                name: "selected_tags.csv".to_string(),
                sha256: None,
                url: None,
            });
        }
        Self {
            id: custom.id.clone(),
            display_name: if custom.display_name.trim().is_empty() {
                custom.id.clone()
            } else {
                custom.display_name.clone()
            },
            repo: custom.repo.clone().unwrap_or_default(),
            license: "Custom".to_string(),
            description: format!("Custom {} ONNX model.", preprocess.as_str()),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: "~1.5 GB VRAM".to_string(),
            preprocess,
            size_bytes: custom.size_bytes,
            files,
            balanced_general: 0.35,
            balanced_character: 0.85,
            precise_general: 0.50,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.70,
        }
    }
}

/// Canonical built-in model catalog matching Legacy `ModelCatalog.cs` / `model-catalog.json`.
#[must_use]
pub fn built_in_catalog() -> Vec<ModelCatalogEntry> {
    vec![
        ModelCatalogEntry {
            id: "wd-eva02-large-tagger-v3".to_string(),
            display_name: "WD EVA02-Large v3".to_string(),
            repo: "SmilingWolf/wd-eva02-large-tagger-v3".to_string(),
            license: "Apache-2.0".to_string(),
            description: "High-accuracy anime & illustration tagger (~1.26 GB, GPU recommended)."
                .to_string(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: "~2.0 GB VRAM".to_string(),
            preprocess: PreprocessKind::WdV3,
            size_bytes: 1_260_000_000,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(
                        "9e768793060c7939b277ccb382783e8670e8a042d29d77aa736be0c8cc898bfc"
                            .to_string(),
                    ),
                    url: None,
                },
                ModelFile {
                    name: "selected_tags.csv".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.35,
            balanced_character: 0.85,
            precise_general: 0.5296,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.70,
        },
        ModelCatalogEntry {
            id: "wd-swinv2-tagger-v3".to_string(),
            display_name: "WD SwinV2 v3".to_string(),
            repo: "SmilingWolf/wd-swinv2-tagger-v3".to_string(),
            license: "Apache-2.0".to_string(),
            description: "Fast, lightweight default anime tagger (~450 MB, GPU or CPU)."
                .to_string(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: "~1.2 GB VRAM".to_string(),
            preprocess: PreprocessKind::WdV3,
            size_bytes: 467_460_978,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(
                        "e6774bff34d43bd49f75a47db4ef217dce701c9847b546523eb85ff6dbba1db1"
                            .to_string(),
                    ),
                    url: None,
                },
                ModelFile {
                    name: "selected_tags.csv".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.35,
            balanced_character: 0.85,
            precise_general: 0.5296,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.70,
        },
        ModelCatalogEntry {
            id: "pixai-tagger-v0.9".to_string(),
            display_name: "PixAI v0.9".to_string(),
            repo: "deepghs/pixai-tagger-v0.9-onnx".to_string(),
            license: "Apache-2.0".to_string(),
            description: "Modern Danbooru tagger with strong character recognition (~1.27 GB)."
                .to_string(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: "~2.0 GB VRAM".to_string(),
            preprocess: PreprocessKind::PixaiV09,
            size_bytes: 1_271_365_854,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(
                        "a8d479098b5e23f253543c93df42391736abbb77c21c2efd3a513b9cda7b3657"
                            .to_string(),
                    ),
                    url: None,
                },
                ModelFile {
                    name: "selected_tags.csv".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.30,
            balanced_character: 0.75,
            precise_general: 0.50,
            precise_character: 0.90,
            recall_general: 0.20,
            recall_character: 0.60,
        },
        ModelCatalogEntry {
            id: "pixai-tagger-v1.0".to_string(),
            display_name: "PixAI v1.0".to_string(),
            repo: "nocturna/pixai-tagger-v1.0-onnx".to_string(),
            license: "Apache-2.0".to_string(),
            description:
                "High-resolution anime tagger covering 30k+ tags (~982 MB, GPU recommended)."
                    .to_string(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: "~1.8 GB VRAM".to_string(),
            preprocess: PreprocessKind::PixaiV10,
            size_bytes: 982_084_976,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(
                        "b92931bb37dc464697be6e79c963d4cb456dc260936e936a040b0a79845df31c"
                            .to_string(),
                    ),
                    url: None,
                },
                ModelFile {
                    name: "config.json".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.17,
            balanced_character: 0.27,
            precise_general: 0.34,
            precise_character: 0.37,
            recall_general: 0.12,
            recall_character: 0.20,
        },
        ModelCatalogEntry {
            id: "joytag".to_string(),
            display_name: "JoyTag".to_string(),
            repo: "fancyfeast/joytag".to_string(),
            license: "Apache-2.0".to_string(),
            description: "Real photos, video clips & NSFW Danbooru tagger (~366 MB).".to_string(),
            role: ModelRole::VideoTagger,
            targets: MediaTargets::image_and_video(),
            approx_vram: "~1.0 GB VRAM".to_string(),
            preprocess: PreprocessKind::JoyTag448,
            size_bytes: 366_116_154,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(
                        "f85b7130e6e549b5b0822537007b7482e8c4c8e754c8d9a5bee08e27050e1097"
                            .to_string(),
                    ),
                    url: None,
                },
                ModelFile {
                    name: "top_tags.txt".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.40,
            balanced_character: 0.85,
            precise_general: 0.55,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.70,
        },
        ModelCatalogEntry {
            id: "nudenet-v3-320n".to_string(),
            display_name: "NudeNet v3 (320n)".to_string(),
            repo: "zhangsongbo365/nudenet_onnx".to_string(),
            license: "AGPL-3.0 (weights on demand)".to_string(),
            description:
                "Reliable fast explicit/NSFW rating detector for real photos & videos (~12 MB)."
                    .to_string(),
            role: ModelRole::VideoTagger,
            targets: MediaTargets::image_and_video(),
            approx_vram: "~0.3 GB VRAM".to_string(),
            preprocess: PreprocessKind::NudeNet320,
            size_bytes: 12_150_158,
            files: vec![ModelFile {
                name: "320n.onnx".to_string(),
                sha256: Some(
                    "776773dd37d99aa2ffe63bec9f92a835d82f3e40d627ffb47d9c3455aec600aa".to_string(),
                ),
                url: None,
            }],
            balanced_general: 0.25,
            balanced_character: 0.85,
            precise_general: 0.40,
            precise_character: 0.85,
            recall_general: 0.20,
            recall_character: 0.70,
        },
        ModelCatalogEntry {
            id: "nudenet-v3-640m".to_string(),
            display_name: "NudeNet v3 (640m)".to_string(),
            repo: "zhangsongbo365/nudenet_onnx".to_string(),
            license: "AGPL-3.0 (weights on demand)".to_string(),
            description:
                "Higher-accuracy explicit/NSFW rating detector for real photos & videos (~104 MB)."
                    .to_string(),
            role: ModelRole::VideoTagger,
            targets: MediaTargets::image_and_video(),
            approx_vram: "~0.5 GB VRAM".to_string(),
            preprocess: PreprocessKind::NudeNet640,
            size_bytes: 103_538_690,
            files: vec![ModelFile {
                name: "640m.onnx".to_string(),
                sha256: Some(
                    "5fd488c39acfb268efb4a92bce4fbc95967c059bd7ee1c01026fcaf81aec5c9e".to_string(),
                ),
                url: None,
            }],
            balanced_general: 0.25,
            balanced_character: 0.85,
            precise_general: 0.40,
            precise_character: 0.85,
            recall_general: 0.20,
            recall_character: 0.70,
        },
        ModelCatalogEntry {
            id: "toriigate-0.5".to_string(),
            display_name: "ToriiGate-0.5".to_string(),
            repo: "DraconicDragon/ToriiGate-0.5-GGUF".to_string(),
            license: "MIT".to_string(),
            description: "Uncensored anime & illustration captioner (Q4_K_M + mmproj)."
                .to_string(),
            role: ModelRole::Captioner,
            targets: MediaTargets::image_only(),
            approx_vram: "~4.5 GB VRAM".to_string(),
            preprocess: PreprocessKind::LlamaMmproj,
            size_bytes: 3_430_130_976,
            files: vec![
                ModelFile {
                    name: "ToriiGate-0.5-Q4_K_M.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/DraconicDragon/ToriiGate-0.5-GGUF/resolve/main/ToriiGate-0.5-Q4_K_M.gguf?download=true"
                            .to_string(),
                    ),
                },
                ModelFile {
                    name: "ToriiGate-0.5-Q8_0.mmproj.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/DraconicDragon/ToriiGate-0.5-GGUF/resolve/main/ToriiGate-0.5-Q8_0.mmproj.gguf?download=true"
                            .to_string(),
                    ),
                },
            ],
            balanced_general: 0.0,
            balanced_character: 0.0,
            precise_general: 0.0,
            precise_character: 0.0,
            recall_general: 0.0,
            recall_character: 0.0,
        },
        ModelCatalogEntry {
            id: "qwen3-vl-8b-abliterated".to_string(),
            display_name: "Qwen3-VL-8B Abliterated".to_string(),
            repo: "prithivMLmods/Qwen3-VL-8B-Instruct-abliterated-v2-GGUF".to_string(),
            license: "Apache-2.0".to_string(),
            description: "Uncensored general image & video keyframe captioner (Q4_K_M + mmproj)."
                .to_string(),
            role: ModelRole::Captioner,
            targets: MediaTargets::image_and_video(),
            approx_vram: "~6.8 GB VRAM".to_string(),
            preprocess: PreprocessKind::LlamaMmproj,
            size_bytes: 5_780_076_096,
            files: vec![
                ModelFile {
                    name: "Qwen3-VL-8B-Instruct-abliterated-v2.Q4_K_M.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/prithivMLmods/Qwen3-VL-8B-Instruct-abliterated-v2-GGUF/resolve/main/Qwen3-VL-8B-Instruct-abliterated-v2.Q4_K_M.gguf?download=true"
                            .to_string(),
                    ),
                },
                ModelFile {
                    name: "Qwen3-VL-8B-Instruct-abliterated-v2.mmproj-Q8_0.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/prithivMLmods/Qwen3-VL-8B-Instruct-abliterated-v2-GGUF/resolve/main/Qwen3-VL-8B-Instruct-abliterated-v2.mmproj-Q8_0.gguf?download=true"
                            .to_string(),
                    ),
                },
            ],
            balanced_general: 0.0,
            balanced_character: 0.0,
            precise_general: 0.0,
            precise_character: 0.0,
            recall_general: 0.0,
            recall_character: 0.0,
        },
        ModelCatalogEntry {
            id: "joycaption-beta-one".to_string(),
            display_name: "JoyCaption Beta One".to_string(),
            repo: "mradermacher/llama-joycaption-beta-one-hf-llava-GGUF".to_string(),
            license: "Llama 3.1 Community".to_string(),
            description: "Uncensored general image captioner (Q4_K_M + mmproj).".to_string(),
            role: ModelRole::Captioner,
            targets: MediaTargets::image_only(),
            approx_vram: "~6.5 GB VRAM".to_string(),
            preprocess: PreprocessKind::LlamaMmproj,
            size_bytes: 5_513_559_296,
            files: vec![
                ModelFile {
                    name: "llama-joycaption-beta-one-hf-llava.Q4_K_M.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/mradermacher/llama-joycaption-beta-one-hf-llava-GGUF/resolve/main/llama-joycaption-beta-one-hf-llava.Q4_K_M.gguf?download=true"
                            .to_string(),
                    ),
                },
                ModelFile {
                    name: "llama-joycaption-beta-one.mmproj-Q8_0.gguf".to_string(),
                    sha256: None,
                    url: Some(
                        "https://huggingface.co/filvyb/llama-joycaption-beta-one-hf-llava-GGUF/resolve/main/llama-joycaption-beta-one.mmproj-Q8_0.gguf?download=true"
                            .to_string(),
                    ),
                },
            ],
            balanced_general: 0.0,
            balanced_character: 0.0,
            precise_general: 0.0,
            precise_character: 0.0,
            recall_general: 0.0,
            recall_character: 0.0,
        },
        ModelCatalogEntry {
            id: "whisper-large-v3-turbo-q5_0".to_string(),
            display_name: "Whisper large-v3-turbo (Q5_0)".to_string(),
            repo: "ggerganov/whisper.cpp".to_string(),
            license: "MIT".to_string(),
            description: "Multilingual video audio speech transcription via whisper.cpp."
                .to_string(),
            role: ModelRole::Transcriber,
            targets: MediaTargets::video_audio(),
            approx_vram: "~1.2 GB VRAM".to_string(),
            preprocess: PreprocessKind::WhisperGgml,
            size_bytes: 574_041_195,
            files: vec![ModelFile {
                name: "ggml-large-v3-turbo-q5_0.bin".to_string(),
                sha256: None,
                url: Some(
                    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin?download=true"
                        .to_string(),
                ),
            }],
            balanced_general: 0.0,
            balanced_character: 0.0,
            precise_general: 0.0,
            precise_character: 0.0,
            recall_general: 0.0,
            recall_character: 0.0,
        },
        ModelCatalogEntry {
            id: "clip-vit-b32-openai".to_string(),
            display_name: "CLIP ViT-B/32".to_string(),
            repo: "Xenova/clip-vit-base-patch32".to_string(),
            license: "MIT".to_string(),
            description:
                "Visual similarity encoder for Find Similar across photos and anime (~90 MB)."
                    .to_string(),
            role: ModelRole::Embedding,
            targets: MediaTargets::image_and_video(),
            approx_vram: "~0.4 GB RAM".to_string(),
            preprocess: PreprocessKind::Clip224,
            size_bytes: 90_000_000,
            files: vec![ModelFile {
                name: "onnx/vision_model_quantized.onnx".to_string(),
                sha256: None,
                url: None,
            }],
            balanced_general: 0.0,
            balanced_character: 0.0,
            precise_general: 0.0,
            precise_character: 0.0,
            recall_general: 0.0,
            recall_character: 0.0,
        },
    ]
}

/// Merge built-in catalog with user-registered custom models (deduping by lowercase ID).
#[must_use]
pub fn merged_catalog(custom_models: &[CustomModelSetting]) -> Vec<ModelCatalogEntry> {
    let mut out = built_in_catalog();
    for custom in custom_models {
        if custom.id.trim().is_empty() || out.iter().any(|m| m.id.eq_ignore_ascii_case(&custom.id))
        {
            continue;
        }
        out.push(ModelCatalogEntry::from_custom_setting(custom));
    }
    out
}

/// Case-insensitive catalog lookup by model id.
#[must_use]
pub fn find_model<'a>(catalog: &'a [ModelCatalogEntry], id: &str) -> Option<&'a ModelCatalogEntry> {
    catalog.iter().find(|m| m.id.eq_ignore_ascii_case(id))
}

/// True when all declared files for `entry` exist on disk and are non-empty.
#[must_use]
pub fn is_model_installed(models_dir: &Path, entry: &ModelCatalogEntry) -> bool {
    if entry.files.is_empty() {
        return false;
    }
    let dir = model_directory(models_dir, &entry.id);
    if !dir.is_dir() {
        return false;
    }
    entry.files.iter().all(|f| {
        let p = dir.join(&f.name);
        fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

/// Resolve the primary `.onnx` path for an installed model.
#[must_use]
pub fn resolve_model_onnx_path(models_dir: &Path, entry: &ModelCatalogEntry) -> Option<PathBuf> {
    let dir = model_directory(models_dir, &entry.id);
    for file in &entry.files {
        if file.name.to_ascii_lowercase().ends_with(".onnx") {
            let p = dir.join(&file.name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let fallback = dir.join("model.onnx");
    fallback.is_file().then_some(fallback)
}

/// Resolve `(model.gguf, mmproj.gguf)` for an installed multimodal `llama.cpp` captioner.
#[must_use]
pub fn resolve_model_gguf_paths(
    models_dir: &Path,
    entry: &ModelCatalogEntry,
) -> Option<(PathBuf, PathBuf)> {
    let dir = model_directory(models_dir, &entry.id);
    let mut main_gguf = None;
    let mut mmproj_gguf = None;
    for file in &entry.files {
        let low = file.name.to_ascii_lowercase();
        let p = dir.join(&file.name);
        if !p.is_file() {
            continue;
        }
        if low.contains("mmproj") && low.ends_with(".gguf") {
            mmproj_gguf = Some(p);
        } else if low.ends_with(".gguf") {
            main_gguf = Some(p);
        }
    }
    match (main_gguf, mmproj_gguf) {
        (Some(m), Some(mm)) => Some((m, mm)),
        _ => None,
    }
}

/// Resolve the `.bin` GGML weight file for an installed Whisper model.
#[must_use]
pub fn resolve_whisper_model_path(models_dir: &Path, entry: &ModelCatalogEntry) -> Option<PathBuf> {
    let dir = model_directory(models_dir, &entry.id);
    for file in &entry.files {
        if file.name.to_ascii_lowercase().ends_with(".bin") {
            let p = dir.join(&file.name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve the tag label file (`selected_tags.csv` or `config.json`) for an installed tagger.
#[must_use]
pub fn resolve_model_labels_path(models_dir: &Path, entry: &ModelCatalogEntry) -> Option<PathBuf> {
    let dir = model_directory(models_dir, &entry.id);
    for file in &entry.files {
        let low = file.name.to_ascii_lowercase();
        if low.ends_with(".csv") || low.ends_with(".json") || low.ends_with(".txt") {
            let p = dir.join(&file.name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    for candidate in ["selected_tags.csv", "config.json", "top_tags.txt"] {
        let p = dir.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Parse an `owner/repo` string or HuggingFace repo URL into canonical `owner/repo`.
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when the repo slug is malformed or contains traversal segments.
pub fn parse_hf_repo(raw: &str) -> Result<String, TaggerError> {
    let mut s = raw.trim();
    for prefix in ["https://huggingface.co/", "http://huggingface.co/"] {
        if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            s = &s[prefix.len()..];
            break;
        }
    }
    let trimmed = s.trim_matches('/');
    let mut parts = trimmed.split('/').filter(|p| !p.is_empty());
    let org = parts
        .next()
        .ok_or_else(|| TaggerError::InvalidModel("missing HuggingFace organization".to_string()))?;
    let name = parts.next().ok_or_else(|| {
        TaggerError::InvalidModel("missing HuggingFace repository name".to_string())
    })?;

    let valid_seg = |seg: &str| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.contains("..")
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !valid_seg(org) || !valid_seg(name) {
        return Err(TaggerError::InvalidModel(format!(
            "invalid HuggingFace repository '{raw}'"
        )));
    }
    Ok(format!("{org}/{name}"))
}

#[must_use]
pub fn custom_id_from_repo(repo: &str) -> String {
    format!("custom-{}", repo.replace('/', "-").to_ascii_lowercase())
}

#[must_use]
pub fn custom_id_from_file(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("local")
        .to_ascii_lowercase();
    let mut slug = String::with_capacity(stem.len());
    let mut prev_dash = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let clean = slug.trim_matches('-');
    let clean = if clean.is_empty() { "local" } else { clean };
    format!("custom-{clean}")
}

/// Validate and copy a local `.onnx` model (plus optional CSV/JSON tag list) into `models_dir`.
///
/// # Errors
///
/// Returns [`TaggerError`] if files are missing, outside size bounds, or have malformed tag files.
pub fn install_local_custom_model(
    models_dir: &Path,
    display_name: &str,
    preprocess: PreprocessKind,
    onnx_path: &Path,
    labels_path: Option<&Path>,
) -> Result<ModelCatalogEntry, TaggerError> {
    if !onnx_path.is_file() {
        return Err(TaggerError::InvalidModel(format!(
            "ONNX file not found: {}",
            onnx_path.display()
        )));
    }
    let ext_ok = onnx_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("onnx"));
    if !ext_ok {
        return Err(TaggerError::InvalidModel("pick a .onnx file".to_string()));
    }
    let meta = fs::metadata(onnx_path)?;
    if meta.len() < MIN_CUSTOM_ONNX_BYTES {
        return Err(TaggerError::InvalidModel(
            "ONNX file is too small to be a tagger or encoder (<256 KiB)".to_string(),
        ));
    }
    if meta.len() > MAX_CUSTOM_ONNX_BYTES {
        return Err(TaggerError::InvalidModel(
            "ONNX file exceeds 8 GiB limit".to_string(),
        ));
    }

    let labels_rel = if let Some(lp) = labels_path {
        if !lp.is_file() {
            return Err(TaggerError::InvalidModel(format!(
                "tag file not found: {}",
                lp.display()
            )));
        }
        let tags = parse_labels_file(lp)?;
        if tags.is_empty() {
            return Err(TaggerError::InvalidLabels(
                "tag file contains zero tag entries".to_string(),
            ));
        }
        let ext = lp
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        Some(match ext.as_str() {
            "json" => "config.json".to_string(),
            "txt" => "top_tags.txt".to_string(),
            _ => "selected_tags.csv".to_string(),
        })
    } else if preprocess.requires_label_file() {
        return Err(TaggerError::InvalidModel(
            "tagger models require a selected_tags.csv, config.json, or top_tags.txt label file"
                .to_string(),
        ));
    } else {
        None
    };

    let id = custom_id_from_file(onnx_path);
    let dest_dir = model_directory(models_dir, &id);
    fs::create_dir_all(&dest_dir)?;
    fs::copy(onnx_path, dest_dir.join("model.onnx"))?;
    if let (Some(src), Some(rel)) = (labels_path, labels_rel.as_ref()) {
        fs::copy(src, dest_dir.join(rel))?;
    }

    let mut files = vec![ModelFile {
        name: "model.onnx".to_string(),
        sha256: None,
        url: None,
    }];
    if let Some(rel) = labels_rel {
        files.push(ModelFile {
            name: rel,
            sha256: None,
            url: None,
        });
    }
    let title = if display_name.trim().is_empty() {
        onnx_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&id)
            .to_string()
    } else {
        display_name.trim().to_string()
    };

    Ok(ModelCatalogEntry {
        id,
        display_name: title,
        repo: String::new(),
        license: "Custom".to_string(),
        description: format!("Custom local {} ONNX model.", preprocess.as_str()),
        role: ModelRole::ImageTagger,
        targets: MediaTargets::image_only(),
        approx_vram: "~1.5 GB VRAM".to_string(),
        preprocess,
        size_bytes: meta.len(),
        files,
        balanced_general: 0.35,
        balanced_character: 0.85,
        precise_general: 0.50,
        precise_character: 0.85,
        recall_general: 0.25,
        recall_character: 0.70,
    })
}

/// Register a custom HuggingFace ONNX repository (`model.onnx` + optional CSV/JSON tags) without downloading yet.
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when `repo_or_url` is invalid.
pub fn build_custom_hf_entry(
    repo_or_url: &str,
    display_name: Option<&str>,
    preprocess: PreprocessKind,
    use_config_json: bool,
) -> Result<ModelCatalogEntry, TaggerError> {
    let repo = parse_hf_repo(repo_or_url)?;
    let id = custom_id_from_repo(&repo);
    let mut files = vec![ModelFile {
        name: "model.onnx".to_string(),
        sha256: None,
        url: None,
    }];
    if preprocess.requires_label_file() {
        let label_name = if use_config_json {
            "config.json"
        } else if preprocess == PreprocessKind::JoyTag448 {
            "top_tags.txt"
        } else {
            "selected_tags.csv"
        };
        files.push(ModelFile {
            name: label_name.to_string(),
            sha256: None,
            url: None,
        });
    }
    let title = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| repo.clone());
    Ok(ModelCatalogEntry {
        id,
        display_name: title,
        repo,
        license: "Custom".to_string(),
        description: format!("Custom HuggingFace {} ONNX model.", preprocess.as_str()),
        role: ModelRole::ImageTagger,
        targets: MediaTargets::image_only(),
        approx_vram: "~1.5 GB VRAM".to_string(),
        preprocess,
        size_bytes: 0,
        files,
        balanced_general: 0.35,
        balanced_character: 0.85,
        precise_general: 0.50,
        precise_character: 0.85,
        recall_general: 0.25,
        recall_character: 0.70,
    })
}

/// Delete all downloaded files for `model_id` inside `models_dir`.
///
/// # Errors
///
/// Propagates filesystem removal errors.
pub fn delete_model_files(models_dir: &Path, model_id: &str) -> Result<(), TaggerError> {
    let dir = model_directory(models_dir, model_id);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_has_all_models_and_sha256() {
        let cat = built_in_catalog();
        assert_eq!(cat.len(), 12);
        assert_eq!(cat[0].id, "wd-eva02-large-tagger-v3");
        assert_eq!(cat[1].id, "wd-swinv2-tagger-v3");
        assert_eq!(cat[2].id, "pixai-tagger-v0.9");
        assert_eq!(cat[3].id, "pixai-tagger-v1.0");
        assert_eq!(cat[4].id, "joytag");
        assert_eq!(cat[5].id, "nudenet-v3-320n");
        assert_eq!(cat[6].id, "nudenet-v3-640m");
        assert_eq!(cat[7].id, "toriigate-0.5");
        assert_eq!(cat[8].id, "qwen3-vl-8b-abliterated");
        assert_eq!(cat[9].id, "joycaption-beta-one");
        assert_eq!(cat[10].id, "whisper-large-v3-turbo-q5_0");
        assert_eq!(cat[11].id, "clip-vit-b32-openai");
        assert!(cat[0..7].iter().all(|m| m.is_tagger()));
        assert!(cat[0..7].iter().all(|m| m.files[0].sha256.is_some()));
        assert!(cat[7..10].iter().all(|m| m.is_captioner()));
        assert!(cat[10].is_transcriber());
        assert!(!cat[11].is_tagger());

        // Strict media-type capabilities
        assert!(cat[0].supports_media(TagMediaKind::Image));
        assert!(cat[0].supports_media(TagMediaKind::Gif));
        assert!(!cat[0].supports_media(TagMediaKind::Video));
        assert!(cat[4].supports_media(TagMediaKind::Video));
        assert!(!cat[7].supports_media(TagMediaKind::Video));
        assert!(cat[8].supports_media(TagMediaKind::Video));
        assert!(!cat[9].supports_media(TagMediaKind::Video));
        assert!(cat[10].supports_media(TagMediaKind::Video));
        assert!(!cat[10].supports_media(TagMediaKind::Image));
    }

    #[test]
    fn parse_hf_repo_normalizes_urls_and_rejects_traversal() {
        assert_eq!(
            parse_hf_repo("https://huggingface.co/SmilingWolf/wd-swinv2-tagger-v3/tree/main")
                .unwrap(),
            "SmilingWolf/wd-swinv2-tagger-v3"
        );
        assert!(parse_hf_repo("../bad/repo").is_err());
        assert!(parse_hf_repo("only-one-segment").is_err());
    }

    #[test]
    fn custom_local_model_registration_validates_size_and_labels() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("seiri-custom-model-{nanos}"));
        let src_dir = root.join("src");
        let models_dir = root.join("models");
        fs::create_dir_all(&src_dir).unwrap();

        let onnx = src_dir.join("my_tagger_v2.onnx");
        let csv = src_dir.join("tags.csv");
        fs::write(&onnx, vec![0u8; 300 * 1024]).unwrap();
        fs::write(&csv, "tag_id,name,category,count\n1,1girl,0,10\n").unwrap();

        let entry = install_local_custom_model(
            &models_dir,
            "My Custom Tagger",
            PreprocessKind::WdV3,
            &onnx,
            Some(&csv),
        )
        .unwrap();
        assert_eq!(entry.id, "custom-my-tagger-v2");
        assert!(is_model_installed(&models_dir, &entry));
        assert!(resolve_model_onnx_path(&models_dir, &entry).is_some());
        assert!(resolve_model_labels_path(&models_dir, &entry).is_some());

        delete_model_files(&models_dir, &entry.id).unwrap();
        assert!(!is_model_installed(&models_dir, &entry));
        let _ = fs::remove_dir_all(root);
    }
}
