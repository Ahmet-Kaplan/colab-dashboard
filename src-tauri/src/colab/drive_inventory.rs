//! Desktop-only inventory of cache_staging.py repositories. All paths come from
//! a fresh scan of the active account, never from the webview.
use super::{
    drive::DriveCacheSummary,
    drive_api::{snapshot, Drive, Item},
};
use crate::state::AppState;
use futures_util::{stream, StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Mutex;

const STALE: &str = "Drive account or cache changed. Refresh and try again.";
static TRASH_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Serialize)]
pub struct Inventory {
    summary: DriveCacheSummary,
    scope: String,
    repos: Vec<Repo>,
}

#[derive(Serialize)]
struct Repo {
    slug: String,
    repo_id: String,
    bytes: u64,
    status: &'static str,
    files: Vec<File>,
    removable: bool,
}

#[derive(Serialize)]
struct File {
    path: String,
    bytes: u64,
    modified: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    repo_id: String,
    files: Vec<Expected>,
}
#[derive(Deserialize)]
struct Expected {
    rel: String,
    size: u64,
}

fn repo_id(slug: &str) -> Option<String> {
    let name = slug.strip_prefix("models--")?;
    let parts: Vec<_> = name.split("--").collect();
    if parts.len() > 2
        || parts.iter().any(|s| {
            s.is_empty()
                || s.starts_with('.')
                || s.ends_with('.')
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return None;
    }
    Some(parts.join("/"))
}

fn safe_file(path: &str) -> bool {
    !path.chars().any(char::is_control)
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|p| !matches!(p, "" | "." | "..") && p.trim() == p)
}

fn classify(id: &str, files: &[File], manifest: Option<&[u8]>) -> &'static str {
    if files
        .iter()
        .any(|f| f.path.ends_with(".part") || f.path.ends_with(".incomplete"))
    {
        return "partial";
    }
    let Some(raw) = manifest else {
        return "unverified";
    };
    let Ok(m) = serde_json::from_slice::<Manifest>(raw) else {
        return "mismatch";
    };
    if m.repo_id != id || files.is_empty() || m.files.len() != files.len() {
        return "mismatch";
    }
    let mut expected: BTreeMap<_, _> = m.files.into_iter().map(|f| (f.rel, f.size)).collect();
    if files
        .iter()
        .all(|f| safe_file(&f.path) && expected.remove(&f.path) == Some(f.bytes))
    {
        "verified"
    } else {
        "mismatch"
    }
}

type Items = BTreeMap<String, Item>;
fn manifest_path(slug: &str) -> String {
    format!("manifests/{slug}.manifest.json")
}

pub(super) async fn build(
    api: &Drive,
    summary: DriveCacheSummary,
    items: &Items,
    idle: bool,
) -> Result<Inventory, String> {
    use base64::Engine;
    let mut digest = Sha256::new();
    digest.update(api.login.as_bytes());
    digest.update(summary.remote_subpath.as_bytes());
    let mut groups = BTreeMap::<String, Vec<File>>::new();
    for (path, item) in items {
        digest.update(
            serde_json::to_vec(&(
                path,
                &item.id,
                &item.version,
                &item.modified_time,
                item.bytes(),
                item.removable(),
            ))
            .map_err(|e| e.to_string())?,
        );
        if item.folder() {
            continue;
        }
        if let Some((slug, relative)) = path.strip_prefix("hub/").and_then(|p| p.split_once('/')) {
            groups.entry(slug.to_owned()).or_default().push(File {
                path: relative.into(),
                bytes: item.bytes().unwrap_or(0),
                modified: item.modified_time.clone(),
            });
        }
    }
    let jobs = groups.into_iter().filter_map(|(slug, files)| {
        let id = repo_id(&slug)?;
        Some(check_repo(api, items, id, slug, files, idle))
    });
    let repos = stream::iter(jobs)
        .buffered(5)
        .try_collect::<Vec<_>>()
        .await?;
    digest.update(serde_json::to_vec(&repos).map_err(|e| e.to_string())?);
    Ok(Inventory {
        scope: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.finalize()),
        repos,
        summary,
    })
}

