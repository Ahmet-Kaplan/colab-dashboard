//! Shared custom-model path normalization, format validation, and safety checks
//! for Hugging Face repositories and Google Drive model paths.
//!
//! Enforces strict safety rules for user-added models:
//! - No arbitrary executable code (`.py`, `.pyc`, `.sh`, native libraries, etc.).
//! - No unsafe pickle weight formats (`.bin`, `.pt`, `.pth`, `.ckpt`, `.pkl`, etc.).
//! - Service-specific safe formats only:
//!   - `qwen_vl`: `transformers_safetensors` (`config.json` + `*.safetensors`)
//!   - `flux`: `diffusers_safetensors` (`model_index.json` + `*.safetensors`)
//!   - `tts_tr`: `vits_safetensors` (`config.json` + `*.safetensors`) or `piper_onnx` (`*.onnx` + `*.onnx.json`)

use crate::config::{GpuType, ModelSource, ServiceId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const FORMAT_TRANSFORMERS_SAFETENSORS: &str = "transformers_safetensors";
pub const FORMAT_DIFFUSERS_SAFETENSORS: &str = "diffusers_safetensors";
pub const FORMAT_VITS_SAFETENSORS: &str = "vits_safetensors";
pub const FORMAT_PIPER_ONNX: &str = "piper_onnx";

const MYDRIVE_PREFIX: &str = "/content/drive/MyDrive/";
const MYDRIVE_ROOT: &str = "/content/drive/MyDrive";
const MAX_DRIVE_SUBPATH_LEN: usize = 512;

const BLOCKED_CODE_EXTENSIONS: &[&str] = &[
    ".py", ".pyc", ".pyo", ".pyw", ".sh", ".bash", ".bat", ".cmd", ".ps1", ".exe", ".dll", ".so",
    ".dylib",
];

const UNSAFE_WEIGHT_EXTENSIONS: &[&str] = &[
    ".bin", ".pt", ".pth", ".ckpt", ".pkl", ".pickle", ".joblib", ".dill", ".mar",
];

const SAFE_HF_EXTENSIONS_TRANSFORMERS_DIFFUSERS: &[&str] = &[
    ".safetensors",
    ".json",
    ".jinja",
    ".txt",
    ".model",
    ".spm",
    ".tiktoken",
    ".vocab",
    ".bpe",
    ".merges",
];

const SAFE_HF_EXTENSIONS_TTS: &[&str] = &[
    ".onnx",
    ".safetensors",
    ".json",
    ".txt",
    ".model",
    ".spm",
    ".vocab",
];

const MAX_SINGLE_GPU_VRAM_GB: f64 = 96.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInspectionResult {
    pub source: ModelSource,
    pub service: ServiceId,
    pub valid: bool,
    pub normalized_ref: String,
    pub drive_path: Option<String>,
    pub detected_format: Option<String>,
    pub architecture: Option<String>,
    pub suggested_name: String,
    pub recommended_gpu: Option<GpuType>,
    pub estimated_vram_gb: f64,
    pub total_size_bytes: Option<u64>,
    pub file_count: u64,
    pub supports_vision: bool,
    pub requires_hf_token: bool,
    pub rejection_code: Option<String>,
    pub rejection_reason: Option<String>,
    pub sample_files: Vec<String>,
}

/// Returns whether `format` is an allowed safe custom-model format for `service`.
pub fn is_valid_format_for_service(service: ServiceId, format: &str) -> bool {
    match service {
        ServiceId::QwenVl => format == FORMAT_TRANSFORMERS_SAFETENSORS,
        ServiceId::Flux => format == FORMAT_DIFFUSERS_SAFETENSORS,
        ServiceId::TtsTr => {
            format == FORMAT_VITS_SAFETENSORS || format == FORMAT_PIPER_ONNX
        }
        ServiceId::Blender => false,
    }
}

fn validate_drive_segments(rel: &str) -> Result<(), String> {
    if rel.len() > MAX_DRIVE_SUBPATH_LEN {
        return Err("Google Drive path is too long.".to_string());
    }
    for segment in rel.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\\')
            || segment.contains(':')
            || segment.contains('\0')
            || segment.chars().any(|c| c.is_control())
        {
            return Err("Google Drive path contains an invalid path segment.".to_string());
        }
    }
    Ok(())
}

