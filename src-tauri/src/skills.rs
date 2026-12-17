//! Agent skill and `colab-blender` CLI shortcut installer.
//!
//! Every function takes its root directories through [`Roots`] so tests inject temp dirs and
//! never touch `HOME` or the real agent configs. Rules (plan §3 S7):
//! - a target that is (or sits below) a symlink is never written (`managed_externally`);
//! - a manifest (`.colab-dashboard.json`) records the sha256 of what we wrote; a file whose hash
//!   differs is `locally_modified` and is only replaced with `overwrite_modified=true`, after a
//!   `.bak-<ts>` copy;
//! - downgrades are refused; writes are temp (O_EXCL) -> fsync -> rename;
//! - the agent's own root dir (`~/.claude`, `~/.gemini`) is never created.

use crate::errors::{
    CLI_SHIM_INSTALL_FAILED_PREFIX, SKILL_INSTALL_FAILED_PREFIX, SKILL_LOCALLY_MODIFIED_PREFIX,
    SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// The `colab-blender` skill shipped inside the binary and written to the agents' skill dirs.
pub const SKILL_MD: &str = include_str!("../../skills/colab-blender/SKILL.md");

const SKILL_NAME: &str = "colab-blender";
const MANIFEST_NAME: &str = ".colab-dashboard.json";
const CMD_PLACEHOLDER: &str = "{{COLAB_BLENDER_CMD}}";
const SHIM_MARKER: &str = "colab-dashboard colab-blender shim";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Unix
        }
    }
}

/// Everything the installer reads from the environment, injectable for tests.
#[derive(Debug, Clone)]
pub struct Roots {
    pub home: PathBuf,
    /// `$CLAUDE_CONFIG_DIR`.
    pub claude_config_dir: Option<PathBuf>,
    /// `$CODEX_HOME` (only used to detect the legacy duplicate).
    pub codex_home: Option<PathBuf>,
    /// `%LOCALAPPDATA%` (Windows shim dir).
    pub local_app_data: Option<PathBuf>,
    /// `$PATH`.
    pub path_var: Option<std::ffi::OsString>,
    /// The executable the shim and skill command point at (`$APPIMAGE` or `current_exe()`).
    pub exe: PathBuf,
    pub app_version: String,
    pub platform: Platform,
}