async fn check_repo(
    api: &Drive,
    items: &Items,
    id: String,
    slug: String,
    files: Vec<File>,
    idle: bool,
) -> Result<Repo, String> {
    let manifest = items.get(&manifest_path(&slug));
    let raw = match manifest {
        Some(item) => Some(api.manifest(item).await?),
        None => None,
    };
    let status = classify(&id, &files, raw.as_deref());
    let removable = idle
        && status == "verified"
        && manifest.is_some_and(Item::removable)
        && files.iter().all(|f| {
            items
                .get(&format!("hub/{slug}/{}", f.path))
                .is_some_and(Item::removable)
        });
    Ok(Repo {
        slug,
        repo_id: id,
        bytes: files.iter().map(|f| f.bytes).sum(),
        status,
        files,
        removable,
    })
}

async fn read(state: &Arc<AppState>, api: &Drive) -> Result<(Inventory, Items), String> {
    let account = state.active_account_id().await;
    let (summary, items) = snapshot(state, Some(api)).await?;
    let inv = build(
        api,
        summary,
        &items,
        state.active_service_names().await.is_empty(),
    )
    .await?;
    if state.active_account_id().await != account
        || state.config.read().await.drive_cache_path != inv.summary.drive_cache_path
        || !Drive::connect(state)
            .await?
            .is_some_and(|d| d.login == api.login)
    {
        return Err(STALE.into());
    }
    Ok((inv, items))
}

pub async fn inventory(state: &Arc<AppState>) -> Result<Inventory, String> {
    let Some(api) = Drive::connect(state).await? else {
        return Ok(Inventory {
            summary: snapshot(state, None).await?.0,
            scope: String::new(),
            repos: Vec::new(),
        });
    };
    Ok(read(state, &api).await?.0)
}

pub async fn trash(state: &Arc<AppState>, slug: &str, scope: &str) -> Result<(), String> {
    let _guard = TRASH_LOCK.lock().await;
    let api = Drive::connect(state).await?.ok_or(STALE)?;
    let (current, items) = read(state, &api).await?;
    if !state.active_service_names().await.is_empty() {
        return Err(STALE.into());
    }
    trash_selected(&api, &current, &items, slug, scope).await
}

pub(super) async fn trash_selected(
    api: &Drive,
    current: &Inventory,
    items: &Items,
    slug: &str,
    scope: &str,
) -> Result<(), String> {
    if current.scope != scope {
        return Err(STALE.into());
    }
    let repo = current
        .repos
        .iter()
        .find(|r| r.slug == slug && r.removable)
        .ok_or(STALE)?;
    let manifest = items.get(&manifest_path(slug)).ok_or(STALE)?;
    let files = repo
        .files
        .iter()
        .map(|file| items.get(&format!("hub/{slug}/{}", file.path)).ok_or(STALE))
        .collect::<Result<Vec<_>, _>>()?;
    // Limit writes to the exact IDs in the confirmed snapshot. Never trash a parent folder.
    for batch in files.chunks(4) {
        futures_util::future::try_join_all(batch.iter().map(|item| api.trash(item))).await?;
    }
    api.trash(manifest).await
}

#[cfg(test)]
mod tests {
    use super::*;
    const MANIFEST: &[u8] =
        br#"{"repo_id":"org/name","files":[{"rel":"snapshots/a/file x","size":3}]}"#;

    #[test]
    fn only_exact_safe_manifest_matches_are_verified() {
        assert_eq!(repo_id("models--org--name").as_deref(), Some("org/name"));
        for slug in [
            "..",
            "models--../x",
            "datasets--x",
            "models--org--..",
            "models--",
            "models--org--bad:name",
        ] {
            assert!(repo_id(slug).is_none());
        }
        let check = |path: &str, bytes, manifest| {
            classify(
                "org/name",
                &[File {
                    path: path.into(),
                    bytes,
                    modified: None,
                }],
                manifest,
            )
        };
        assert_eq!(check("snapshots/a/file x", 3, Some(MANIFEST)), "verified");
        assert_eq!(check("snapshots/a/file x", 4, Some(MANIFEST)), "mismatch");
        assert_eq!(check("x", 3, Some(MANIFEST)), "mismatch");
        assert_eq!(check("x", 3, Some(b"invalid")), "mismatch");
        assert_eq!(check("x", 3, None), "unverified");
        assert_eq!(check("x.part", 3, None), "partial");
        assert_eq!(check("x.incomplete", 3, Some(MANIFEST)), "partial");
        for path in ["../x", "/x", "a\nb", "a/../b", "a\\b", "x//y"] {
            assert!(!safe_file(path));
        }
    }
}