/// Normalizes a user-supplied Google Drive model path into `(vm_path, remote_subpath)`.
///
/// Accepts:
/// - `/content/drive/MyDrive/<rel>`
/// - `drive:<rel>`
/// - `<rel>` (relative to MyDrive)
///
/// Rejects empty paths, root MyDrive, paths outside `/content/drive/MyDrive/`, and traversal.
pub fn normalize_drive_model_path(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Google Drive model path is required.".to_string());
    }
    let rel_raw = if let Some(rest) = trimmed.strip_prefix(MYDRIVE_PREFIX) {
        rest
    } else if trimmed == MYDRIVE_ROOT {
        return Err(
            "Google Drive model path must point to a model folder or file inside MyDrive, not the root."
                .to_string(),
        );
    } else if let Some(rest) = trimmed.strip_prefix("drive:") {
        rest
    } else if trimmed.starts_with('/') || trimmed.starts_with('~') {
        return Err(
            "Google Drive model path must stay inside /content/drive/MyDrive/.".to_string(),
        );
    } else {
        trimmed
    };

    let rel = rel_raw.trim().trim_matches('/');
    if rel.is_empty() {
        return Err(
            "Google Drive model path must point to a model folder or file inside MyDrive, not the root."
                .to_string(),
        );
    }
    validate_drive_segments(rel)?;
    Ok((format!("{MYDRIVE_PREFIX}{rel}"), rel.to_string()))
}

/// Normalizes an optional Google Drive browse subpath (empty string means root of MyDrive).
pub fn normalize_drive_browse_subpath(raw: Option<&str>) -> Result<String, String> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(String::new());
    };
    if val == "/" || val == MYDRIVE_ROOT || val == MYDRIVE_PREFIX || val == "drive:" {
        return Ok(String::new());
    }
    let (_vm, rel) = normalize_drive_model_path(val)?;
    Ok(rel)
}

/// Derives a readable default display name from a Hugging Face repo id or Drive subpath.
pub fn suggest_name_from_ref(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches("drive:")
        .trim_start_matches(MYDRIVE_PREFIX)
        .trim_matches('/');
    let last = cleaned.rsplit('/').next().unwrap_or(cleaned);
    let stem = last
        .strip_suffix(".onnx")
        .or_else(|| last.strip_suffix(".safetensors"))
        .unwrap_or(last);
    if stem.is_empty() {
        "Custom Model".to_string()
    } else {
        stem.to_string()
    }
}

/// Estimates recommended single GPU and VRAM GB from total weight bytes (or safe service defaults).
///
/// Returns `None` for the GPU when the estimated VRAM exceeds the largest single Colab GPU (`G4`, 96 GB).
pub fn recommend_gpu_from_bytes(
    service: ServiceId,
    total_bytes: Option<u64>,
) -> (Option<GpuType>, f64) {
    if let Some(bytes) = total_bytes.filter(|&b| b > 0) {
        let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let est = ((gib * 1.25).max(2.0) * 10.0).round() / 10.0;
        let gpu = if est <= 12.0 {
            Some(GpuType::T4)
        } else if est <= 20.0 {
            Some(GpuType::L4)
        } else if est <= 36.0 {
            Some(GpuType::A100)
        } else if est <= 72.0 {
            Some(GpuType::H100)
        } else if est <= MAX_SINGLE_GPU_VRAM_GB {
            Some(GpuType::G4)
        } else {
            None
        };
        return (gpu, est);
    }
    match service {
        ServiceId::QwenVl => (Some(GpuType::L4), 16.0),
        ServiceId::Flux => (Some(GpuType::A100), 24.0),
        ServiceId::TtsTr => (Some(GpuType::T4), 4.0),
        ServiceId::Blender => (Some(GpuType::L4), 8.0),
    }
}

fn has_extension(lower_path: &str, exts: &[&str]) -> bool {
    exts.iter().any(|ext| lower_path.ends_with(ext))
}

