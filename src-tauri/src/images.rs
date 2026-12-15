use base64::Engine;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_IMAGE_HISTORY: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageHistoryMeta {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    pub model_id: String,
    pub size: String,
    pub steps: u32,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub lora_repo: Option<String>,
    pub created_at: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageHistoryEntry {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    pub model_id: String,
    pub size: String,
    pub steps: u32,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub lora_repo: Option<String>,
    pub created_at: String,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveImageRequest {
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    pub model_id: String,
    pub size: String,
    pub steps: u32,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub lora_repo: Option<String>,
    pub data_url: String,
}

pub struct ImageStore {
    index_path: PathBuf,
    images_dir: PathBuf,
    items: Vec<ImageHistoryMeta>,
}

impl ImageStore {
    pub fn default_paths() -> (PathBuf, PathBuf) {
        let base = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("colab-dashboard");
        (base.join("images_history.json"), base.join("images"))
    }

    pub fn load() -> Self {
        let (index_path, images_dir) = Self::default_paths();
        Self::load_from_paths(index_path, images_dir)
    }

    pub fn load_from_paths(index_path: PathBuf, images_dir: PathBuf) -> Self {
        let items = match std::fs::read_to_string(&index_path) {
            Ok(raw) => match serde_json::from_str::<Vec<ImageHistoryMeta>>(&raw) {
                Ok(v) => v,
                Err(e) => {
                    crate::config::quarantine_corrupt_json(
                        &index_path,
                        &format!("images_history.json parse error: {e}"),
                    );
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        Self {
            index_path,
            images_dir,
            items,
        }
    }

    fn persist(&self) -> Result<(), String> {
        persist_atomic(&self.index_path, &self.items)
    }

    pub fn list(&self) -> Vec<ImageHistoryEntry> {
        let mut out = Vec::with_capacity(self.items.len());
        for meta in &self.items {
            let file_path = self.images_dir.join(&meta.file_name);
            let Ok(bytes) = std::fs::read(&file_path) else {
                continue;
            };
            let mime = if meta.file_name.ends_with(".svg") {
                "image/svg+xml"
            } else if meta.file_name.ends_with(".jpg") || meta.file_name.ends_with(".jpeg") {
                "image/jpeg"
            } else if meta.file_name.ends_with(".webp") {
                "image/webp"
            } else {
                "image/png"
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            out.push(ImageHistoryEntry {
                id: meta.id.clone(),
                prompt: meta.prompt.clone(),
                negative_prompt: meta.negative_prompt.clone(),
                model_id: meta.model_id.clone(),
                size: meta.size.clone(),
                steps: meta.steps,
                seed: meta.seed,
                lora_repo: meta.lora_repo.clone(),
                created_at: meta.created_at.clone(),
                data_url: format!("data:{mime};base64,{b64}"),
            });
        }
        out
    }

    pub fn save(&mut self, req: SaveImageRequest) -> Result<ImageHistoryEntry, String> {
        let id = Uuid::new_v4().to_string();
        let (ext, bytes) = decode_data_url(&req.data_url)?;

        std::fs::create_dir_all(&self.images_dir)
            .map_err(|e| format!("failed to create images dir: {e}"))?;
        let file_name = format!("{id}.{ext}");
        let file_path = self.images_dir.join(&file_name);
        std::fs::write(&file_path, &bytes)
            .map_err(|e| format!("failed to write image file: {e}"))?;

        let created_at = Utc::now().to_rfc3339();
        let meta = ImageHistoryMeta {
            id: id.clone(),
            prompt: req.prompt.clone(),
            negative_prompt: req.negative_prompt.clone(),
            model_id: req.model_id.clone(),
            size: req.size.clone(),
            steps: req.steps,
            seed: req.seed,
            lora_repo: req.lora_repo.clone(),
            created_at: created_at.clone(),
            file_name,
        };
        self.items.insert(0, meta);

        while self.items.len() > MAX_IMAGE_HISTORY {
            if let Some(evicted) = self.items.pop() {
                let _ = std::fs::remove_file(self.images_dir.join(&evicted.file_name));
            }
        }
        self.persist()?;

        Ok(ImageHistoryEntry {
            id,
            prompt: req.prompt,
            negative_prompt: req.negative_prompt,
            model_id: req.model_id,
            size: req.size,
            steps: req.steps,
            seed: req.seed,
            lora_repo: req.lora_repo,
            created_at,
            data_url: req.data_url,
        })
    }

    pub fn delete(&mut self, image_id: &str) -> Result<Vec<ImageHistoryEntry>, String> {
        if let Some(pos) = self.items.iter().position(|item| item.id == image_id) {
            let removed = self.items.remove(pos);
            let _ = std::fs::remove_file(self.images_dir.join(&removed.file_name));
            self.persist()?;
        }
        Ok(self.list())
    }

    pub fn clear(&mut self) -> Result<(), String> {
        for item in self.items.drain(..) {
            let _ = std::fs::remove_file(self.images_dir.join(&item.file_name));
        }
        self.persist()
    }
}

fn decode_data_url(data_url: &str) -> Result<(&'static str, Vec<u8>), String> {
    let trimmed = data_url.trim();
    if let Some((header, payload)) = trimmed.split_once(";base64,") {
        let lower = header.to_ascii_lowercase();
        let ext = if lower.contains("svg") {
            "svg"
        } else if lower.contains("jpeg") || lower.contains("jpg") {
            "jpg"
        } else if lower.contains("webp") {
            "webp"
        } else {
            "png"
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .map_err(|e| format!("invalid base64 image data: {e}"))?;
        Ok((ext, bytes))
    } else {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(trimmed)
            .map_err(|e| format!("invalid raw base64 image data: {e}"))?;
        Ok(("png", bytes))
    }
}

fn persist_atomic(path: &Path, items: &[ImageHistoryMeta]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(items)
        .map_err(|e| format!("failed to serialize image history: {e}"))?;
    crate::config::write_file_atomic(path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_store_crud_and_persistence() {
        let dir = std::env::temp_dir().join(format!("colab_dash_imgs_{}", Uuid::new_v4()));
        let idx = dir.join("images_history.json");
        let img_dir = dir.join("images");

        let mut store = ImageStore::load_from_paths(idx.clone(), img_dir.clone());
        assert!(store.list().is_empty());

        let sample_png_b64 =
            base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\ntest");
        let saved = store
            .save(SaveImageRequest {
                prompt: "cyberpunk skyline".to_string(),
                negative_prompt: Some("blurry".to_string()),
                model_id: "krea-2-turbo-standard".to_string(),
                size: "1024x1024".to_string(),
                steps: 8,
                seed: Some(42),
                lora_repo: None,
                data_url: format!("data:image/png;base64,{sample_png_b64}"),
            })
            .expect("save image");

        let reloaded = ImageStore::load_from_paths(idx.clone(), img_dir.clone());
        let listed = reloaded.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);
        assert_eq!(listed[0].prompt, "cyberpunk skyline");
        assert!(listed[0].data_url.starts_with("data:image/png;base64,"));

        let after_del = store.delete(&saved.id).expect("delete");
        assert!(after_del.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_paths_quarantines_corrupt_images_json() {
        let dir = std::env::temp_dir().join(format!("cd-imgs-corrupt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let idx = dir.join("images_history.json");
        std::fs::write(&idx, "{bad json").unwrap();

        let store = ImageStore::load_from_paths(idx.clone(), dir.join("images"));
        assert!(store.list().is_empty());
        let quarantined = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .count();
        assert_eq!(quarantined, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
