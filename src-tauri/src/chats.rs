use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageRecord {
    pub id: String,
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
    pub timestamp: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatThread {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub messages: Vec<ChatMessageRecord>,
}

pub struct ChatStore {
    path: PathBuf,
    threads: Vec<ChatThread>,
}

impl ChatStore {
    pub fn default_path() -> PathBuf {
        // Unit tests build many AppStates; keep them away from the user's real chat history.
        #[cfg(test)]
        let base =
            std::env::temp_dir().join(format!("colab-dashboard-test-{}", std::process::id()));
        #[cfg(not(test))]
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("colab-dashboard").join("chats.json")
    }

    pub fn load() -> Self {
        Self::load_from_path(Self::default_path())
    }

    pub fn load_from_path(path: PathBuf) -> Self {
        let threads = match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Vec<ChatThread>>(&raw) {
                Ok(v) => v,
                Err(e) => {
                    crate::config::quarantine_corrupt_json(
                        &path,
                        &format!("chats.json parse error: {e}"),
                    );
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        Self { path, threads }
    }

    fn persist(&self) -> Result<(), String> {
        persist_atomic(&self.path, &self.threads)
    }

    pub fn list(&self) -> Vec<ChatThread> {
        let mut out = self.threads.clone();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        out
    }

    pub fn create(
        &mut self,
        title: Option<String>,
        model_id: Option<String>,
        system_prompt: Option<String>,
    ) -> Result<ChatThread, String> {
        let now = Utc::now().to_rfc3339();
        let clean_title = title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("New Chat")
            .to_string();

        let thread = ChatThread {
            id: Uuid::new_v4().to_string(),
            title: clean_title,
            model_id,
            system_prompt: system_prompt.unwrap_or_default(),
            temperature: None,
            max_tokens: None,
            created_at: now.clone(),
            updated_at: now,
            messages: Vec::new(),
        };
        self.threads.insert(0, thread.clone());
        self.persist()?;
        Ok(thread)
    }

    pub fn save(&mut self, mut chat: ChatThread) -> Result<ChatThread, String> {
        if chat.id.trim().is_empty() {
            chat.id = Uuid::new_v4().to_string();
        }
        chat.updated_at = Utc::now().to_rfc3339();
        if let Some(existing) = self.threads.iter_mut().find(|t| t.id == chat.id) {
            *existing = chat.clone();
        } else {
            if chat.created_at.trim().is_empty() {
                chat.created_at = chat.updated_at.clone();
            }
            self.threads.insert(0, chat.clone());
        }
        self.persist()?;
        Ok(chat)
    }

    pub fn rename(&mut self, chat_id: &str, title: &str) -> Result<ChatThread, String> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err("Chat title cannot be empty.".to_string());
        }
        let updated = {
            let thread = self
                .threads
                .iter_mut()
                .find(|t| t.id == chat_id)
                .ok_or_else(|| format!("Chat `{chat_id}` not found."))?;
            thread.title = trimmed.to_string();
            thread.updated_at = Utc::now().to_rfc3339();
            thread.clone()
        };
        self.persist()?;
        Ok(updated)
    }

    pub fn delete(&mut self, chat_id: &str) -> Result<Vec<ChatThread>, String> {
        self.threads.retain(|t| t.id != chat_id);
        self.persist()?;
        Ok(self.list())
    }
}

fn persist_atomic(path: &Path, threads: &[ChatThread]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(threads)
        .map_err(|e| format!("Failed to serialize chats: {e}"))?;
    crate::config::write_file_atomic(path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_tests_never_resolve_the_real_chats_file() {
        // Every AppState::new() loads the default chat store; under test that must not read
        // (or quarantine-rename, on a parse error) the user's real chats.json.
        let path = ChatStore::default_path();
        if let Some(real) = dirs::config_dir() {
            assert!(!path.starts_with(&real), "{}", path.display());
        }
        assert!(path.starts_with(std::env::temp_dir()), "{}", path.display());
    }

    #[test]
    fn chat_store_crud_and_persistence() {
        let tmp = std::env::temp_dir().join(format!("colab-dash-chats-{}.json", Uuid::new_v4()));
        let mut store = ChatStore::load_from_path(tmp.clone());

        let created = store
            .create(
                Some("Vision Test".to_string()),
                Some("qwen25-vl-7b".to_string()),
                Some("Be concise.".to_string()),
            )
            .unwrap();
        assert_eq!(created.title, "Vision Test");

        let renamed = store.rename(&created.id, "Renamed Thread").unwrap();
        assert_eq!(renamed.title, "Renamed Thread");

        let mut with_msg = renamed.clone();
        with_msg.messages.push(ChatMessageRecord {
            id: "m1".to_string(),
            role: "user".to_string(),
            content: "hello".to_string(),
            reasoning: None,
            images: vec![],
            timestamp: Utc::now().to_rfc3339(),
            error: None,
        });
        store.save(with_msg).unwrap();

        let reloaded = ChatStore::load_from_path(tmp.clone());
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(reloaded.list()[0].messages.len(), 1);

        let remaining = store.delete(&created.id).unwrap();
        assert!(remaining.is_empty());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn chat_thread_generation_params_round_trip_and_legacy_deserialization() {
        let tmp =
            std::env::temp_dir().join(format!("colab-dash-chats-legacy-{}.json", Uuid::new_v4()));
        // Legacy JSON without `temperature` or `max_tokens`
        let legacy_json = r#"[{
            "id": "legacy-1",
            "title": "Legacy Thread",
            "model_id": "qwen25-vl-7b",
            "system_prompt": "Be direct.",
            "created_at": "2026-11-28T00:00:00Z",
            "updated_at": "2026-11-28T00:00:00Z",
            "messages": []
        }]"#;
        std::fs::write(&tmp, legacy_json).unwrap();

        let mut store = ChatStore::load_from_path(tmp.clone());
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].temperature, None);
        assert_eq!(list[0].max_tokens, None);

        let mut updated = list[0].clone();
        updated.temperature = Some(0.35);
        updated.max_tokens = Some(4096);
        store.save(updated).unwrap();

        let reloaded = ChatStore::load_from_path(tmp.clone());
        let saved = &reloaded.list()[0];
        assert!((saved.temperature.unwrap() - 0.35).abs() < 1e-5);
        assert_eq!(saved.max_tokens, Some(4096));

        let created = store.create(None, None, None).unwrap();
        assert_eq!(created.temperature, None);
        assert_eq!(created.max_tokens, None);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_from_path_quarantines_corrupt_chats_json() {
        let dir = std::env::temp_dir().join(format!("cd-chats-corrupt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chats.json");
        std::fs::write(&path, "[{corrupt").unwrap();

        let store = ChatStore::load_from_path(path.clone());
        assert!(store.list().is_empty());
        let quarantined = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .count();
        assert_eq!(quarantined, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_commit_leaves_no_temp_file_behind() {
        let dir = std::env::temp_dir().join(format!("colab-chats-atomic-{}", Uuid::new_v4()));
        // Make the destination a non-empty directory so the final rename must fail.
        let path = dir.join("chats.json");
        std::fs::create_dir_all(path.join("blocker")).unwrap();
        let mut store = ChatStore::load_from_path(path.clone());
        assert!(store.create(None, None, None).is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