/// Returns whether a Hugging Face repo file path is allowed by the positive download allowlist
/// for `service`. Never matches executable code or pickle weight extensions.
pub fn is_allowed_hf_file(service: ServiceId, path: &str) -> bool {
    let lower = path.trim_start_matches('/').to_ascii_lowercase();
    if has_extension(&lower, BLOCKED_CODE_EXTENSIONS)
        || has_extension(&lower, UNSAFE_WEIGHT_EXTENSIONS)
    {
        return false;
    }
    match service {
        ServiceId::QwenVl | ServiceId::Flux => {
            has_extension(&lower, SAFE_HF_EXTENSIONS_TRANSFORMERS_DIFFUSERS)
        }
        ServiceId::TtsTr => has_extension(&lower, SAFE_HF_EXTENSIONS_TTS),
        ServiceId::Blender => false,
    }
}

fn file_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub struct ModelFilesValidationInput<'a> {
    pub service: ServiceId,
    pub source: ModelSource,
    pub normalized_ref: String,
    pub drive_path: Option<String>,
    pub files: &'a [(String, Option<u64>)],
    pub hf_vision_hint: bool,
    pub requires_hf_token: bool,
    pub requires_custom_code: bool,
}

/// Validates inspected files for a Hugging Face repo or Google Drive model path.
pub fn validate_model_files(input: ModelFilesValidationInput<'_>) -> ModelInspectionResult {
    let ModelFilesValidationInput {
        service,
        source,
        normalized_ref,
        drive_path,
        files,
        hf_vision_hint,
        requires_hf_token,
        requires_custom_code,
    } = input;

    let suggested_name = suggest_name_from_ref(&normalized_ref);
    let effective_files: Vec<(String, Option<u64>)> = if source == ModelSource::HuggingFace {
        files
            .iter()
            .filter(|(path, _)| is_allowed_hf_file(service, path))
            .cloned()
            .collect()
    } else {
        files.to_vec()
    };
    let size_source = if source == ModelSource::HuggingFace && !effective_files.is_empty() {
        effective_files.as_slice()
    } else {
        files
    };
    let known_sizes: Vec<u64> = size_source.iter().filter_map(|(_, sz)| *sz).collect();
    let total_size_bytes = if known_sizes.is_empty() {
        None
    } else {
        Some(known_sizes.iter().copied().sum())
    };
    let file_count = size_source.len() as u64;
    let (recommended_gpu, estimated_vram_gb) = recommend_gpu_from_bytes(service, total_size_bytes);

    let make_invalid = |code: &str, reason: String, samples: Vec<String>| ModelInspectionResult {
        source,
        service,
        valid: false,
        normalized_ref: normalized_ref.clone(),
        drive_path: drive_path.clone(),
        detected_format: None,
        architecture: None,
        suggested_name: suggested_name.clone(),
        recommended_gpu,
        estimated_vram_gb,
        total_size_bytes,
        file_count,
        supports_vision: false,
        requires_hf_token,
        rejection_code: Some(code.to_string()),
        rejection_reason: Some(reason),
        sample_files: samples,
    };

    if !service.accepts_custom_models() {
        return make_invalid(
            "unsupported_service",
            crate::config::custom_model_not_allowed_message(service),
            Vec::new(),
        );
    }

    if files.is_empty() {
        return make_invalid(
            "unsupported_format",
            "No model files found at the specified location.".to_string(),
            Vec::new(),
        );
    }

    // 1. Reject models that require mandatory custom remote code (`auto_map` / `custom_pipeline`).
    if requires_custom_code {
        let code_samples: Vec<String> = files
            .iter()
            .filter(|(path, _)| has_extension(&path.to_ascii_lowercase(), BLOCKED_CODE_EXTENSIONS))
            .map(|(path, _)| path.clone())
            .take(4)
            .collect();
        return make_invalid(
            "arbitrary_code_blocked",
            "This model requires custom remote code (auto_map or custom_pipeline), which is blocked for custom models."
                .to_string(),
            code_samples,
        );
    }

    // 2. For Google Drive models, block any executable code file anywhere in the directory because
    //    Drive folders are mounted directly without a positive-allowlist download filter.
    if source == ModelSource::GoogleDrive {
        if let Some((bad_code, _)) = files
            .iter()
            .find(|(path, _)| has_extension(&path.to_ascii_lowercase(), BLOCKED_CODE_EXTENSIONS))
        {
            return make_invalid(
                "arbitrary_code_blocked",
                format!("Arbitrary code file `{bad_code}` is not allowed for custom models."),
                vec![bad_code.clone()],
            );
        }
    }

    let unsafe_weights: Vec<String> = files
        .iter()
        .filter(|(path, _)| has_extension(&path.to_ascii_lowercase(), UNSAFE_WEIGHT_EXTENSIONS))
        .map(|(path, _)| path.clone())
        .collect();

    // For Google Drive models, reject any folder/file that includes unsafe pickle weights.
    if source == ModelSource::GoogleDrive && !unsafe_weights.is_empty() {
        return make_invalid(
            "unsafe_weights_blocked",
            format!(
                "Unsafe weight file `{}` is not allowed; use safetensors or ONNX weights.",
                unsafe_weights[0]
            ),
            unsafe_weights.into_iter().take(4).collect(),
        );
    }

    let lower_set: HashSet<String> = effective_files
        .iter()
        .map(|(path, _)| path.trim_start_matches('/').to_ascii_lowercase())
        .collect();

    let has_top_config = lower_set.contains("config.json");
    let has_model_index = lower_set.contains("model_index.json");
    let safetensor_files: Vec<String> = effective_files
        .iter()
        .filter(|(path, _)| path.to_ascii_lowercase().ends_with(".safetensors"))
        .map(|(path, _)| path.clone())
        .collect();

    let mut sample_files: Vec<String> = Vec::new();
    let mut detected_format: Option<&'static str> = None;
    let mut supports_vision = false;

    match service {
        ServiceId::QwenVl => {
            if has_top_config && !safetensor_files.is_empty() {
                detected_format = Some(FORMAT_TRANSFORMERS_SAFETENSORS);
                supports_vision = hf_vision_hint
                    || lower_set.contains("preprocessor_config.json")
                    || lower_set.contains("video_preprocessor_config.json");
                sample_files.push("config.json".to_string());
                sample_files.extend(safetensor_files.iter().take(5).cloned());
            }
        }
        ServiceId::Flux => {
            if has_model_index && !safetensor_files.is_empty() {
                detected_format = Some(FORMAT_DIFFUSERS_SAFETENSORS);
                sample_files.push("model_index.json".to_string());
                sample_files.extend(safetensor_files.iter().take(5).cloned());
            }
        }
        ServiceId::TtsTr => {
            let onnx_pairs: Vec<(String, String)> = effective_files
                .iter()
                .filter_map(|(path, _)| {
                    let norm = path.trim_start_matches('/');
                    let lower = norm.to_ascii_lowercase();
                    if !lower.ends_with(".onnx") {
                        return None;
                    }
                    let expected_cfg = format!("{lower}.json");
                    if lower_set.contains(&expected_cfg) {
                        Some((norm.to_string(), format!("{norm}.json")))
                    } else {
                        None
                    }
                })
                .collect();

            if !onnx_pairs.is_empty() {
                detected_format = Some(FORMAT_PIPER_ONNX);
                for (onnx, cfg) in onnx_pairs.into_iter().take(3) {
                    sample_files.push(onnx);
                    sample_files.push(cfg);
                }
            } else if has_top_config && !safetensor_files.is_empty() {
                detected_format = Some(FORMAT_VITS_SAFETENSORS);
                sample_files.push("config.json".to_string());
                sample_files.extend(safetensor_files.iter().take(5).cloned());
            }
        }
        ServiceId::Blender => {}
    }

    if let Some(fmt) = detected_format {
        return ModelInspectionResult {
            source,
            service,
            valid: true,
            normalized_ref,
            drive_path,
            detected_format: Some(fmt.to_string()),
            architecture: None,
            suggested_name,
            recommended_gpu,
            estimated_vram_gb,
            total_size_bytes,
            file_count,
            supports_vision,
            requires_hf_token,
            rejection_code: None,
            rejection_reason: None,
            sample_files,
        };
    }

    // No safe supported format matched. If unsafe weights were present (e.g. pickle-only HF repo),
    // report the specific unsafe-weights rejection code.
    if !unsafe_weights.is_empty() {
        return make_invalid(
            "unsafe_weights_blocked",
            format!(
                "Only unsafe pickle weights (e.g. `{}`) were found; safetensors or ONNX weights are required.",
                file_basename(&unsafe_weights[0])
            ),
            unsafe_weights.into_iter().take(4).collect(),
        );
    }

    let expected_msg = match service {
        ServiceId::QwenVl => {
            "Chat models require a Transformers directory with config.json and .safetensors weights."
        }
        ServiceId::Flux => {
            "Image models require a Diffusers directory with model_index.json and .safetensors weights."
        }
        ServiceId::TtsTr => {
            "TTS models require either a VITS Transformers directory (config.json + .safetensors) or Piper ONNX files (.onnx + .onnx.json)."
        }
        ServiceId::Blender => "Custom models are not supported for Blender.",
    };

    make_invalid(
        "unsupported_format",
        expected_msg.to_string(),
        files.iter().map(|(p, _)| p.clone()).take(5).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_drive_model_path_handles_all_valid_forms_and_rejects_traversal() {
        assert_eq!(
            normalize_drive_model_path("/content/drive/MyDrive/models/my-qwen/").unwrap(),
            (
                "/content/drive/MyDrive/models/my-qwen".to_string(),
                "models/my-qwen".to_string()
            )
        );
        assert_eq!(
            normalize_drive_model_path("drive:voices/tr-voice.onnx").unwrap(),
            (
                "/content/drive/MyDrive/voices/tr-voice.onnx".to_string(),
                "voices/tr-voice.onnx".to_string()
            )
        );
        assert_eq!(
            normalize_drive_model_path("models/flux-custom").unwrap(),
            (
                "/content/drive/MyDrive/models/flux-custom".to_string(),
                "models/flux-custom".to_string()
            )
        );

        for bad in [
            "",
            "/",
            "/content/drive/MyDrive",
            "/content/drive/MyDrive/",
            "/etc/passwd",
            "models/../secret",
            "models/./bad",
            "models\\win",
            "drive:",
            "~/models",
        ] {
            assert!(normalize_drive_model_path(bad).is_err(), "expected err for {bad:?}");
        }
    }

    #[test]
    fn validate_model_files_blocks_mandatory_code_and_retains_drive_protections() {
        // Mandatory custom code on HF -> blocked
        let with_py = vec![
            ("config.json".to_string(), Some(1024)),
            ("model.safetensors".to_string(), Some(4_000_000_000)),
            ("modeling_custom.py".to_string(), Some(2048)),
        ];
        let res = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::QwenVl,
            source: ModelSource::HuggingFace,
            normalized_ref: "org/custom-code".to_string(),
            drive_path: None,
            files: &with_py,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: true,
        });
        assert!(!res.valid);
        assert_eq!(res.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        // Accompanying helper scripts on HF with native safe weights -> allowed, excluded from allowlist
        let deepseek_files = vec![
            ("config.json".to_string(), Some(2048)),
            ("tokenizer.json".to_string(), Some(4_000_000)),
            ("chat_template.jinja".to_string(), Some(4096)),
            ("model-00001-of-00100.safetensors".to_string(), Some(510_000_000_000)),
            ("encoding/encoding.py".to_string(), Some(12_000)),
            ("inference/run.sh".to_string(), Some(1024)),
        ];
        let res_hf = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::QwenVl,
            source: ModelSource::HuggingFace,
            normalized_ref: "example/DeepSeek-V4.1-Flash-1017".to_string(),
            drive_path: None,
            files: &deepseek_files,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(res_hf.valid);
        assert_eq!(res_hf.detected_format.as_deref(), Some(FORMAT_TRANSFORMERS_SAFETENSORS));
        assert_eq!(res_hf.rejection_code, None);
        assert_eq!(res_hf.recommended_gpu, None);
        assert!(res_hf.estimated_vram_gb > 96.0);
        assert_eq!(res_hf.file_count, 4);

        // Same accompanying scripts on Google Drive -> STILL blocked (Drive protections retained)
        let res_drive_code = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::QwenVl,
            source: ModelSource::GoogleDrive,
            normalized_ref: "drive:models/deepseek-with-scripts".to_string(),
            drive_path: Some("/content/drive/MyDrive/models/deepseek-with-scripts".to_string()),
            files: &deepseek_files,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(!res_drive_code.valid);
        assert_eq!(res_drive_code.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        let drive_pickle = vec![
            ("config.json".to_string(), Some(1024)),
            ("pytorch_model.bin".to_string(), Some(2_000_000_000)),
            ("model.safetensors".to_string(), Some(2_000_000_000)),
        ];
        let res_drive = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::QwenVl,
            source: ModelSource::GoogleDrive,
            normalized_ref: "drive:models/bad".to_string(),
            drive_path: Some("/content/drive/MyDrive/models/bad".to_string()),
            files: &drive_pickle,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(!res_drive.valid);
        assert_eq!(res_drive.rejection_code.as_deref(), Some("unsafe_weights_blocked"));
    }

    #[test]
    fn recommend_gpu_from_bytes_covers_all_tiers_and_returns_none_when_oversized() {
        let gib = 1024_u64 * 1024 * 1024;
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, Some(5 * gib)).0, Some(GpuType::T4));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, Some(12 * gib)).0, Some(GpuType::L4));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, Some(25 * gib)).0, Some(GpuType::A100));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, Some(50 * gib)).0, Some(GpuType::H100));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, Some(70 * gib)).0, Some(GpuType::G4));

        // ~510 GB model (e.g. example/DeepSeek-V4.1-Flash-FP8) exceeds G4 (96 GB)
        let (gpu_510, vram_510) = recommend_gpu_from_bytes(ServiceId::QwenVl, Some(510_000_000_000));
        assert_eq!(gpu_510, None);
        assert!(vram_510 > 500.0);

        // Unknown size falls back to service default
        assert_eq!(recommend_gpu_from_bytes(ServiceId::QwenVl, None), (Some(GpuType::L4), 16.0));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::Flux, None), (Some(GpuType::A100), 24.0));
        assert_eq!(recommend_gpu_from_bytes(ServiceId::TtsTr, None), (Some(GpuType::T4), 4.0));
    }

    #[test]
    fn validate_model_files_accepts_safe_formats_per_service() {
        // Chat transformers_safetensors
        let chat = vec![
            ("config.json".to_string(), Some(1024)),
            ("preprocessor_config.json".to_string(), Some(512)),
            ("model-00001-of-00002.safetensors".to_string(), Some(5_000_000_000)),
        ];
        let r_chat = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::QwenVl,
            source: ModelSource::GoogleDrive,
            normalized_ref: "drive:models/qwen-vl".to_string(),
            drive_path: Some("/content/drive/MyDrive/models/qwen-vl".to_string()),
            files: &chat,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(r_chat.valid);
        assert_eq!(r_chat.detected_format.as_deref(), Some(FORMAT_TRANSFORMERS_SAFETENSORS));
        assert!(r_chat.supports_vision);

        // Image diffusers_safetensors
        let img = vec![
            ("model_index.json".to_string(), Some(512)),
            ("transformer/diffusion_pytorch_model.safetensors".to_string(), Some(12_000_000_000)),
        ];
        let r_img = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::Flux,
            source: ModelSource::HuggingFace,
            normalized_ref: "org/flux-custom".to_string(),
            drive_path: None,
            files: &img,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(r_img.valid);
        assert_eq!(r_img.detected_format.as_deref(), Some(FORMAT_DIFFUSERS_SAFETENSORS));

        // TTS piper_onnx
        let piper = vec![
            ("tr_TR-custom.onnx".to_string(), Some(60_000_000)),
            ("tr_TR-custom.onnx.json".to_string(), Some(4096)),
        ];
        let r_piper = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::TtsTr,
            source: ModelSource::GoogleDrive,
            normalized_ref: "drive:voices/tr_TR-custom.onnx".to_string(),
            drive_path: Some("/content/drive/MyDrive/voices/tr_TR-custom.onnx".to_string()),
            files: &piper,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(r_piper.valid);
        assert_eq!(r_piper.detected_format.as_deref(), Some(FORMAT_PIPER_ONNX));

        // TTS vits_safetensors
        let vits = vec![
            ("config.json".to_string(), Some(1024)),
            ("model.safetensors".to_string(), Some(150_000_000)),
        ];
        let r_vits = validate_model_files(ModelFilesValidationInput {
            service: ServiceId::TtsTr,
            source: ModelSource::HuggingFace,
            normalized_ref: "org/vits-tr".to_string(),
            drive_path: None,
            files: &vits,
            hf_vision_hint: false,
            requires_hf_token: false,
            requires_custom_code: false,
        });
        assert!(r_vits.valid);
        assert_eq!(r_vits.detected_format.as_deref(), Some(FORMAT_VITS_SAFETENSORS));
    }
}