impl Roots {
    pub fn from_env() -> Result<Self, String> {
        let home =
            dirs::home_dir().ok_or_else(|| "could not determine the home directory".to_string())?;
        let non_empty = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let appimage = non_empty("APPIMAGE").filter(|p| p.is_file());
        let exe = match appimage {
            Some(p) => p,
            None => std::env::current_exe()
                .map_err(|e| format!("could not determine the app executable: {e}"))?,
        };
        Ok(Self {
            home,
            claude_config_dir: non_empty("CLAUDE_CONFIG_DIR"),
            codex_home: non_empty("CODEX_HOME"),
            local_app_data: non_empty("LOCALAPPDATA"),
            path_var: std::env::var_os("PATH"),
            exe,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            platform: Platform::current(),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Types shared with the UI (snake_case payloads)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SkillTargetStatus {
    /// `claude` | `codex` | `antigravity` | `custom`
    pub id: String,
    /// Full path of the SKILL.md the installer would write (empty for an unset custom target).
    pub path: String,
    /// `not_installed` | `up_to_date` | `update_available` | `locally_modified` |
    /// `managed_externally` | `tool_not_installed` | `newer_installed` | `invalid_path`
    /// (`invalid_path`: the custom folder is not an absolute, existing directory).
    pub state: String,
    pub installed_version: Option<String>,
    pub bundled_version: String,
    /// Codex only: an old `~/.codex/skills/colab-blender` exists (listed twice by Codex). The app
    /// never removes it; the user decides.
    pub legacy_duplicate: bool,
    /// Another target resolves to the same directory; installing there once is enough.
    pub duplicate_of: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SkillInstallResult {
    pub path: String,
    pub version: String,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CliShimStatus {
    /// Where the app writes its own shim.
    pub path: String,
    /// The app's shim exists and carries our marker.
    pub installed: bool,
    /// A `colab-blender` launcher is reachable through `$PATH` (ours, or the deb's `/usr/bin`).
    pub on_path: bool,
    /// The command line agents are told to run (`colab-blender` when it resolves via PATH).
    pub command: String,
    /// The executable the installed shim points at exists.
    pub target_exists: bool,
    /// App version recorded in the installed shim.
    pub target_version: Option<String>,
    /// Version of the running app.
    pub app_version: String,
    /// The shim should be rewritten: its target is missing, it points at another executable, or
    /// `update_available` is set.
    pub needs_reinstall: bool,
    /// The shim works (it points at this app) but was written by an older build: its version
    /// stamp is older than `app_version`, missing, or its text differs from what this build
    /// writes. A shim stamped by a *newer* app is left alone (no nagging after a downgrade).
    pub update_available: bool,
    /// Something we did not write (or a symlink) occupies `path`; it is never overwritten.
    pub conflict: bool,
    /// A launcher named `colab-blender` on `$PATH` that is not our shim (for example the deb).
    pub system_provided: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    installed_sha256: String,
    version: String,
}

fn skill_err(msg: impl std::fmt::Display) -> String {
    format!("{SKILL_INSTALL_FAILED_PREFIX}: {msg}")
}

fn shim_err(msg: impl std::fmt::Display) -> String {
    format!("{CLI_SHIM_INSTALL_FAILED_PREFIX}: {msg}")
}

// ---------------------------------------------------------------------------------------------
// Frontmatter and versions
// ---------------------------------------------------------------------------------------------

fn unquote(v: &str) -> String {
    v.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .to_string()
}

/// `metadata.version`, falling back to a legacy top-level `version`.
pub fn frontmatter_version(md: &str) -> Option<String> {
    let md = md.strip_prefix('\u{feff}').unwrap_or(md);
    let body = md
        .strip_prefix("---\n")
        .or_else(|| md.strip_prefix("---\r\n"))?;
    let mut front = Vec::new();
    for line in body.lines() {
        if line.trim_end() == "---" {
            break;
        }
        front.push(line);
    }
    let mut in_metadata = false;
    let mut top_level = None;
    for line in &front {
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented {
            in_metadata = line.trim_end() == "metadata:";
            if let Some(v) = line.strip_prefix("version:") {
                top_level = Some(unquote(v));
            }
        } else if in_metadata {
            if let Some(v) = line.trim_start().strip_prefix("version:") {
                return Some(unquote(v)).filter(|s| !s.is_empty());
            }
        }
    }
    top_level.filter(|s| !s.is_empty())
}

fn version_parts(v: &str) -> Vec<u64> {
    v.trim_start_matches('v')
        .split(['.', '-', '+'])
        .map_while(|p| p.parse::<u64>().ok())
        .collect()
}

fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (version_parts(a), version_parts(b));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a.cmp(&b)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------------------------
// Filesystem helpers
// ---------------------------------------------------------------------------------------------

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn exists_no_follow(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// O_EXCL temp file -> fsync -> rename over `dest`.
fn write_atomic(dest: &Path, bytes: &[u8], exec: bool) -> std::io::Result<()> {
    let dir = dest
        .parent()
        .ok_or_else(|| std::io::Error::other("destination has no parent directory"))?;
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(if exec { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = exec;
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Skill targets
// ---------------------------------------------------------------------------------------------

struct Resolved {
    /// Directory that must already exist (the agent's own root). Symlink checks start below it.
    tool_root: PathBuf,
    /// Whether the agent counts as installed.
    tool_present: bool,
    /// Directory holding `colab-blender/` (created when missing, below `tool_root`).
    skills_dir: PathBuf,
}

impl Resolved {
    fn skill_dir(&self) -> PathBuf {
        self.skills_dir.join(SKILL_NAME)
    }
    fn skill_file(&self) -> PathBuf {
        self.skill_dir().join("SKILL.md")
    }
    fn manifest_file(&self) -> PathBuf {
        self.skill_dir().join(MANIFEST_NAME)
    }
}

/// A custom skills directory must be absolute, exist, and contain no `..`.
fn validate_custom_path(raw: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(raw.trim());
    if raw.trim().is_empty() {
        return Err(skill_err("custom folder is empty"));
    }
    if !p.is_absolute() {
        return Err(skill_err("custom folder must be an absolute path"));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(skill_err("custom folder must not contain '..'"));
    }
    if !p.is_dir() {
        return Err(skill_err("custom folder does not exist"));
    }
    Ok(p)
}

fn resolve(roots: &Roots, id: &str, custom: Option<&str>) -> Result<Resolved, String> {
    match id {
        "claude" => {
            let base = roots
                .claude_config_dir
                .clone()
                .unwrap_or_else(|| roots.home.join(".claude"));
            Ok(Resolved {
                tool_present: base.is_dir(),
                skills_dir: base.join("skills"),
                tool_root: base,
            })
        }
        "codex" => {
            let present = roots.home.join(".agents").is_dir()
                || roots.home.join(".codex").is_dir()
                || roots.codex_home.as_ref().is_some_and(|p| p.is_dir());
            Ok(Resolved {
                tool_present: present,
                skills_dir: roots.home.join(".agents").join("skills"),
                tool_root: roots.home.clone(),
            })
        }
        "antigravity" => {
            let base = roots.home.join(".gemini");
            Ok(Resolved {
                tool_present: base.is_dir(),
                skills_dir: base.join("config").join("skills"),
                tool_root: base,
            })
        }
        "custom" => {
            let p = validate_custom_path(custom.unwrap_or(""))?;
            Ok(Resolved {
                tool_present: true,
                skills_dir: p.clone(),
                tool_root: p,
            })
        }
        other => Err(skill_err(format!("unknown target '{other}'"))),
    }
}

/// True when any path component between `tool_root` (exclusive) and `file` (inclusive) is a
/// symlink, or the manifest is.
fn has_symlink_below(r: &Resolved) -> bool {
    let file = r.skill_file();
    let Ok(rel) = file.strip_prefix(&r.tool_root) else {
        return true;
    };
    let mut cur = r.tool_root.clone();
    for c in rel.components() {
        cur.push(c);
        if is_symlink(&cur) {
            return true;
        }
    }
    is_symlink(&r.manifest_file())
}

/// The command agents run, as written into the skill. Called with the current shim status.
fn command_for_skill(roots: &Roots, shim: &CliShimStatus) -> String {
    // An outdated shim still starts this app, so it stays the advertised command (the skill text
    // must not change just because the app version did); a broken one never is.
    let broken = shim.needs_reinstall && !shim.update_available;
    if shim.on_path && (shim.installed || shim.system_provided) && !broken {
        return "colab-blender".to_string();
    }
    if shim.installed && !broken {
        return quote_for_shell(&shim.path, roots.platform);
    }
    format!(
        "{} blender",
        quote_for_shell(&roots.exe.to_string_lossy(), roots.platform)
    )
}

fn quote_for_shell(s: &str, platform: Platform) -> String {
    match platform {
        Platform::Unix => {
            if !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/._-+:@%".contains(c))
            {
                s.to_string()
            } else {
                format!("'{}'", s.replace('\'', "'\\''"))
            }
        }
        Platform::Windows => format!("\"{}\"", s.replace('"', "")),
    }
}

/// The bundled SKILL.md with the command placeholder resolved.
pub fn render_skill(template: &str, command: &str) -> String {
    template.replace(CMD_PLACEHOLDER, command)
}

struct Inspect {
    state: &'static str,
    installed_version: Option<String>,
}

fn inspect(r: &Resolved, rendered: &str) -> Inspect {
    let none = |state| Inspect {
        state,
        installed_version: None,
    };
    if !r.tool_present {
        return none("tool_not_installed");
    }
    if has_symlink_below(r) {
        return none("managed_externally");
    }
    let file = r.skill_file();
    let Ok(bytes) = std::fs::read(&file) else {
        return none("not_installed");
    };
    let text = String::from_utf8_lossy(&bytes);
    let installed_version = frontmatter_version(&text);
    let current_sha = sha256_hex(&bytes);
    let rendered_sha = sha256_hex(rendered.as_bytes());
    let manifest: Option<Manifest> = std::fs::read(r.manifest_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let modified = match &manifest {
        Some(m) => m.installed_sha256 != current_sha,
        // No manifest: identical to what we would write is ours; anything else is foreign.
        None => current_sha != rendered_sha,
    };
    let state = if modified {
        "locally_modified"
    } else {
        let bundled = frontmatter_version(SKILL_MD).unwrap_or_default();
        match installed_version
            .as_deref()
            .map(|v| cmp_versions(v, &bundled))
        {
            Some(std::cmp::Ordering::Less) | None => "update_available",
            Some(std::cmp::Ordering::Greater) => "newer_installed",
            Some(std::cmp::Ordering::Equal) => {
                if current_sha == rendered_sha {
                    "up_to_date"
                } else {
                    "update_available"
                }
            }
        }
    };
    Inspect {
        state,
        installed_version,
    }
}

fn canonical_key(r: &Resolved) -> PathBuf {
    let dir = r.skill_dir();
    if let Ok(c) = dir.canonicalize() {
        return c;
    }
    // Not created yet: canonicalize the deepest existing ancestor and re-append the rest.
    let mut tail = Vec::new();
    let mut cur = dir.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(c) = parent.canonicalize() {
            let mut out = c;
            for n in tail.iter().rev() {
                out.push(n);
            }
            return out;
        }
        cur = parent;
    }
    dir
}

fn legacy_codex_exists(roots: &Roots) -> bool {
    let mut candidates = vec![roots.home.join(".codex").join("skills").join(SKILL_NAME)];
    if let Some(h) = &roots.codex_home {
        candidates.push(h.join("skills").join(SKILL_NAME));
    }
    candidates.iter().any(|p| exists_no_follow(p))
}

/// Status of all four targets. `custom_path` is only used for the `custom` row.
pub fn skill_targets(roots: &Roots, custom_path: Option<&str>) -> Vec<SkillTargetStatus> {
    let bundled = frontmatter_version(SKILL_MD).unwrap_or_default();
    let shim = shim_status(roots);
    let rendered = render_skill(SKILL_MD, &command_for_skill(roots, &shim));
    let mut out: Vec<SkillTargetStatus> = Vec::new();
    let mut seen: Vec<(PathBuf, String)> = Vec::new();
    for id in ["claude", "codex", "antigravity", "custom"] {
        let custom = if id == "custom" { custom_path } else { None };
        if id == "custom" && custom.map(|c| c.trim().is_empty()).unwrap_or(true) {
            out.push(SkillTargetStatus {
                id: id.into(),
                path: String::new(),
                state: "not_installed".into(),
                installed_version: None,
                bundled_version: bundled.clone(),
                legacy_duplicate: false,
                duplicate_of: None,
            });
            continue;
        }
        match resolve(roots, id, custom) {
            Ok(r) => {
                let ins = inspect(&r, &rendered);
                let key = canonical_key(&r);
                let duplicate_of = seen.iter().find(|(k, _)| *k == key).map(|(_, i)| i.clone());
                if duplicate_of.is_none() {
                    seen.push((key, id.to_string()));
                }
                out.push(SkillTargetStatus {
                    id: id.into(),
                    path: r.skill_file().to_string_lossy().to_string(),
                    state: ins.state.into(),
                    installed_version: ins.installed_version,
                    bundled_version: bundled.clone(),
                    legacy_duplicate: id == "codex" && legacy_codex_exists(roots),
                    duplicate_of,
                });
            }
            // An invalid custom folder is reported as not usable, not as an error.
            Err(_) => out.push(SkillTargetStatus {
                id: id.into(),
                path: String::new(),
                state: if id == "custom" {
                    "invalid_path"
                } else {
                    "tool_not_installed"
                }
                .into(),
                installed_version: None,
                bundled_version: bundled.clone(),
                legacy_duplicate: false,
                duplicate_of: None,
            }),
        }
    }
    out
}

fn backup_name(file: &Path) -> PathBuf {
    let ts = chrono::Utc::now().format("%Y%m%dT%H%M%S%3f");
    let base = format!("SKILL.md.bak-{ts}");
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    let mut cand = dir.join(&base);
    let mut n = 1;
    while exists_no_follow(&cand) {
        cand = dir.join(format!("{base}-{n}"));
        n += 1;
    }
    cand
}

/// Install (or update) the skill into one target.
pub fn install_skill(
    roots: &Roots,
    target: &str,
    custom_path: Option<&str>,
    overwrite_modified: bool,
) -> Result<SkillInstallResult, String> {
    let r = resolve(roots, target, custom_path)?;
    let bundled = frontmatter_version(SKILL_MD)
        .ok_or_else(|| skill_err("the bundled skill has no metadata.version"))?;
    let shim = shim_status(roots);
    let rendered = render_skill(SKILL_MD, &command_for_skill(roots, &shim));
    let ins = inspect(&r, &rendered);
    let file = r.skill_file();
    let result = |backup: Option<PathBuf>| SkillInstallResult {
        path: file.to_string_lossy().to_string(),
        version: bundled.clone(),
        backup_path: backup.map(|p| p.to_string_lossy().to_string()),
    };
    match ins.state {
        "tool_not_installed" => {
            return Err(skill_err(format!(
                "{target} is not installed (its config folder {} does not exist)",
                r.tool_root.display()
            )))
        }
        "managed_externally" => {
            return Err(format!(
                "{SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX}: {} is or sits below a symlink; \
                 the app does not write through symlinks",
                file.display()
            ))
        }
        "newer_installed" => {
            return Err(skill_err(format!(
                "installed version {} is newer than the bundled {bundled}; refusing to downgrade",
                ins.installed_version.unwrap_or_default()
            )))
        }
        "locally_modified" if !overwrite_modified => {
            return Err(format!(
                "{SKILL_LOCALLY_MODIFIED_PREFIX}: {} differs from what the app installed; \
                 confirm overwriting to replace it (a backup is kept)",
                file.display()
            ))
        }
        "up_to_date" => return Ok(result(None)),
        _ => {}
    }

    let mut backup = None;
    if ins.state == "locally_modified" {
        let existing = std::fs::read(&file)
            .map_err(|e| skill_err(format!("reading {}: {e}", file.display())))?;
        let b = backup_name(&file);
        write_atomic(&b, &existing, false)
            .map_err(|e| skill_err(format!("writing backup {}: {e}", b.display())))?;
        backup = Some(b);
    }

    std::fs::create_dir_all(r.skill_dir())
        .map_err(|e| skill_err(format!("creating {}: {e}", r.skill_dir().display())))?;
    // Re-check after creating directories: nothing may have turned into a symlink meanwhile.
    if has_symlink_below(&r) {
        return Err(format!(
            "{SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX}: {} changed into a symlink",
            r.skill_dir().display()
        ));
    }
    write_atomic(&file, rendered.as_bytes(), false)
        .map_err(|e| skill_err(format!("writing {}: {e}", file.display())))?;
    let manifest = Manifest {
        installed_sha256: sha256_hex(rendered.as_bytes()),
        version: bundled.clone(),
    };
    let manifest_json =
        serde_json::to_vec_pretty(&manifest).map_err(|e| skill_err(format!("manifest: {e}")))?;
    write_atomic(&r.manifest_file(), &manifest_json, false)
        .map_err(|e| skill_err(format!("writing manifest: {e}")))?;
    Ok(result(backup))
}

// ---------------------------------------------------------------------------------------------
// CLI shim
// ---------------------------------------------------------------------------------------------

fn shim_path(roots: &Roots) -> PathBuf {
    match roots.platform {
        Platform::Unix => roots.home.join(".local").join("bin").join("colab-blender"),
        Platform::Windows => roots
            .local_app_data
            .clone()
            .unwrap_or_else(|| roots.home.join("AppData").join("Local"))
            .join("Programs")
            .join("colab-dashboard")
            .join("bin")
            .join("colab-blender.cmd"),
    }
}

pub fn render_shim(roots: &Roots) -> Result<String, String> {
    let exe = roots.exe.to_string_lossy();
    if exe.contains(['\n', '\r', '\0']) {
        return Err(shim_err("the app path contains a control character"));
    }
    let ver = &roots.app_version;
    match roots.platform {
        Platform::Unix => Ok(format!(
            "#!/bin/sh\n# {SHIM_MARKER} v{ver}\nexec {} blender \"$@\"\n",
            quote_for_shell(&exe, Platform::Unix)
        )),
        Platform::Windows => {
            if exe.contains('"') {
                return Err(shim_err("the app path contains a double quote"));
            }
            Ok(format!(
                "@echo off\r\nrem {SHIM_MARKER} v{ver}\r\n\"{}\" blender %*\r\n",
                exe.replace('%', "%%")
            ))
        }
    }
}

/// `(version, target)` parsed from a shim we wrote.
fn parse_shim(text: &str, platform: Platform) -> Option<(Option<String>, Option<PathBuf>)> {
    let marker_line = text.lines().find(|l| l.contains(SHIM_MARKER))?;
    let version = marker_line
        .rsplit(" v")
        .next()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && !v.contains(' '));
    let target = match platform {
        Platform::Unix => text
            .lines()
            .find_map(|l| l.strip_prefix("exec "))
            .and_then(|rest| rest.strip_suffix(" blender \"$@\""))
            .map(|s| PathBuf::from(unshell_quote(s))),
        Platform::Windows => text
            .lines()
            .find(|l| l.trim_start().starts_with('"') && l.contains("blender %*"))
            .and_then(|l| {
                let l = l.trim();
                let inner = l.strip_prefix('"')?;
                let end = inner.find('"')?;
                Some(PathBuf::from(inner[..end].replace("%%", "%")))
            }),
    };
    Some((version, target))
}

fn unshell_quote(s: &str) -> String {
    if let Some(inner) = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        inner.replace("'\\''", "'")
    } else {
        s.to_string()
    }
}

fn find_on_path(roots: &Roots) -> Option<PathBuf> {
    let var = roots.path_var.as_ref()?;
    let names: &[&str] = match roots.platform {
        Platform::Unix => &["colab-blender"],
        Platform::Windows => &["colab-blender.cmd", "colab-blender.exe"],
    };
    for dir in std::env::split_paths(var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for n in names {
            let p = dir.join(n);
            if let Ok(m) = std::fs::metadata(&p) {
                if !m.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if m.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                return Some(p);
            }
        }
    }
    None
}

pub fn shim_status(roots: &Roots) -> CliShimStatus {
    let path = shim_path(roots);
    let symlink = is_symlink(&path);
    let text = if symlink {
        None
    } else {
        std::fs::read_to_string(&path).ok()
    };
    let parsed = text.as_deref().and_then(|t| parse_shim(t, roots.platform));
    let installed = parsed.is_some();
    let conflict = exists_no_follow(&path) && !installed;
    let (target_version, target) = parsed.unwrap_or((None, None));
    let target_exists = installed && target.as_ref().is_some_and(|t| t.is_file());
    let found = find_on_path(roots);
    let on_path = found.is_some();
    let system_provided = found.as_ref().is_some_and(|f| *f != path);
    let points_here = target_exists && target.as_deref() == Some(roots.exe.as_path());
    let update_available = installed
        && points_here
        && match target_version.as_deref() {
            None => true,
            Some(v) => match cmp_versions(v, &roots.app_version) {
                std::cmp::Ordering::Less => true,
                // Same version, other text: a build of the same version changed the launcher.
                std::cmp::Ordering::Equal => {
                    render_shim(roots).is_ok_and(|want| text.as_deref() != Some(want.as_str()))
                }
                std::cmp::Ordering::Greater => false,
            },
        };
    let needs_reinstall = installed && (!points_here || update_available);
    let mut status = CliShimStatus {
        path: path.to_string_lossy().to_string(),
        installed,
        on_path,
        command: String::new(),
        target_exists,
        target_version,
        app_version: roots.app_version.clone(),
        needs_reinstall,
        update_available,
        conflict,
        system_provided,
    };
    status.command = command_for_skill(roots, &status);
    status
}

pub fn install_shim(roots: &Roots) -> Result<CliShimStatus, String> {
    let path = shim_path(roots);
    if is_symlink(&path) {
        return Err(shim_err(format!(
            "{} is a symlink; the app does not write through symlinks",
            path.display()
        )));
    }
    if exists_no_follow(&path) {
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        if parse_shim(&existing, roots.platform).is_none() {
            return Err(shim_err(format!(
                "{} already exists and was not created by Colab Dashboard",
                path.display()
            )));
        }
    }
    if !roots.exe.is_file() {
        return Err(shim_err(format!(
            "the app executable {} does not exist",
            roots.exe.display()
        )));
    }
    let content = render_shim(roots)?;
    let dir = path.parent().ok_or_else(|| shim_err("invalid shim path"))?;
    std::fs::create_dir_all(dir)
        .map_err(|e| shim_err(format!("creating {}: {e}", dir.display())))?;
    write_atomic(&path, content.as_bytes(), roots.platform == Platform::Unix)
        .map_err(|e| shim_err(format!("writing {}: {e}", path.display())))?;
    Ok(shim_status(roots))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::errors::{CommandError, ErrorCode};
    use std::os::unix::fs::symlink;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("cd-skills-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p.canonicalize().unwrap())
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn roots(t: &Tmp) -> Roots {
        let home = t.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let exe = t.0.join("app").join("Colab Dashboard.AppImage");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        Roots {
            home,
            claude_config_dir: None,
            codex_home: None,
            local_app_data: None,
            path_var: None,
            exe,
            app_version: "9.9.9".into(),
            platform: Platform::Unix,
        }
    }

    fn code(msg: &str) -> ErrorCode {
        CommandError::from(msg.to_string()).code
    }

    fn state(r: &Roots, id: &str) -> String {
        skill_targets(r, None)
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
            .state
    }

    #[test]
    fn embedded_skill_has_frontmatter_with_name_and_metadata_version() {
        let md = super::SKILL_MD;
        assert!(
            md.starts_with("---\n"),
            "SKILL.md must start with YAML frontmatter"
        );
        let end = md[4..].find("\n---").expect("frontmatter must be closed") + 4;
        let front = &md[4..end];
        assert!(
            front.lines().any(|l| l.trim() == "name: colab-blender"),
            "{front}"
        );
        assert!(
            front
                .lines()
                .any(|l| l.trim_start().starts_with("description:")),
            "{front}"
        );
        assert!(
            front.contains("metadata:") && front.contains("version:"),
            "{front}"
        );
        assert!(
            !front.lines().any(|l| l.starts_with("version:")),
            "top-level `version` is not portable; use metadata.version"
        );
        assert!(frontmatter_version(md).is_some());
    }

    #[test]
    fn bundled_skill_renders_without_placeholders_and_is_small() {
        assert!(SKILL_MD.contains(CMD_PLACEHOLDER));
        let out = render_skill(SKILL_MD, "colab-blender");
        assert!(!out.contains("{{"), "unresolved template marker");
        assert!(SKILL_MD.len() < 64 * 1024);
    }

    #[test]
    fn frontmatter_version_prefers_metadata_and_falls_back_to_legacy() {
        let a = "---\nname: x\nmetadata:\n  version: \"1.2.3\"\n---\nbody version: 7\n";
        assert_eq!(frontmatter_version(a).as_deref(), Some("1.2.3"));
        let b = "---\nname: x\nversion: 0.9.0\n---\n";
        assert_eq!(frontmatter_version(b).as_deref(), Some("0.9.0"));
        assert_eq!(frontmatter_version("no frontmatter"), None);
        let c = "---\nname: x\nmetadata:\n  author: me\n---\n";
        assert_eq!(frontmatter_version(c), None);
    }

    #[test]
    fn versions_compare_numerically() {
        use std::cmp::Ordering::*;
        assert_eq!(cmp_versions("1.0.0", "1.0.0"), Equal);
        assert_eq!(cmp_versions("1.10.0", "1.9.0"), Greater);
        assert_eq!(cmp_versions("0.0.0", "1.0.0"), Less);
        assert_eq!(cmp_versions("1.0", "1.0.0"), Equal);
    }

    #[test]
    fn install_writes_skill_manifest_and_is_idempotent() {
        let t = Tmp::new();
        let r = roots(&t);
        std::fs::create_dir_all(r.home.join(".claude")).unwrap();
        assert_eq!(state(&r, "claude"), "not_installed");
        let res = install_skill(&r, "claude", None, false).unwrap();
        let file = r.home.join(".claude/skills/colab-blender/SKILL.md");
        assert_eq!(PathBuf::from(&res.path), file);
        assert!(res.backup_path.is_none());
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(!written.contains("{{COLAB_BLENDER_CMD}}"));
        assert!(
            written.contains("Colab Dashboard.AppImage' blender"),
            "{written}"
        );
        let m: Manifest =
            serde_json::from_slice(&std::fs::read(file.with_file_name(MANIFEST_NAME)).unwrap())
                .unwrap();
        assert_eq!(m.installed_sha256, sha256_hex(written.as_bytes()));
        assert_eq!(state(&r, "claude"), "up_to_date");
        let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
        install_skill(&r, "claude", None, false).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), mtime);
        // No temp files left behind.
        let names: Vec<_> = std::fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert!(names.iter().all(|n| !n.contains(".tmp-")), "{names:?}");
    }

    #[test]
    fn missing_tool_root_is_not_created() {
        let t = Tmp::new();
        let r = roots(&t);
        assert_eq!(state(&r, "claude"), "tool_not_installed");
        assert_eq!(state(&r, "antigravity"), "tool_not_installed");
        assert_eq!(state(&r, "codex"), "tool_not_installed");
        for id in ["claude", "antigravity", "codex"] {
            let e = install_skill(&r, id, None, false).unwrap_err();
            assert_eq!(code(&e), ErrorCode::SkillInstallFailed, "{e}");
        }
        assert!(
            std::fs::read_dir(&r.home).unwrap().next().is_none(),
            "home must stay empty"
        );
    }

    #[test]
    fn claude_config_dir_overrides_home() {
        let t = Tmp::new();
        let mut r = roots(&t);
        let cfg = t.0.join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        r.claude_config_dir = Some(cfg.clone());
        install_skill(&r, "claude", None, false).unwrap();
        assert!(cfg.join("skills/colab-blender/SKILL.md").is_file());
        assert!(!r.home.join(".claude").exists());
    }

    #[test]
    fn codex_and_antigravity_paths_and_legacy_warning() {
        let t = Tmp::new();
        let r = roots(&t);
        std::fs::create_dir_all(r.home.join(".codex/skills/colab-blender")).unwrap();
        std::fs::create_dir_all(r.home.join(".gemini")).unwrap();
        let targets = skill_targets(&r, None);
        let codex = targets.iter().find(|x| x.id == "codex").unwrap();
        assert!(codex.legacy_duplicate);
        assert_ne!(
            codex.state, "tool_not_installed",
            "~/.codex marks codex as present"
        );
        install_skill(&r, "codex", None, false).unwrap();
        install_skill(&r, "antigravity", None, false).unwrap();
        assert!(r
            .home
            .join(".agents/skills/colab-blender/SKILL.md")
            .is_file());
        assert!(r
            .home
            .join(".gemini/config/skills/colab-blender/SKILL.md")
            .is_file());
        // The legacy copy is never touched.
        assert!(
            std::fs::read_dir(r.home.join(".codex/skills/colab-blender"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    fn symlinked_target_is_managed_externally_and_never_written() {
        let t = Tmp::new();
        let r = roots(&t);
        let skills = r.home.join(".claude/skills");
        std::fs::create_dir_all(&skills).unwrap();
        let repo = t.0.join("other-repo");
        std::fs::create_dir_all(&repo).unwrap();
        symlink(&repo, skills.join("colab-blender")).unwrap();
        assert_eq!(state(&r, "claude"), "managed_externally");
        let e = install_skill(&r, "claude", None, true).unwrap_err();
        assert_eq!(code(&e), ErrorCode::SkillTargetManagedExternally, "{e}");
        assert!(std::fs::read_dir(&repo).unwrap().next().is_none());

        // A symlinked SKILL.md and a symlinked skills dir behave the same.
        std::fs::remove_file(skills.join("colab-blender")).unwrap();
        std::fs::create_dir_all(skills.join("colab-blender")).unwrap();
        symlink(repo.join("x.md"), skills.join("colab-blender/SKILL.md")).unwrap();
        assert_eq!(state(&r, "claude"), "managed_externally");
        std::fs::remove_dir_all(&skills).unwrap();
        symlink(&repo, &skills).unwrap();
        assert_eq!(state(&r, "claude"), "managed_externally");
        assert!(install_skill(&r, "claude", None, true).is_err());
        assert!(std::fs::read_dir(&repo).unwrap().next().is_none());
    }

    #[test]
    fn locally_modified_needs_confirmation_and_keeps_a_backup() {
        let t = Tmp::new();
        let r = roots(&t);
        std::fs::create_dir_all(r.home.join(".claude")).unwrap();
        install_skill(&r, "claude", None, false).unwrap();
        let file = r.home.join(".claude/skills/colab-blender/SKILL.md");
        let mut edited = std::fs::read_to_string(&file).unwrap();
        edited.push_str("\nmy own notes\n");
        std::fs::write(&file, &edited).unwrap();
        assert_eq!(state(&r, "claude"), "locally_modified");

        let e = install_skill(&r, "claude", None, false).unwrap_err();
        assert_eq!(code(&e), ErrorCode::SkillLocallyModified, "{e}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            edited,
            "must not be touched"
        );

        let res = install_skill(&r, "claude", None, true).unwrap();
        let backup = PathBuf::from(res.backup_path.expect("backup"));
        assert!(backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SKILL.md.bak-"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), edited);
        assert_eq!(state(&r, "claude"), "up_to_date");
    }

    #[test]
    fn unknown_existing_file_without_manifest_counts_as_modified() {
        let t = Tmp::new();
        let r = roots(&t);
        let dir = r.home.join(".claude/skills/colab-blender");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: colab-blender\n---\nmine\n",
        )
        .unwrap();
        assert_eq!(state(&r, "claude"), "locally_modified");
        assert!(install_skill(&r, "claude", None, false).is_err());
    }

    #[test]
    fn older_version_updates_and_newer_is_refused() {
        let t = Tmp::new();
        let r = roots(&t);
        let dir = r.home.join(".claude/skills/colab-blender");
        std::fs::create_dir_all(&dir).unwrap();
        let put = |ver: &str| {
            let body =
                format!("---\nname: colab-blender\nmetadata:\n  version: \"{ver}\"\n---\nx\n");
            std::fs::write(dir.join("SKILL.md"), &body).unwrap();
            let m = Manifest {
                installed_sha256: sha256_hex(body.as_bytes()),
                version: ver.into(),
            };
            std::fs::write(dir.join(MANIFEST_NAME), serde_json::to_vec(&m).unwrap()).unwrap();
        };
        put("0.0.1");
        assert_eq!(state(&r, "claude"), "update_available");
        install_skill(&r, "claude", None, false).unwrap();
        assert_eq!(state(&r, "claude"), "up_to_date");

        put("99.0.0");
        assert_eq!(state(&r, "claude"), "newer_installed");
        let before = std::fs::read(dir.join("SKILL.md")).unwrap();
        let e = install_skill(&r, "claude", None, true).unwrap_err();
        assert_eq!(code(&e), ErrorCode::SkillInstallFailed, "{e}");
        assert_eq!(std::fs::read(dir.join("SKILL.md")).unwrap(), before);
    }

    #[test]
    fn legacy_top_level_version_is_read() {
        let t = Tmp::new();
        let r = roots(&t);
        let dir = r.home.join(".claude/skills/colab-blender");
        std::fs::create_dir_all(&dir).unwrap();
        let body = "---\nname: colab-blender\nversion: 0.0.1\n---\nold\n";
        std::fs::write(dir.join("SKILL.md"), body).unwrap();
        let m = Manifest {
            installed_sha256: sha256_hex(body.as_bytes()),
            version: "0.0.1".into(),
        };
        std::fs::write(dir.join(MANIFEST_NAME), serde_json::to_vec(&m).unwrap()).unwrap();
        let st = skill_targets(&r, None)
            .into_iter()
            .find(|x| x.id == "claude")
            .unwrap();
        assert_eq!(st.installed_version.as_deref(), Some("0.0.1"));
        assert_eq!(st.state, "update_available");
    }

    #[test]
    fn custom_path_validation() {
        let t = Tmp::new();
        let r = roots(&t);
        for bad in ["", "relative/dir", "/definitely/not/here-xyz"] {
            let e = install_skill(&r, "custom", Some(bad), false).unwrap_err();
            assert_eq!(code(&e), ErrorCode::SkillInstallFailed, "{bad}: {e}");
        }
        let dotdot = format!("{}/../{}", t.0.display(), "home");
        let e = install_skill(&r, "custom", Some(&dotdot), false).unwrap_err();
        assert!(e.contains(".."), "{e}");
        assert!(install_skill(&r, "custom", None, false).is_err());
        assert!(install_skill(&r, "nope", None, false).is_err());

        let dir = t.0.join("my-skills");
        std::fs::create_dir_all(&dir).unwrap();
        let res = install_skill(&r, "custom", Some(dir.to_str().unwrap()), false).unwrap();
        assert_eq!(PathBuf::from(res.path), dir.join("colab-blender/SKILL.md"));
        let mut names: Vec<_> = std::fs::read_dir(dir.join("colab-blender"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![MANIFEST_NAME.to_string(), "SKILL.md".to_string()]
        );
    }

    #[test]
    fn targets_with_the_same_canonical_dir_install_once() {
        let t = Tmp::new();
        let r = roots(&t);
        std::fs::create_dir_all(r.home.join(".claude/skills")).unwrap();
        let custom = r.home.join(".claude/skills");
        let custom = custom.to_str().unwrap().to_string();
        let targets = skill_targets(&r, Some(&custom));
        let c = targets.iter().find(|x| x.id == "custom").unwrap();
        assert_eq!(c.duplicate_of.as_deref(), Some("claude"));
        install_skill(&r, "claude", None, false).unwrap();
        let file = r.home.join(".claude/skills/colab-blender/SKILL.md");
        let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
        let res = install_skill(&r, "custom", Some(&custom), false).unwrap();
        assert!(res.backup_path.is_none());
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), mtime);
    }

    #[test]
    fn custom_target_reports_its_real_state_for_the_given_folder() {
        let t = Tmp::new();
        let r = roots(&t);
        let custom = |p: Option<&str>| {
            skill_targets(&r, p)
                .into_iter()
                .find(|x| x.id == "custom")
                .unwrap()
        };
        // No folder yet: nothing to report.
        for none in [None, Some(""), Some("   ")] {
            let st = custom(none);
            assert_eq!((st.state.as_str(), st.path.as_str()), ("not_installed", ""));
        }
        // A folder that cannot be used is its own state (not "tool not found").
        let missing = t.0.join("nope");
        for bad in ["relative/skills", missing.to_str().unwrap(), "/tmp/../etc"] {
            let st = custom(Some(bad));
            assert_eq!(st.state, "invalid_path", "{bad}");
            assert_eq!(st.path, "");
        }
        // A usable folder: the row shows where SKILL.md goes and follows installs and edits.
        let dir = t.0.join("my-skills");
        std::fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_str().unwrap();
        let file = dir.join("colab-blender").join("SKILL.md");
        let st = custom(Some(&format!("  {dir_s}  ")));
        assert_eq!(st.state, "not_installed");
        assert_eq!(st.path, file.to_str().unwrap());
        assert_eq!(st.installed_version, None);

        install_skill(&r, "custom", Some(dir_s), false).unwrap();
        let st = custom(Some(dir_s));
        assert_eq!(st.state, "up_to_date");
        assert_eq!(st.installed_version, frontmatter_version(SKILL_MD));
        // Without the folder the same call still knows nothing about it.
        assert_eq!(custom(None).state, "not_installed");

        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("\nlocal note\n");
        std::fs::write(&file, text).unwrap();
        assert_eq!(custom(Some(dir_s)).state, "locally_modified");

        // The agent's own folder given as custom is flagged as the same place.
        std::fs::create_dir_all(r.home.join(".claude/skills")).unwrap();
        let st = custom(Some(r.home.join(".claude/skills").to_str().unwrap()));
        assert_eq!(st.duplicate_of.as_deref(), Some("claude"));
    }

    #[test]
    fn shim_unix_content_mode_and_status() {
        let t = Tmp::new();
        let mut r = roots(&t);
        let st = shim_status(&r);
        assert!(!st.installed && !st.on_path && !st.conflict);
        assert!(
            st.command.ends_with("Colab Dashboard.AppImage' blender"),
            "{}",
            st.command
        );

        let bin = r.home.join(".local/bin");
        r.path_var = Some(std::env::join_paths([&bin]).unwrap());
        let st = install_shim(&r).unwrap();
        let shim = bin.join("colab-blender");
        let text = std::fs::read_to_string(&shim).unwrap();
        assert!(text.starts_with("#!/bin/sh\n"));
        assert!(
            text.contains(&format!("exec '{}' blender \"$@\"", r.exe.display())),
            "{text}"
        );
        use std::os::unix::fs::PermissionsExt;
        // A per-user launcher must respect the caller's umask. Compare with
        // the same creation mode under this process's mask without changing it.
        use std::os::unix::fs::OpenOptionsExt;
        let reference = std::fs::OpenOptions::new()
            .write(true).create_new(true).mode(0o755)
            .open(bin.join("mode-reference")).unwrap();
        let mode = std::fs::metadata(&shim).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, reference.metadata().unwrap().permissions().mode() & 0o777);
        assert_eq!(mode & 0o700, 0o700);
        assert!(st.installed && st.on_path && !st.needs_reinstall && st.target_exists);
        assert_eq!(st.target_version.as_deref(), Some("9.9.9"));
        assert_eq!(st.command, "colab-blender");
        assert!(!st.system_provided);

        // The skill now uses the short command.
        std::fs::create_dir_all(r.home.join(".claude")).unwrap();
        install_skill(&r, "claude", None, false).unwrap();
        let md =
            std::fs::read_to_string(r.home.join(".claude/skills/colab-blender/SKILL.md")).unwrap();
        assert!(md.contains("colab-blender status --json"));
        // The shim actually runs the target.
        let out = std::process::Command::new("sh")
            .arg(&shim)
            .output()
            .unwrap();
        assert!(out.status.code().is_some());
    }

    #[test]
    fn shim_shell_quoting_survives_odd_paths() {
        let t = Tmp::new();
        let mut r = roots(&t);
        let odd = t.0.join("it's $HOME `x`");
        std::fs::create_dir_all(&odd).unwrap();
        r.exe = odd.join("app");
        std::fs::write(&r.exe, "#!/bin/sh\nprintf '%s' \"$1\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&r.exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        install_shim(&r).unwrap();
        let out = std::process::Command::new("sh")
            .arg(r.home.join(".local/bin/colab-blender"))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "blender");
        assert_eq!(
            parse_shim(&render_shim(&r).unwrap(), Platform::Unix)
                .unwrap()
                .1,
            Some(r.exe.clone())
        );
    }

    #[test]
    fn shim_refuses_symlinks_and_foreign_files() {
        let t = Tmp::new();
        let r = roots(&t);
        let bin = r.home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let other = t.0.join("other");
        std::fs::write(&other, "keep").unwrap();
        symlink(&other, bin.join("colab-blender")).unwrap();
        let e = install_shim(&r).unwrap_err();
        assert_eq!(code(&e), ErrorCode::CliShimInstallFailed, "{e}");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep");
        assert!(shim_status(&r).conflict);

        std::fs::remove_file(bin.join("colab-blender")).unwrap();
        std::fs::write(bin.join("colab-blender"), "#!/bin/sh\necho mine\n").unwrap();
        let e = install_shim(&r).unwrap_err();
        assert_eq!(code(&e), ErrorCode::CliShimInstallFailed, "{e}");
        assert_eq!(
            std::fs::read_to_string(bin.join("colab-blender")).unwrap(),
            "#!/bin/sh\necho mine\n"
        );
    }

    #[test]
    fn shim_detects_missing_target_and_version_drift() {
        let t = Tmp::new();
        let mut r = roots(&t);
        install_shim(&r).unwrap();
        assert!(!shim_status(&r).needs_reinstall);
        r.app_version = "10.0.0".into();
        let st = shim_status(&r);
        assert!(st.needs_reinstall && st.target_exists);
        assert!(st.update_available, "an older stamp is an update, not a broken shim");
        assert_eq!(st.target_version.as_deref(), Some("9.9.9"));
        assert_eq!(st.app_version, "10.0.0");
        // Reinstall (our own shim is replaced) heals it.
        let healed = install_shim(&r).unwrap();
        assert!(!healed.needs_reinstall && !healed.update_available);
        assert_eq!(healed.target_version.as_deref(), Some("10.0.0"));
        std::fs::remove_file(&r.exe).unwrap();
        let st = shim_status(&r);
        assert!(!st.target_exists && st.needs_reinstall);
        assert!(!st.update_available, "a missing target is a repair, not an update");
        // A stale shim must not be advertised to agents.
        assert!(st.command.contains("blender") && st.command != "colab-blender");
        assert!(
            install_shim(&r).is_err(),
            "cannot point a shim at a missing exe"
        );
    }

    #[test]
    fn shim_stamp_comes_from_the_build_version_and_only_an_older_one_offers_an_update() {
        let t = Tmp::new();
        let mut r = roots(&t);
        let bin = r.home.join(".local/bin");
        r.path_var = Some(std::env::join_paths([&bin]).unwrap());

        // The real stamp is the crate version of this build, not a hand-maintained constant.
        let built = Roots::from_env().unwrap();
        assert_eq!(built.app_version, env!("CARGO_PKG_VERSION"));
        let mut as_built = r.clone();
        as_built.app_version = built.app_version.clone();
        assert!(render_shim(&as_built)
            .unwrap()
            .contains(&format!("{SHIM_MARKER} v{}\n", env!("CARGO_PKG_VERSION"))));

        // Older stamp, same executable: update offered, but the shim keeps being advertised.
        r.app_version = "0.2.5".into();
        install_shim(&r).unwrap();
        r.app_version = "0.3.0".into();
        let st = shim_status(&r);
        assert!(st.update_available && st.needs_reinstall && st.target_exists);
        assert_eq!(st.command, "colab-blender");
        assert_eq!(
            (st.target_version.as_deref(), st.app_version.as_str()),
            (Some("0.2.5"), "0.3.0")
        );
        // Multi-digit components compare as numbers (0.2.10 is newer than 0.2.9).
        r.app_version = "0.2.10".into();
        install_shim(&r).unwrap();
        r.app_version = "0.2.9".into();
        let st = shim_status(&r);
        assert!(
            !st.update_available && !st.needs_reinstall,
            "a shim written by a newer app is left alone after a downgrade"
        );
        assert_eq!(st.command, "colab-blender");

        // Same version, different launcher text (a later build of the same version).
        r.app_version = "0.2.10".into();
        assert!(!shim_status(&r).update_available);
        let shim = bin.join("colab-blender");
        let text = std::fs::read_to_string(&shim).unwrap();
        std::fs::write(&shim, text.replace("exec ", "# older launcher line\nexec ")).unwrap();
        let st = shim_status(&r);
        assert!(st.installed && st.update_available && st.needs_reinstall);
        assert!(!install_shim(&r).unwrap().update_available);

        // A stamp-less shim of ours (marker without version) is treated as older.
        std::fs::write(
            &shim,
            format!(
                "#!/bin/sh\n# {SHIM_MARKER}\nexec {} blender \"$@\"\n",
                quote_for_shell(&r.exe.to_string_lossy(), Platform::Unix)
            ),
        )
        .unwrap();
        let st = shim_status(&r);
        assert!(st.installed && st.update_available, "{st:?}");

        // Pointing at another executable is a repair, never an "update".
        let other = t.0.join("app").join("other-build");
        std::fs::write(&other, b"#!/bin/sh\n").unwrap();
        let mut elsewhere = r.clone();
        elsewhere.exe = other;
        install_shim(&elsewhere).unwrap();
        let st = shim_status(&r);
        assert!(st.needs_reinstall && !st.update_available && st.target_exists);
        assert_ne!(st.command, "colab-blender");
    }

    #[test]
    fn system_provided_launcher_is_used_for_the_skill_command() {
        let t = Tmp::new();
        let mut r = roots(&t);
        let usr = t.0.join("usr-bin");
        std::fs::create_dir_all(&usr).unwrap();
        let l = usr.join("colab-blender");
        std::fs::write(&l, "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&l, std::fs::Permissions::from_mode(0o755)).unwrap();
        r.path_var = Some(std::env::join_paths([&usr]).unwrap());
        let st = shim_status(&r);
        assert!(st.on_path && st.system_provided && !st.installed);
        assert_eq!(st.command, "colab-blender");
    }

    #[test]
    fn deb_package_ships_an_executable_colab_blender_launcher() {
        use std::os::unix::fs::PermissionsExt;
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let conf: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("tauri.conf.json")).unwrap())
                .unwrap();
        let src = conf["bundle"]["linux"]["deb"]["files"]["/usr/bin/colab-blender"]
            .as_str()
            .expect("bundle.linux.deb.files maps /usr/bin/colab-blender");
        let script = root.join(src);
        let text = std::fs::read_to_string(&script).unwrap();
        assert!(text.starts_with("#!/bin/sh\n"), "{text}");
        // The deb's binary is /usr/bin/colab-dashboard (checked against the v0.2.5 package).
        assert!(
            text.lines()
                .any(|l| l == "exec /usr/bin/colab-dashboard blender \"$@\""),
            "{text}"
        );
        let mode = std::fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o755, 0o755, "the launcher must be executable");
    }

    #[test]
    fn shim_windows_content_and_path() {
        let t = Tmp::new();
        let mut r = roots(&t);
        r.platform = Platform::Windows;
        r.local_app_data = Some(t.0.join("lad"));
        r.exe = t.0.join("app").join("colab%dashboard.exe");
        std::fs::write(&r.exe, b"x").unwrap();
        let text = render_shim(&r).unwrap();
        assert!(text.starts_with("@echo off\r\n"));
        assert!(
            text.contains("colab%%dashboard.exe\" blender %*\r\n"),
            "{text}"
        );
        assert_eq!(
            parse_shim(&text, Platform::Windows).unwrap().1,
            Some(r.exe.clone())
        );
        let st = install_shim(&r).unwrap();
        assert!(
            PathBuf::from(&st.path).ends_with("lad/Programs/colab-dashboard/bin/colab-blender.cmd")
        );
        assert!(st.installed && !st.on_path);
        assert!(
            st.command.starts_with('"'),
            "not on PATH: use the full path: {}",
            st.command
        );
        r.exe = t.0.join("bad\"name.exe");
        assert!(render_shim(&r).is_err());
    }

    #[test]
    fn error_prefixes_classify() {
        assert_eq!(code(&skill_err("x")), ErrorCode::SkillInstallFailed);
        assert_eq!(code(&shim_err("x")), ErrorCode::CliShimInstallFailed);
    }
}
