//! "Machines" page backend: open Colab runtimes, including ones opened outside this app.
//!
//! The page can list machines from every configured account (the UI filters by account) while
//! active-account consumers (dashboard picker, tray, service reconciliation, machine requests)
//! stay scoped to the active account. Listing comes from `colab sessions`, which prints one line
//! per server-side assignment under the credentials it was invoked with. Lines whose local name
//! is `?` have no `colab` CLI state on this machine (typically a notebook opened in the browser).
//! Those cannot be stopped with `colab stop`, so we unassign them by endpoint through the CLI's
//! own Python environment (see [`HELPER_PY`]).

use crate::accounts::ColabAccountContext;
use crate::colab::{self, AccountSessions, ColabInvoker, LiveSessionInfo};
use crate::config::ServiceId;
use crate::process::{configure_detached_session, ProcessGroupDropGuard};
use crate::state::{AppState, LogLevel, UsageSnapshot};
use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const UNASSIGN_TIMEOUT_SECS: u64 = 45;
const PROBE_TIMEOUT_SECS: u64 = 45;
const LISTING_CONCURRENCY: usize = 4;

type MachineKey = (Option<String>, String);
type ProbeGroupResult = (
    Option<String>,
    Vec<String>,
    Result<(bool, String, String), String>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineOrigin {
    /// Started by this app (`colabdash-<service>`).
    Dashboard,
    /// Started with the `colab` CLI on this computer under another name.
    Cli,
    /// No local CLI state: browser notebook, another computer, another tool.
    External,
}

/// Account metadata exposed alongside a machines snapshot so the UI can render an account filter
/// without a separate settings fetch. `account_id: None` is the legacy single-account CLI mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineAccount {
    pub id: String,
    pub email: String,
    pub label: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineInfo {
    /// Stable id for the UI: the endpoint when known, otherwise the session name.
    pub id: String,
    /// Owning Colab account; `None` in the legacy single-account CLI mode.
    #[serde(default)]
    pub account_id: Option<String>,
    pub name: Option<String>,
    pub endpoint: Option<String>,
    pub hardware: Option<String>,
    pub shape: Option<String>,
    pub variant: Option<String>,
    pub origin: MachineOrigin,
    pub service: Option<ServiceId>,
    /// When this app first saw the assignment (lower bound of its uptime).
    pub first_seen_at: DateTime<Utc>,
    pub can_stop: bool,
    /// Latest live load sample (from `probe_machine_load`), if any.
    pub load: Option<MachineLoad>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachinesSnapshot {
    pub machines: Vec<MachineInfo>,
    pub fetched_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub usage: UsageSnapshot,
    /// Currently active account id (`None` in legacy mode).
    pub account_id: Option<String>,
    /// Configured accounts for the page filter; empty in legacy mode.
    #[serde(default)]
    pub accounts: Vec<MachineAccount>,
    /// The current "request a machine" search, if any (see `machine_request`).
    #[serde(default)]
    pub request: Option<crate::colab::machine_request::MachineRequestInfo>,
}

#[derive(Default)]
pub struct MachinesCache {
    /// Flattened view of every cached account's machines.
    pub last: Vec<MachineInfo>,
    pub fetched_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    /// First-seen timestamps keyed by `(account_id, machine id)`; survives refreshes.
    first_seen: HashMap<MachineKey, DateTime<Utc>>,
    /// Latest load per `(account_id, machine id)`.
    loads: HashMap<MachineKey, MachineLoad>,
    /// Latest listing failure per account, if any.
    account_errors: BTreeMap<Option<String>, String>,
}

impl MachinesCache {
    fn recompute_error(&mut self) {
        self.error = if self.account_errors.is_empty() {
            None
        } else if self.account_errors.len() == 1 {
            self.account_errors.values().next().cloned()
        } else {
            Some(
                self.account_errors
                    .iter()
                    .map(|(acct, err)| {
                        format!("{}: {err}", acct.as_deref().unwrap_or("default"))
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        };
    }

    fn retain_accounts(&mut self, valid: &HashSet<Option<String>>) {
        self.last.retain(|m| valid.contains(&m.account_id));
        self.first_seen.retain(|(acct, _), _| valid.contains(acct));
        self.loads.retain(|(acct, _), _| valid.contains(acct));
        self.account_errors.retain(|acct, _| valid.contains(acct));
        self.recompute_error();
    }

    fn forget_account(&mut self, account_id: &Option<String>) {
        self.last.retain(|m| &m.account_id != account_id);
        self.first_seen.retain(|(acct, _), _| acct != account_id);
        self.loads.retain(|(acct, _), _| acct != account_id);
        self.account_errors.remove(account_id);
        self.recompute_error();
    }
}

/// Session-name prefix of machines requested without a service ("request a machine").
pub const SPARE_SESSION_PREFIX: &str = "colabdash-machine-";

fn service_for_session_name(name: &str) -> Option<ServiceId> {
    ServiceId::all()
        .into_iter()
        .find(|svc| svc.session_name() == name)
}

pub(crate) fn classify(session: &LiveSessionInfo) -> (Option<String>, MachineOrigin, Option<ServiceId>) {
    let name = session.name.trim();
    if name.is_empty() || name == "?" {
        return (None, MachineOrigin::External, None);
    }
    if let Some(svc) = service_for_session_name(name) {
        return (Some(name.to_string()), MachineOrigin::Dashboard, Some(svc));
    }
    if name.starts_with(SPARE_SESSION_PREFIX) {
        return (Some(name.to_string()), MachineOrigin::Dashboard, None);
    }
    (Some(name.to_string()), MachineOrigin::Cli, None)
}

pub(crate) fn machine_id(session: &LiveSessionInfo) -> String {
    session
        .endpoint
        .clone()
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| session.name.clone())
}

pub(crate) fn is_valid_endpoint(endpoint: &str) -> bool {
    !endpoint.is_empty()
        && endpoint.len() <= 128
        && endpoint
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn sort_machines(machines: &mut [MachineInfo]) {
    let rank = |o: MachineOrigin| match o {
        MachineOrigin::Dashboard => 0,
        MachineOrigin::Cli => 1,
        MachineOrigin::External => 2,
    };
    machines.sort_by(|a, b| {
        rank(a.origin)
            .cmp(&rank(b.origin))
            .then_with(|| a.first_seen_at.cmp(&b.first_seen_at))
            .then_with(|| a.account_id.cmp(&b.account_id))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Turns raw `colab sessions` rows for one account into machines, carrying first-seen times
/// forward. Entries no longer present are cleaned up by the ingest layer (scoped to the account,
/// so other accounts' first-seen entries are preserved).
pub(crate) fn build_machines(
    account_id: Option<&str>,
    sessions: &[LiveSessionInfo],
    first_seen: &mut HashMap<MachineKey, DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<MachineInfo> {
    let account_id = account_id.map(str::to_string);
    let mut machines: Vec<MachineInfo> = sessions
        .iter()
        .map(|s| {
            let id = machine_id(s);
            let (name, origin, service) = classify(s);
            let key = (account_id.clone(), id.clone());
            let first = *first_seen.entry(key).or_insert(now);
            let can_stop = match origin {
                MachineOrigin::Dashboard | MachineOrigin::Cli => true,
                MachineOrigin::External => s
                    .endpoint
                    .as_deref()
                    .map(is_valid_endpoint)
                    .unwrap_or(false),
            };
            MachineInfo {
                id,
                account_id: account_id.clone(),
                name,
                endpoint: s.endpoint.clone(),
                hardware: s.hardware.clone(),
                shape: s.shape.clone(),
                variant: s.variant.clone(),
                origin,
                service,
                first_seen_at: first,
                can_stop,
                load: None,
            }
        })
        .collect();
    sort_machines(&mut machines);
    machines
}

fn apply_account_sessions(
    cache: &mut MachinesCache,
    account_id: Option<String>,
    result: Result<Vec<LiveSessionInfo>, String>,
    now: DateTime<Utc>,
) {
    match result {
        Ok(sessions) => {
            cache.account_errors.remove(&account_id);
            cache.last.retain(|m| m.account_id != account_id);
            let mut machines = build_machines(
                account_id.as_deref(),
                &sessions,
                &mut cache.first_seen,
                now,
            );
            let live_ids: HashSet<String> = machines.iter().map(|m| m.id.clone()).collect();
            cache
                .first_seen
                .retain(|(acct, id), _| acct != &account_id || live_ids.contains(id));
            cache
                .loads
                .retain(|(acct, id), _| acct != &account_id || live_ids.contains(id));
            for m in machines.iter_mut() {
                m.load = cache.loads.get(&(account_id.clone(), m.id.clone())).cloned();
            }
            cache.last.extend(machines);
            sort_machines(&mut cache.last);
            cache.fetched_at = Some(now);
        }
        Err(err) => {
            // Keep the account's last known machines on a transient listing failure.
            cache.account_errors.insert(account_id, err);
        }
    }
    cache.recompute_error();
}

/// Applies per-account listing results, emits the combined list and notifies the machine-request
/// release watcher only with the active account's machines.
pub async fn ingest_listings(state: &Arc<AppState>, listings: Vec<AccountSessions>) {
    let active_account_id = state.active_account_id().await;
    let now = Utc::now();
    let (machines, active_ok) = {
        let mut cache = state.machines.lock().await;
        let mut active_ok = false;
        for listing in listings {
            if listing.account_id == active_account_id && listing.result.is_ok() {
                active_ok = true;
            }
            apply_account_sessions(&mut cache, listing.account_id, listing.result, now);
        }
        (cache.last.clone(), active_ok)
    };
    state.emit_machines(&machines).await;
    if active_ok && state.active_account_id().await == active_account_id {
        let named: Vec<(String, DateTime<Utc>)> = machines
            .iter()
            .filter(|m| m.account_id == active_account_id)
            .filter_map(|m| m.name.clone().map(|n| (n, m.first_seen_at)))
            .collect();
        colab::machine_request::on_sessions_listed(state, &named).await;
    }
}

/// Updates only one account's cached machine slice (used by the watchdog for active-account
/// session reconciliation) while preserving every other account's cached slice.
pub async fn ingest_sessions_for_account(
    state: &Arc<AppState>,
    account_id: Option<String>,
    result: Result<Vec<LiveSessionInfo>, String>,
) {
    ingest_listings(
        state,
        vec![AccountSessions { account_id, result }],
    )
    .await;
}

/// Drops a removed account's cached machines and notifies listeners.
pub async fn forget_account(state: &AppState, account_id: &str) {
    let account_key = Some(account_id.to_string());
    let machines = {
        let mut cache = state.machines.lock().await;
        cache.forget_account(&account_key);
        cache.last.clone()
    };
    state.emit_machines(&machines).await;
}

pub async fn snapshot(state: &Arc<AppState>) -> MachinesSnapshot {
    let account_id = state.active_account_id().await;
    let usage = state.usage.read().await.clone();
    let accounts = state.list_machine_accounts().await;
    let valid_accounts: HashSet<Option<String>> = if accounts.is_empty() {
        HashSet::from([None])
    } else {
        accounts
            .iter()
            .map(|acct| Some(acct.id.clone()))
            .collect()
    };
    let (machines, fetched_at, error) = {
        let mut cache = state.machines.lock().await;
        cache.retain_accounts(&valid_accounts);
        (cache.last.clone(), cache.fetched_at, cache.error.clone())
    };
    MachinesSnapshot {
        machines,
        fetched_at,
        error,
        usage,
        account_id,
        accounts,
        request: crate::colab::machine_request::current(state),
    }
}

/// Fetches the live list across every configured account (and, best-effort, a fresh CU reading
/// for the active account) and returns the snapshot.
pub async fn list_machines(state: &Arc<AppState>, refresh: bool) -> MachinesSnapshot {
    if refresh {
        let listings = colab::list_sessions_by_account(state).await;
        ingest_listings(state, listings).await;
        colab::refresh_usage_best_effort(state, "list_machines").await;
    }
    snapshot(state).await
}

fn read_only_stop_error(machine_id: &str) -> String {
    format!(
        "Machine `{machine_id}` belongs to another account and is read-only while that account is not active."
    )
}

/// Stops one machine by id. Only the active account's machines can be stopped; other accounts'
/// machines are listed read-only. Dashboard machines go through the normal service stop path so
/// tunnels and runtime state are cleaned up; other named CLI sessions use `colab stop`; nameless
/// external assignments are unassigned by endpoint.
pub async fn stop_machine(
    state: &Arc<AppState>,
    machine_id: &str,
    account_id: Option<String>,
) -> Result<MachinesSnapshot, String> {
    let active_account_id = state.active_account_id().await;
    if let Some(requested) = account_id.as_ref() {
        if Some(requested) != active_account_id.as_ref() {
            return Err(read_only_stop_error(machine_id));
        }
    }

    let sessions = colab::list_sessions_for_state(state).await?;
    ingest_sessions_for_account(state, active_account_id.clone(), Ok(sessions.clone())).await;

    let target = match sessions.iter().find(|s| self::machine_id(s) == machine_id) {
        Some(session) => session.clone(),
        None => {
            let belongs_to_other = {
                let cache = state.machines.lock().await;
                cache
                    .last
                    .iter()
                    .any(|m| m.id == machine_id && m.account_id != active_account_id)
            };
            return Err(if belongs_to_other {
                read_only_stop_error(machine_id)
            } else {
                format!("Machine `{machine_id}` is no longer active (it may have already stopped).")
            });
        }
    };
    let (name, origin, service) = classify(&target);
    let label = name.clone().unwrap_or_else(|| machine_id.to_string());
    let hw = target.hardware.clone().unwrap_or_else(|| "?".to_string());

    state
        .push_log(
            service,
            LogLevel::Warn,
            format!("Stopping {origin:?} machine `{label}` ({hw}) from the Machines page..."),
        )
        .await;

    let result = match (origin, service) {
        (MachineOrigin::Dashboard, Some(svc)) => colab::stop_service(state, svc).await,
        (MachineOrigin::Cli, _) | (MachineOrigin::Dashboard, None) => {
            let session_name = name.ok_or("Missing session name")?;
            colab::stop_named_session(state, &session_name).await
        }
        (MachineOrigin::External, _) => {
            let endpoint = target
                .endpoint
                .clone()
                .filter(|e| is_valid_endpoint(e))
                .ok_or("This machine has no usable endpoint to stop.")?;
            unassign_endpoint(state, &endpoint).await
        }
    };

    match &result {
        Ok(()) => {
            state
                .push_log(
                    service,
                    LogLevel::Info,
                    format!("Machine `{label}` stopped."),
                )
                .await
        }
        Err(e) => {
            state
                .push_log(
                    service,
                    LogLevel::Error,
                    format!("Failed to stop machine `{label}`: {e}"),
                )
                .await
        }
    }
    result?;

    Ok(list_machines(state, true).await)
}

/// Python run inside the `colab` CLI's own interpreter. It registers hidden subcommands on the
/// CLI's Typer app so global flags (`--auth`, `--config`) are parsed exactly like `colab` does.
///
/// * `dash-unassign ENDPOINT`: re-checks the endpoint is still assigned, then unassigns it.
/// * `dash-adopt ENDPOINT NAME`: records the live assignment `ENDPOINT` in the CLI's session store
///   under `NAME` (renaming its existing local entry, or creating one for an assignment opened
///   elsewhere), so the app can run a service on a machine that is already up. Refuses when
///   `NAME` already points at another assignment. Never prints the runtime token.
/// * `dash-probe ENDPOINT...`: for each named assignment, queries the runtime proxy's read-only
///   HTTP endpoints (`/api/colab/resources` and `/api/status`) in parallel without opening,
///   connecting to, or shutting down a Jupyter kernel. Endpoints must be named explicitly; with
///   none it does nothing. One `DASH_PROBE`/`DASH_PROBE_ERR` line per endpoint.
/// * `dash-heal-kernel SESSION_NAME`: inspects `GET /api/kernels` over HTTP (no kernel spawned),
///   verifies whether the session's recorded `kernel_id` still exists, pins the active live kernel
///   (and reaps 0-connection orphans via `DELETE /api/kernels/{id}`) or clears a stale `kernel_id`
///   when no live kernels remain so subsequent `colab exec` calls do not leak kernels.
pub(crate) const HELPER_PY: &str = r#"import json
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from typing import List, Optional

import requests
import typer
from colab_cli.cli import app
from colab_cli.common import state

_XSSI_PREFIX = ")]}'\n"


def _strip_xssi(text: str) -> str:
    if text.startswith(_XSSI_PREFIX):
        return text[len(_XSSI_PREFIX):]
    if text.startswith(")]}'"):
        return text[4:].lstrip()
    return text


def _bytes_to_mb(val) -> Optional[float]:
    if isinstance(val, (int, float)):
        return round(float(val) / 1048576.0, 1)
    return None


@app.command(name="dash-unassign", hidden=True)
def _dash_unassign(endpoint: str):
    live = {a.endpoint for a in state.client.list_assignments()}
    if endpoint not in live:
        typer.echo("DASH_RESULT not_found")
        raise typer.Exit(3)
    state.client.unassign(endpoint)
    try:
        for name, sess in list(state.store.list().items()):
            if getattr(sess, "endpoint", None) == endpoint:
                state.store.remove(name)
    except Exception:
        pass
    typer.echo("DASH_RESULT unassigned")


@app.command(name="dash-adopt", hidden=True)
def _dash_adopt(endpoint: str, name: str):
    from colab_cli.state import SessionState

    target = None
    for a in state.client.list_assignments():
        if a.endpoint == endpoint:
            target = a
            break
    if target is None:
        typer.echo("DASH_RESULT not_found")
        raise typer.Exit(3)
    local = state.store.list()
    holder = local.get(name)
    if holder is not None and getattr(holder, "endpoint", None) != endpoint:
        typer.echo("DASH_RESULT name_taken")
        raise typer.Exit(4)
    previous = [n for n, sess in local.items() if getattr(sess, "endpoint", None) == endpoint]
    if previous:
        adopted = local[previous[0]].model_copy(update={"name": name})
    else:
        info = target.runtime_proxy_info
        adopted = SessionState(
            name=name,
            token=info.token,
            url=info.url,
            endpoint=endpoint,
            token_expires_at=info.expires_at(),
            variant=target.variant.name,
            accelerator=target.accelerator.value,
            machine_shape=target.machine_shape.name,
        )
    state.store.add(adopted)
    for old in previous:
        if old != name:
            state.store.remove(old)
    typer.echo("DASH_RESULT adopted")


def _probe_one(a):
    url = a.runtime_proxy_info.url.rstrip("/")
    headers = {
        "X-Colab-Runtime-Proxy-Token": a.runtime_proxy_info.token,
        "X-Colab-Client-Agent": "colab-cli",
        "Accept": "application/json",
    }
    try:
        resp = requests.get(
            f"{url}/api/colab/resources",
            headers=headers,
            params={"authuser": "0"},
            timeout=15,
        )
        if resp.status_code != 200:
            return a.endpoint, None, "resources endpoint returned HTTP " + str(resp.status_code)
        data = json.loads(_strip_xssi(resp.text))
        r = {}

        gpus = []
        for g in data.get("gpus") or []:
            name = g.get("name") or ""
            util_raw = g.get("gpuUtilization")
            if isinstance(util_raw, (int, float)):
                u = float(util_raw)
                util_pct = round(min(100.0, max(0.0, u * 100.0 if u <= 1.0 else u)), 1)
            else:
                util_pct = None
            gpus.append([
                name,
                util_pct,
                _bytes_to_mb(g.get("memoryUsedBytes")),
                _bytes_to_mb(g.get("memoryTotalBytes")),
                None,
                None,
            ])
        r["gpus"] = gpus

        mem = data.get("memory") or {}
        mem_total = mem.get("totalBytes")
        mem_free = mem.get("freeBytes")
        if isinstance(mem_total, (int, float)) and isinstance(mem_free, (int, float)):
            r["mem_kb"] = [int(mem_total) // 1024, int(mem_free) // 1024]

        disks = data.get("disks") or []
        chosen_fs = None
        for d in disks:
            fs = (d or {}).get("filesystem") or {}
            if fs.get("label") == "kernel":
                chosen_fs = fs
                break
            if chosen_fs is None and isinstance(fs.get("totalBytes"), (int, float)) and fs["totalBytes"] > 0:
                chosen_fs = fs
        if chosen_fs is not None:
            r["disk"] = [chosen_fs.get("usedBytes"), chosen_fs.get("totalBytes")]

        try:
            st_resp = requests.get(f"{url}/api/status", headers=headers, timeout=10)
            if st_resp.ok:
                st = json.loads(_strip_xssi(st_resp.text))
                started = st.get("started")
                if isinstance(started, str) and started:
                    dt = datetime.fromisoformat(started.replace("Z", "+00:00"))
                    r["uptime"] = round(max(0.0, (datetime.now(timezone.utc) - dt).total_seconds()), 1)
        except Exception:
            pass

        return a.endpoint, json.dumps(r), None
    except Exception as e:
        return a.endpoint, None, (type(e).__name__ + ": " + str(e)).replace("\n", " ")[:300]


@app.command(name="dash-probe", hidden=True)
def _dash_probe(endpoints: Optional[List[str]] = typer.Argument(None)):
    wanted = set(endpoints or [])
    if not wanted:
        return
    targets = [a for a in state.client.list_assignments() if a.endpoint in wanted]
    if not targets:
        return
    with ThreadPoolExecutor(max_workers=min(6, len(targets))) as pool:
        for endpoint, payload, err in pool.map(_probe_one, targets):
            if payload is not None:
                typer.echo("DASH_PROBE " + endpoint + " " + payload)
            else:
                typer.echo("DASH_PROBE_ERR " + endpoint + " " + (err or "unknown error"))


@app.command(name="dash-heal-kernel", hidden=True)
def _dash_heal_kernel(session_name: str):
    sess = state.store.get(session_name)
    if sess is None or not getattr(sess, "url", None) or not getattr(sess, "token", None):
        typer.echo("DASH_HEAL skipped no_session")
        return

    url = sess.url.rstrip("/")
    headers = {
        "X-Colab-Runtime-Proxy-Token": sess.token,
        "X-Colab-Client-Agent": "colab-cli",
        "Accept": "application/json",
    }
    resp = requests.get(f"{url}/api/kernels", headers=headers, timeout=12)
    resp.raise_for_status()
    kernels = json.loads(_strip_xssi(resp.text))
    if not isinstance(kernels, list):
        kernels = []
    live_kernels = [k for k in kernels if isinstance(k, dict) and k.get("id")]
    live_ids = [k["id"] for k in live_kernels]
    recorded = getattr(sess, "kernel_id", None)

    if recorded and recorded in live_ids:
        typer.echo(f"DASH_HEAL ok {recorded} {len(live_ids)}")
        return

    if live_kernels:
        candidates = [
            k for k in live_kernels
            if (k.get("execution_state") or "").lower() != "starting"
        ] or live_kernels
        chosen = max(candidates, key=lambda k: k.get("last_activity") or "")
        chosen_id = chosen["id"]
        sess.kernel_id = chosen_id
        sess.session_id = None
        state.store.add(sess)

        reaped = 0
        for k in live_kernels:
            kid = k["id"]
            if kid == chosen_id:
                continue
            try:
                conns = int(k.get("connections") or 0)
            except (TypeError, ValueError):
                conns = 1
            if conns == 0:
                try:
                    del_resp = requests.delete(f"{url}/api/kernels/{kid}", headers=headers, timeout=8)
                    if del_resp.ok:
                        reaped += 1
                except Exception:
                    pass

        typer.echo(f"DASH_HEAL pinned {chosen_id} {len(live_ids)} {reaped}")
        return

    if recorded is not None or getattr(sess, "session_id", None) is not None:
        sess.kernel_id = None
        sess.session_id = None
        state.store.add(sess)
        typer.echo("DASH_HEAL cleared 0")
    else:
        typer.echo("DASH_HEAL clean 0")


sys.argv = ["colab"] + sys.argv[1:]
app()
"#;

/// Finds the Python interpreter of the `colab` CLI install.
fn resolve_native_colab_python(bin: &std::path::Path) -> Option<(String, Vec<String>)> {
    let real = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    for candidate in [real.as_path(), bin] {
        if let Ok(bytes) = std::fs::read(candidate) {
            let head = &bytes[..bytes.len().min(512)];
            if let Ok(text) = std::str::from_utf8(head) {
                if let Some(shebang) = text.lines().next().and_then(|l| l.strip_prefix("#!")) {
                    if let Some(cmd) = crate::accounts::python_command_from_shebang(shebang) {
                        return Some(cmd);
                    }
                }
            }
        }
    }

    // Windows trampolines (`colab.exe`) have no shebang: look for the tool's venv interpreter.
    let mut candidates = Vec::new();
    if let Some(dir) = real.parent() {
        candidates.push(dir.join("python.exe"));
        candidates.push(dir.join("python"));
    }
    for base in [dirs::data_dir(), dirs::data_local_dir()].into_iter().flatten() {
        for tools in [base.join("uv").join("tools"), base.join("uv").join("data").join("tools")] {
            let venv = tools.join("google-colab-cli");
            candidates.push(venv.join("Scripts").join("python.exe"));
            candidates.push(venv.join("bin").join("python"));
        }
    }
    if let Some(home) = dirs::home_dir() {
        let pipx = home.join(".local").join("pipx").join("venvs").join("google-colab-cli");
        candidates.push(pipx.join("Scripts").join("python.exe"));
        candidates.push(pipx.join("bin").join("python"));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| (p.display().to_string(), Vec::new()))
}

fn build_helper_command(
    invoker: &ColabInvoker,
    auth: Option<&ColabAccountContext>,
    subcommand_args: &[&str],
) -> Result<Command, String> {
    let mut tail: Vec<String> = Vec::new();
    if let Some(ctx) = auth {
        tail.push("--auth".into());
        tail.push("adc".into());
        tail.push("--config".into());
        tail.push(invoker.format_local_path(&ctx.sessions_path));
    }
    tail.extend(subcommand_args.iter().map(|a| a.to_string()));

    let mut cmd = match invoker {
        ColabInvoker::Native(bin) => {
            let (exe, extra) = resolve_native_colab_python(bin).ok_or_else(|| {
                format!(
                    "Could not locate the Python interpreter of `{}` to manage machines outside this app.",
                    bin.display()
                )
            })?;
            let mut c = Command::new(exe);
            c.args(extra).arg("-");
            c
        }
        #[cfg(target_os = "windows")]
        ColabInvoker::Wsl => {
            let mut c = Command::new("wsl");
            c.args([
                "-e",
                "sh",
                "-c",
                r#"bin="$(command -v colab)" || exit 127; py="$(head -n1 "$(readlink -f "$bin")" | sed 's/^#!//')"; exec $py - "$@""#,
                "sh",
            ]);
            c
        }
    };
    cmd.args(&tail);
    invoker.apply_auth_to_ssh_command(&mut cmd, auth);
    Ok(cmd)
}

pub(crate) fn interpret_unassign_output(ok: bool, stdout: &str, stderr: &str) -> Result<(), String> {
    if stdout.contains("DASH_RESULT unassigned") {
        return Ok(());
    }
    if stdout.contains("DASH_RESULT not_found") {
        return Err(crate::errors::ALREADY_STOPPED_MESSAGE.to_string());
    }
    let detail = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
    let tail: String = detail.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
    if ok {
        Err(format!("{}: {tail}", crate::errors::UNASSIGN_UNEXPECTED_PREFIX))
    } else {
        Err(format!("{}: {tail}", crate::errors::UNASSIGN_FAILED_PREFIX))
    }
}

/// Runs [`HELPER_PY`] with the given subcommand; returns (success, stdout, stderr).
async fn run_helper(
    state: &Arc<AppState>,
    subcommand_args: &[&str],
    timeout_secs: u64,
) -> Result<(bool, String, String), String> {
    let auth = state.active_account_context().await;
    run_helper_with_auth(state, auth.as_ref(), subcommand_args, timeout_secs).await
}

/// Runs [`HELPER_PY`] authenticated as a specific account context (or the default CLI context
/// when `auth` is `None`). Used by the live-load probe to sample machines owned by accounts
/// other than the active one.
async fn run_helper_with_auth(
    state: &Arc<AppState>,
    auth: Option<&ColabAccountContext>,
    subcommand_args: &[&str],
    timeout_secs: u64,
) -> Result<(bool, String, String), String> {
    let invoker = colab::resolve_colab_invoker()
        .ok_or("google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)")?;
    let mut cmd = build_helper_command(&invoker, auth, subcommand_args)?;
    configure_detached_session(&mut cmd);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start colab helper: {e}"))?;
    // Tracked so app shutdown reaps the helper's session; dropped armed only on timeout, where
    // kill_on_drop would reach just the direct child and leave anything it spawned (e.g. a
    // half-finished unassign) running after we gave up on it.
    let mut pgid_guard =
        ProcessGroupDropGuard::new_tracked(child.id(), Arc::clone(&state.child_pgids));
    // Feeding stdin and collecting output both sit under the timeout: a helper that never reads
    // stdin or a descendant holding its pipes must not block past it.
    let stdin = child.stdin.take();
    let io = async move {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(HELPER_PY.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        child.wait_with_output().await
    };
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), io).await;
    if out.is_ok() {
        pgid_guard.disarm();
    }
    drop(pgid_guard);
    match out {
        Ok(Ok(o)) => Ok((
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )),
        Ok(Err(e)) => Err(format!("colab helper failed: {e}")),
        Err(_) => Err(format!("colab helper timed out after {timeout_secs}s")),
    }
}

async fn unassign_endpoint(state: &Arc<AppState>, endpoint: &str) -> Result<(), String> {
    if !is_valid_endpoint(endpoint) {
        return Err(format!("{} invalid endpoint `{endpoint}`", crate::errors::UNASSIGN_REFUSED_PREFIX));
    }
    let (ok, stdout, stderr) =
        run_helper(state, &["dash-unassign", endpoint], UNASSIGN_TIMEOUT_SECS).await?;
    interpret_unassign_output(ok, &stdout, &stderr)
}

/// Hands the live machine `machine_id` to `service`: records it in the CLI session store under
/// the service's session name, so the normal start path finds and reuses it instead of
/// requesting a new VM. Returns the machine's GPU. Must be called with the service's start
/// lock held (the watchdog would otherwise report the renamed session as an orphan).
pub async fn adopt_machine_for_service(
    state: &Arc<AppState>,
    service: ServiceId,
    machine_id: &str,
    model_vram_gb: f64,
) -> Result<crate::config::GpuType, String> {
    let sessions = colab::list_sessions_for_state(state).await?;
    let own_name = service.session_name();
    let target = check_adoptable(&sessions, service, machine_id, model_vram_gb)?;
    let label = target.label;
    let Some(endpoint) = target.endpoint else {
        // Already recorded under the service's own name.
        return Ok(target.gpu);
    };

    // The GPU tier alone does not say the machine is free: a notebook or another job may hold
    // its VRAM. One read-only sample (no kernel is created); an unreadable sample does not block.
    if let Ok((_, stdout, _)) = run_helper(state, &["dash-probe", &endpoint], PROBE_TIMEOUT_SECS).await
    {
        let free = parse_probe_output(&stdout, Utc::now())
            .into_iter()
            .find(|(ep, _)| *ep == endpoint)
            .and_then(|(_, load)| free_vram_gb(&load));
        if let Some(free) = free.filter(|f| *f < model_vram_gb) {
            return Err(format!(
                "Machine `{label}` has only {free:.1} GB of VRAM free right now, but this model needs ~{model_vram_gb:.0} GB. Something else is using its GPU."
            ));
        }
    }

    let (ok, stdout, stderr) = run_helper(state, &["dash-adopt", &endpoint, &own_name], 30).await?;
    match parse_helper_result(&stdout).as_deref() {
        Some("adopted") if ok => {}
        Some("not_found") => {
            return Err(format!(
                "Machine `{label}` is no longer active (it may have already stopped)."
            ))
        }
        Some("name_taken") => return Err(own_vm_exists_message(service)),
        _ => {
            let detail = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
            let tail = detail.lines().last().unwrap_or("unknown error");
            return Err(format!("Could not attach to machine `{label}`: {tail}"));
        }
    }
    state
        .push_log(
            Some(service),
            LogLevel::Info,
            format!(
                "Deploying to the already running machine `{label}` ({}) instead of requesting a new VM.",
                target.gpu
            ),
        )
        .await;
    Ok(target.gpu)
}

/// Free VRAM of the machine's (first) GPU in GB, when the sample carries both figures.
pub(crate) fn free_vram_gb(load: &MachineLoad) -> Option<f64> {
    let gpu = load.gpus.first()?;
    let (used, total) = (gpu.mem_used_mb?, gpu.mem_total_mb?);
    Some(((total - used) / 1024.0).max(0.0))
}

fn own_vm_exists_message(service: ServiceId) -> String {
    format!(
        "The {service} service already has its own VM (`{}`); stop it before deploying to another machine.",
        service.session_name()
    )
}

#[derive(Debug, PartialEq)]
pub(crate) struct AdoptTarget {
    pub label: String,
    pub gpu: crate::config::GpuType,
    /// Endpoint to record under the service's session name; `None` when it already is.
    pub endpoint: Option<String>,
}

/// Whether `service` may take over the live machine `machine_id` for a model that needs
/// `model_vram_gb`: it must exist, not belong to another service, carry a known GPU with
/// enough VRAM, and the service must not already have a different VM of its own.
pub(crate) fn check_adoptable(
    sessions: &[LiveSessionInfo],
    service: ServiceId,
    machine_id: &str,
    model_vram_gb: f64,
) -> Result<AdoptTarget, String> {
    let target = sessions
        .iter()
        .find(|s| self::machine_id(s) == machine_id)
        .ok_or_else(|| {
            format!("Machine `{machine_id}` is no longer active (it may have already stopped).")
        })?;
    let own_name = service.session_name();
    let (name, _origin, owner) = classify(target);
    let label = name.clone().unwrap_or_else(|| machine_id.to_string());
    if let Some(other) = owner.filter(|o| *o != service) {
        return Err(format!(
            "Machine `{label}` belongs to the {other} service; stop that service first."
        ));
    }
    let hardware = target.hardware.as_deref().unwrap_or("unknown");
    let gpu = crate::config::GpuType::from_str_loose(hardware).ok_or_else(|| {
        format!("Machine `{label}` has no supported GPU (hardware: {hardware}).")
    })?;
    if f64::from(gpu.vram_gb()) < model_vram_gb {
        return Err(format!(
            "Machine `{label}` ({gpu}, {} GB VRAM) is too small for this model (~{model_vram_gb:.0} GB VRAM).",
            gpu.vram_gb()
        ));
    }
    if name.as_deref() == Some(own_name.as_str()) {
        return Ok(AdoptTarget { label, gpu, endpoint: None });
    }
    if sessions.iter().any(|s| s.name == own_name) {
        return Err(own_vm_exists_message(service));
    }
    let endpoint = target
        .endpoint
        .clone()
        .filter(|e| is_valid_endpoint(e))
        .ok_or_else(|| format!("Machine `{label}` has no usable endpoint to attach to."))?;
    Ok(AdoptTarget { label, gpu, endpoint: Some(endpoint) })
}

/// The `DASH_RESULT <word>` a helper subcommand printed, if any.
pub(crate) fn parse_helper_result(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("DASH_RESULT "))
        .map(|w| w.trim().to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuLoad {
    pub name: Option<String>,
    pub util_pct: Option<f64>,
    pub mem_used_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MachineLoad {
    pub gpus: Vec<GpuLoad>,
    pub cpu_pct: Option<f64>,
    pub cpu_cores: Option<u32>,
    pub load_avg_1m: Option<f64>,
    pub ram_used_gb: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    /// VM uptime reported by the runtime (`/proc/uptime`).
    pub uptime_secs: Option<f64>,
    pub sampled_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

fn num(v: Option<&serde_json::Value>) -> Option<f64> {
    match v? {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Maps either a normalized `dash-probe` payload (`gpus` tuple arrays + `mem_kb`/`disk`/`uptime`)
/// or a raw `GET /api/colab/resources` JSON body to a `MachineLoad`.
pub(crate) fn parse_probe_payload(raw: &str, now: DateTime<Utc>) -> Result<MachineLoad, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("bad probe JSON: {e}"))?;
    if !v.is_object() {
        return Err("bad probe JSON: expected an object".to_string());
    }
    let b_to_mib = |b: f64| (b / 1024.0 / 1024.0).round();
    let b_to_gib = |b: f64| round1(b / 1024.0 / 1024.0 / 1024.0);
    let b_to_gb = |b: f64| round1(b / 1e9);
    let gpus = v
        .get("gpus")
        .and_then(|g| g.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    if let Some(arr) = row.as_array() {
                        Some(GpuLoad {
                            name: arr
                                .first()
                                .and_then(|x| x.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty()),
                            util_pct: num(arr.get(1)).map(|u| round1(u.clamp(0.0, 100.0))),
                            mem_used_mb: num(arr.get(2)),
                            mem_total_mb: num(arr.get(3)),
                            temp_c: num(arr.get(4)),
                            power_w: num(arr.get(5)),
                        })
                    } else if row.is_object() {
                        Some(GpuLoad {
                            name: row
                                .get("name")
                                .and_then(|n| n.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty()),
                            // A 0..1 fraction (`0.11` = 11 %).
                            util_pct: num(row.get("gpuUtilization"))
                                .map(|u| round1((u * 100.0).clamp(0.0, 100.0))),
                            mem_used_mb: num(row.get("memoryUsedBytes")).map(b_to_mib),
                            mem_total_mb: num(row.get("memoryTotalBytes")).map(b_to_mib),
                            temp_c: None,
                            power_w: None,
                        })
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let (ram_used_gb, ram_total_gb) = if let Some(mem_kb) = v.get("mem_kb").and_then(|m| m.as_array()) {
        let total_kb = num(mem_kb.first());
        let avail_kb = num(mem_kb.get(1));
        (
            match (total_kb, avail_kb) {
                (Some(t), Some(a)) => Some(round1((t - a).max(0.0) / 1024.0 / 1024.0)),
                _ => None,
            },
            total_kb.map(|t| round1(t / 1024.0 / 1024.0)),
        )
    } else {
        let mem = v.get("memory");
        let mem_total = mem.and_then(|m| num(m.get("totalBytes")));
        let mem_free = mem.and_then(|m| num(m.get("freeBytes")));
        (
            match (mem_total, mem_free) {
                (Some(t), Some(f)) => Some(b_to_gib((t - f).max(0.0))),
                _ => None,
            },
            mem_total.map(b_to_gib),
        )
    };

    let (disk_used_gb, disk_total_gb) = if let Some(disk_arr) = v.get("disk").and_then(|d| d.as_array()) {
        (
            num(disk_arr.first()).map(b_to_gb),
            num(disk_arr.get(1)).map(b_to_gb),
        )
    } else {
        let disks: Vec<&serde_json::Value> = v
            .get("disks")
            .and_then(|d| d.as_array())
            .map(|d| d.iter().filter_map(|x| x.get("filesystem")).collect())
            .unwrap_or_default();
        let disk = disks
            .iter()
            .find(|fs| fs.get("label").and_then(|l| l.as_str()) == Some("kernel"))
            .or_else(|| disks.first())
            .copied();
        (
            disk.and_then(|d| num(d.get("usedBytes"))).map(b_to_gb),
            disk.and_then(|d| num(d.get("totalBytes"))).map(b_to_gb),
        )
    };

    Ok(MachineLoad {
        gpus,
        cpu_pct: num(v.get("cpu_pct")),
        cpu_cores: v.get("cpu_cores").and_then(|c| c.as_u64()).map(|c| c as u32),
        load_avg_1m: num(v.get("load1")),
        ram_used_gb,
        ram_total_gb,
        disk_used_gb,
        disk_total_gb,
        uptime_secs: num(v.get("uptime")),
        sampled_at: Some(now),
        error: None,
    })
}

/// Parses `dash-probe` stdout into endpoint -> load (errors become a load with `error` set).
pub(crate) fn parse_probe_output(stdout: &str, now: DateTime<Utc>) -> HashMap<String, MachineLoad> {
    let mut out = HashMap::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("DASH_PROBE ") {
            if let Some((endpoint, payload)) = rest.split_once(' ') {
                let load = parse_probe_payload(payload, now).unwrap_or_else(|e| MachineLoad {
                    sampled_at: Some(now),
                    error: Some(e),
                    ..Default::default()
                });
                out.insert(endpoint.to_string(), load);
            }
        } else if let Some(rest) = line.strip_prefix("DASH_PROBE_ERR ") {
            let (endpoint, msg) = rest.split_once(' ').unwrap_or((rest, "probe failed"));
            out.insert(
                endpoint.to_string(),
                MachineLoad {
                    sampled_at: Some(now),
                    error: Some(msg.trim().to_string()),
                    ..Default::default()
                },
            );
        }
    }
    out
}

/// Endpoints the load probe may touch: every assigned machine with a valid endpoint, tagged
/// with its owning account so each account's helper runs with that account's auth context.
/// Probing only calls the runtime proxy's read-only `GET /api/colab/resources` endpoint and never
/// creates, connects to, or shuts down a Jupyter kernel.
pub(crate) fn probe_targets(machines: &[MachineInfo]) -> Vec<(Option<String>, String)> {
    let mut seen: HashSet<(Option<String>, String)> = HashSet::new();
    let mut out = Vec::new();
    for m in machines {
        let Some(endpoint) = m.endpoint.as_deref().filter(|e| is_valid_endpoint(e)) else {
            continue;
        };
        let key = (m.account_id.clone(), endpoint.to_string());
        if seen.insert(key.clone()) {
            out.push(key);
        }
    }
    out
}

pub(crate) fn group_probe_targets(machines: &[MachineInfo]) -> Vec<(Option<String>, Vec<String>)> {
    let mut groups: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for (account_id, endpoint) in probe_targets(machines) {
        if let Some((_, endpoints)) = groups.iter_mut().find(|(acct, _)| acct == &account_id) {
            endpoints.push(endpoint);
        } else {
            groups.push((account_id, vec![endpoint]));
        }
    }
    groups
}

/// Samples live load on every cached machine with a valid endpoint, grouping the helper calls by
/// account so each account uses its own auth context. Overlapping calls are skipped (the
/// in-flight probe's result is returned to both callers via the cache).
pub async fn probe_machine_load(state: &Arc<AppState>) -> Result<MachinesSnapshot, String> {
    let Ok(_guard) = state.machine_probe_lock.try_lock() else {
        return Ok(snapshot(state).await);
    };
    let groups = {
        let cache = state.machines.lock().await;
        group_probe_targets(&cache.last)
    };
    if groups.is_empty() {
        return Ok(snapshot(state).await);
    }

    let results: Vec<ProbeGroupResult> = stream::iter(groups)
        .map(|(account_id, endpoints)| {
            let state = Arc::clone(state);
            async move {
                let lookup_id = account_id.clone();
                let auth = match lookup_id.as_deref() {
                    Some(id) => match state.account_context_for(Some(id)).await {
                        Some(ctx) => Some(ctx),
                        None => {
                            return (
                                account_id,
                                endpoints,
                                Err(format!("Account context unavailable for `{id}`")),
                            )
                        }
                    },
                    None => None,
                };
                let mut args: Vec<&str> = Vec::with_capacity(endpoints.len() + 1);
                args.push("dash-probe");
                args.extend(endpoints.iter().map(String::as_str));
                let res =
                    run_helper_with_auth(&state, auth.as_ref(), &args, PROBE_TIMEOUT_SECS).await;
                (account_id, endpoints, res)
            }
        })
        .buffer_unordered(LISTING_CONCURRENCY)
        .collect()
        .await;

    let now = Utc::now();
    let mut successful_groups = 0usize;
    let mut first_err: Option<String> = None;
    let mut updates: Vec<(Option<String>, String, MachineLoad)> = Vec::new();

    for (account_id, endpoints, result) in results {
        match result {
            Ok((ok, stdout, stderr)) => {
                let loads = parse_probe_output(&stdout, now);
                if loads.is_empty() && !ok {
                    let detail = if stderr.trim().is_empty() {
                        stdout.trim()
                    } else {
                        stderr.trim()
                    };
                    let last = detail.lines().last().unwrap_or("unknown error");
                    let msg = format!("Load probe failed: {last}");
                    if first_err.is_none() {
                        first_err = Some(msg.clone());
                    }
                    for endpoint in endpoints {
                        updates.push((
                            account_id.clone(),
                            endpoint,
                            MachineLoad {
                                sampled_at: Some(now),
                                error: Some(msg.clone()),
                                ..Default::default()
                            },
                        ));
                    }
                } else {
                    successful_groups += 1;
                    for (endpoint, load) in loads {
                        updates.push((account_id.clone(), endpoint, load));
                    }
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err.clone());
                }
                for endpoint in endpoints {
                    updates.push((
                        account_id.clone(),
                        endpoint,
                        MachineLoad {
                            sampled_at: Some(now),
                            error: Some(err.clone()),
                            ..Default::default()
                        },
                    ));
                }
            }
        }
    }

    if successful_groups == 0 {
        return match first_err {
            Some(err) => Err(err),
            None => Ok(snapshot(state).await),
        };
    }

    let machines = {
        let mut cache = state.machines.lock().await;
        for (account_id, endpoint, load) in updates {
            // Keep the last good reading if this round failed for a machine.
            let key = (account_id, endpoint);
            if load.error.is_some() {
                if let Some(prev) = cache.loads.get_mut(&key) {
                    prev.error = load.error;
                    continue;
                }
            }
            cache.loads.insert(key, load);
        }
        let loads = cache.loads.clone();
        for m in cache.last.iter_mut() {
            m.load = loads
                .get(&(m.account_id.clone(), m.id.clone()))
                .cloned();
        }
        cache.last.clone()
    };
    state.emit_machines(&machines).await;
    Ok(snapshot(state).await)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KernelHealResult {
    Ok {
        kernel_id: String,
        live_count: usize,
    },
    Pinned {
        kernel_id: String,
        live_count: usize,
        reaped: usize,
    },
    Cleared,
    Clean,
    Skipped,
}

pub(crate) fn parse_heal_output(stdout: &str) -> Option<KernelHealResult> {
    for line in stdout.lines() {
        let Some(rest) = line.trim().strip_prefix("DASH_HEAL ") else {
            continue;
        };
        let parts: Vec<&str> = rest.split_whitespace().collect();
        match parts.as_slice() {
            ["ok", kernel_id, count] => {
                let live_count = count.parse().unwrap_or(1);
                return Some(KernelHealResult::Ok {
                    kernel_id: (*kernel_id).to_string(),
                    live_count,
                });
            }
            ["pinned", kernel_id, count, reaped] => {
                return Some(KernelHealResult::Pinned {
                    kernel_id: (*kernel_id).to_string(),
                    live_count: count.parse().unwrap_or(1),
                    reaped: reaped.parse().unwrap_or(0),
                });
            }
            ["cleared", ..] => return Some(KernelHealResult::Cleared),
            ["clean", ..] => return Some(KernelHealResult::Clean),
            ["skipped", ..] => return Some(KernelHealResult::Skipped),
            _ => {}
        }
    }
    None
}

/// Best-effort pre-exec kernel heal: ensures `colab`'s stored `kernel_id` points to a live kernel
/// (or is cleared if none exist) before worker setup or `colab exec` runs, preventing
/// `colab_cli 0.8.0` from spawning a new unrecorded kernel on every call after a container recycle.
pub async fn heal_session_kernel(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
) {
    match run_helper(state, &["dash-heal-kernel", session_name], 20).await {
        Ok((true, stdout, _)) => match parse_heal_output(&stdout) {
            Some(KernelHealResult::Pinned {
                kernel_id,
                live_count,
                reaped,
            }) => {
                state
                    .push_log(
                        service,
                        LogLevel::Info,
                        format!(
                            "Pinned live kernel `{kernel_id}` for `{session_name}` ({live_count} live, reaped {reaped} orphan(s))."
                        ),
                    )
                    .await;
            }
            Some(KernelHealResult::Cleared) => {
                state
                    .push_log(
                        service,
                        LogLevel::Info,
                        format!(
                            "Cleared stale kernel_id for `{session_name}` (0 live kernels); next exec will pin a fresh kernel."
                        ),
                    )
                    .await;
            }
            _ => {}
        },
        Ok((false, stdout, stderr)) => {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim()
            } else {
                stdout.trim()
            };
            let tail = detail.lines().last().unwrap_or("unknown error");
            state
                .push_log(
                    service,
                    LogLevel::Warn,
                    format!("Kernel heal pre-check for `{session_name}` exited non-zero: {tail}"),
                )
                .await;
        }
        Err(err) => {
            state
                .push_log(
                    service,
                    LogLevel::Warn,
                    format!("Kernel heal pre-check for `{session_name}` skipped: {err}"),
                )
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sess(name: &str, endpoint: Option<&str>, hw: &str) -> LiveSessionInfo {
        LiveSessionInfo {
            name: name.to_string(),
            endpoint: endpoint.map(str::to_string),
            hardware: Some(hw.to_string()),
            shape: Some("Standard".into()),
            variant: Some("GPU".into()),
        }
    }

    fn test_account_record(id: &str) -> crate::accounts::AccountRecord {
        crate::accounts::AccountRecord {
            id: id.to_string(),
            email: format!("{id}@example.com"),
            label: id.to_string(),
            added_at: "2026-12-18T00:00:00Z".to_string(),
            reauth_required: false,
            last_usage: None,
        }
    }

    #[tokio::test]
    async fn snapshot_exposes_account_metadata_and_all_account_machines() {
        let state = AppState::new(crate::config::AppConfig::default());
        state
            .upsert_account_record(test_account_record("acc_a"), true)
            .await
            .unwrap();
        state
            .upsert_account_record(test_account_record("acc_b"), false)
            .await
            .unwrap();
        ingest_listings(
            &state,
            vec![
                AccountSessions {
                    account_id: Some("acc_a".into()),
                    result: Ok(vec![sess("ball2", Some("ep-a"), "L4")]),
                },
                AccountSessions {
                    account_id: Some("acc_b".into()),
                    result: Ok(vec![sess("?", Some("ep-b"), "T4")]),
                },
            ],
        )
        .await;

        let snap = snapshot(&state).await;
        assert_eq!(snap.account_id.as_deref(), Some("acc_a"));
        assert_eq!(snap.accounts.len(), 2);
        assert!(snap.accounts.iter().any(|a| a.id == "acc_a" && a.is_active));
        assert!(snap.accounts.iter().any(|a| a.id == "acc_b" && !a.is_active));
        assert_eq!(snap.machines.len(), 2);
        assert!(snap.machines.iter().any(|m| m.id == "ep-a" && m.account_id.as_deref() == Some("acc_a")));
        assert!(snap.machines.iter().any(|m| m.id == "ep-b" && m.account_id.as_deref() == Some("acc_b")));

        // Removing a cached account only drops that account's machines and metadata.
        forget_account(&state, "acc_b").await;
        let snap = snapshot(&state).await;
        assert_eq!(snap.machines.len(), 1);
        assert_eq!(snap.machines[0].id, "ep-a");
    }

    #[tokio::test]
    async fn stopping_a_non_active_account_machine_is_rejected_as_read_only() {
        let state = AppState::new(crate::config::AppConfig::default());
        state
            .upsert_account_record(test_account_record("acc_a"), true)
            .await
            .unwrap();
        state
            .upsert_account_record(test_account_record("acc_b"), false)
            .await
            .unwrap();
        let err = stop_machine(&state, "ep-b", Some("acc_b".into()))
            .await
            .unwrap_err();
        assert!(err.contains("read-only"), "{err}");
    }

    #[test]
    fn requested_machines_are_dashboard_machines_without_a_service() {
        let (n, o, s) = classify(&sess("colabdash-machine-ab12cd", Some("ep9"), "L4"));
        assert_eq!(
            (n.as_deref(), o, s),
            (Some("colabdash-machine-ab12cd"), MachineOrigin::Dashboard, None)
        );
    }

    #[test]
    fn adoption_accepts_idle_machines_that_fit_the_model() {
        use crate::config::GpuType;
        let live = vec![
            sess("colabdash-machine-ab12cd", Some("ep-spare"), "A100"),
            sess("ball2", Some("ep-cli"), "L4"),
            sess("?", Some("ep-browser"), "T4"),
            sess("colabdash-flux", Some("ep-flux"), "H100"),
        ];
        // A requested machine, a CLI session and a browser runtime can all be taken over.
        let t = check_adoptable(&live, ServiceId::QwenVl, "ep-spare", 20.0).unwrap();
        assert_eq!((t.gpu, t.endpoint.as_deref()), (GpuType::A100, Some("ep-spare")));
        let t = check_adoptable(&live, ServiceId::QwenVl, "ep-cli", 18.0).unwrap();
        assert_eq!((t.gpu, t.endpoint.as_deref()), (GpuType::L4, Some("ep-cli")));
        let t = check_adoptable(&live, ServiceId::TtsTr, "ep-browser", 4.0).unwrap();
        assert_eq!(t.gpu, GpuType::T4);
        // The service's own session needs no renaming.
        let t = check_adoptable(&live, ServiceId::Flux, "ep-flux", 34.0).unwrap();
        assert_eq!((t.gpu, t.endpoint), (GpuType::H100, None));
    }

    #[test]
    fn adoption_refuses_small_foreign_missing_and_duplicate_machines() {
        let live = vec![
            sess("ball2", Some("ep-cli"), "L4"),
            sess("colabdash-flux", Some("ep-flux"), "H100"),
            sess("cpu-box", Some("ep-cpu"), "CPU"),
        ];
        let err = |svc, id: &str, vram| check_adoptable(&live, svc, id, vram).unwrap_err();
        assert!(err(ServiceId::QwenVl, "ep-cli", 34.0).contains("too small"));
        assert!(err(ServiceId::QwenVl, "ep-flux", 20.0).contains("belongs to the flux service"));
        assert!(err(ServiceId::QwenVl, "ep-gone", 20.0).contains("no longer active"));
        assert!(err(ServiceId::QwenVl, "ep-cpu", 1.0).contains("no supported GPU"));
        // Flux already has its own VM: it cannot take a second machine.
        assert!(err(ServiceId::Flux, "ep-cli", 12.0).contains("already has its own VM"));
    }

    #[test]
    fn free_vram_comes_from_the_first_gpu_sample() {
        let load = |used: Option<f64>, total: Option<f64>| MachineLoad {
            gpus: vec![GpuLoad { mem_used_mb: used, mem_total_mb: total, ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(free_vram_gb(&load(Some(1024.0), Some(23552.0))), Some(22.0));
        assert_eq!(free_vram_gb(&load(Some(30000.0), Some(23552.0))), Some(0.0));
        assert_eq!(free_vram_gb(&load(None, Some(23552.0))), None);
        assert_eq!(free_vram_gb(&MachineLoad::default()), None);
    }

    #[test]
    fn helper_result_is_the_last_dash_result_word() {
        assert_eq!(parse_helper_result("noise\nDASH_RESULT adopted\n").as_deref(), Some("adopted"));
        assert_eq!(parse_helper_result("DASH_RESULT name_taken").as_deref(), Some("name_taken"));
        assert_eq!(parse_helper_result("Traceback ..."), None);
    }

    #[test]
    fn adopt_helper_never_prints_the_runtime_token() {
        let start = HELPER_PY.find("def _dash_adopt").unwrap();
        let end = HELPER_PY[start..].find("def _probe_one").unwrap() + start;
        let body = &HELPER_PY[start..end];
        for line in body.lines().filter(|l| l.contains("typer.echo")) {
            assert!(!line.contains("token"), "{line}");
        }
    }

    #[test]
    fn classifies_dashboard_cli_and_external_sessions() {
        let (n, o, s) = classify(&sess("colabdash-flux", Some("ep1"), "L4"));
        assert_eq!((n.as_deref(), o, s), (Some("colabdash-flux"), MachineOrigin::Dashboard, Some(ServiceId::Flux)));
        let (n, o, s) = classify(&sess("ball2", Some("ep2"), "L4"));
        assert_eq!((n.as_deref(), o, s), (Some("ball2"), MachineOrigin::Cli, None));
        let (n, o, s) = classify(&sess("?", Some("ep3"), "T4"));
        assert_eq!((n, o, s), (None, MachineOrigin::External, None));
    }

    #[test]
    fn build_machines_keeps_first_seen_and_sorts_by_origin() {
        let t0 = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let t1 = t0 + chrono::Duration::minutes(5);
        let mut seen = HashMap::new();
        let first = build_machines(
            Some("acc_a"),
            &[sess("?", Some("ext-1"), "A100")],
            &mut seen,
            t0,
        );
        assert_eq!(first[0].first_seen_at, t0);
        assert_eq!(first[0].account_id.as_deref(), Some("acc_a"));
        assert!(first[0].can_stop);

        let second = build_machines(
            Some("acc_a"),
            &[sess("?", Some("ext-1"), "A100"), sess("colabdash-qwen_vl", Some("d-1"), "L4")],
            &mut seen,
            t1,
        );
        assert_eq!(second[0].origin, MachineOrigin::Dashboard);
        assert_eq!(second[1].id, "ext-1");
        assert_eq!(second[1].first_seen_at, t0, "first-seen must survive refreshes");

        let third = build_machines(Some("acc_a"), &[], &mut seen, t1);
        assert!(third.is_empty());
    }

    #[test]
    fn cache_keeps_accounts_isolated_and_forgets_only_the_replenished_account() {
        let t0 = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let t1 = t0 + chrono::Duration::minutes(5);
        let mut cache = MachinesCache::default();
        apply_account_sessions(
            &mut cache,
            Some("acc_a".into()),
            Ok(vec![sess("?", Some("same-id"), "L4")]),
            t0,
        );
        apply_account_sessions(
            &mut cache,
            Some("acc_b".into()),
            Ok(vec![sess("?", Some("same-id"), "L4")]),
            t0,
        );
        assert_eq!(cache.last.len(), 2);
        assert!(cache.last.iter().any(|m| m.account_id.as_deref() == Some("acc_a")));
        assert!(cache.last.iter().any(|m| m.account_id.as_deref() == Some("acc_b")));

        apply_account_sessions(
            &mut cache,
            Some("acc_a".into()),
            Ok(vec![sess("?", Some("a-new"), "T4")]),
            t1,
        );
        assert_eq!(cache.last.iter().filter(|m| m.account_id.as_deref() == Some("acc_a")).count(), 1);
        assert_eq!(cache.last.iter().filter(|m| m.account_id.as_deref() == Some("acc_b")).count(), 1);
        assert!(cache.last.iter().any(|m| m.account_id.as_deref() == Some("acc_b") && m.id == "same-id"));

        // A transient error keeps the previous machines for that account.
        apply_account_sessions(&mut cache, Some("acc_a".into()), Err("boom".into()), t1);
        assert_eq!(cache.last.iter().filter(|m| m.account_id.as_deref() == Some("acc_a")).count(), 1);
        assert_eq!(cache.error.as_deref(), Some("boom"));

        // An empty successful listing clears only that account.
        apply_account_sessions(&mut cache, Some("acc_a".into()), Ok(vec![]), t1);
        assert_eq!(cache.last.iter().filter(|m| m.account_id.as_deref() == Some("acc_a")).count(), 0);
        assert_eq!(cache.last.iter().filter(|m| m.account_id.as_deref() == Some("acc_b")).count(), 1);
        assert_eq!(cache.error, None);
    }

    #[test]
    fn external_without_valid_endpoint_cannot_be_stopped() {
        let mut seen = HashMap::new();
        let m = build_machines(
            Some("acc_a"),
            &[sess("?", Some("bad endpoint;rm"), "T4")],
            &mut seen,
            Utc::now(),
        );
        assert!(!m[0].can_stop);
        assert!(is_valid_endpoint("gpu-l4-s-ass1a0-1ah2ojz5du96i"));
        assert!(!is_valid_endpoint(""));
        assert!(!is_valid_endpoint("a/b"));
    }

    #[test]
    fn interprets_unassign_helper_output() {
        assert!(interpret_unassign_output(true, "DASH_RESULT unassigned\n", "").is_ok());
        let nf = interpret_unassign_output(false, "DASH_RESULT not_found\n", "").unwrap_err();
        assert!(nf.contains("no longer assigned"));
        let err = interpret_unassign_output(false, "", "Traceback\nModuleNotFoundError: colab_cli").unwrap_err();
        assert!(err.contains("ModuleNotFoundError"));
    }

    #[test]
    fn parses_probe_output_success_and_errors() {
        let now = Utc::now();
        // Shape captured from `GET /api/colab/resources` on a live L4 runtime (08.12).
        let out = concat!(
            "DASH_PROBE gpu-l4-a {\"memory\": {\"totalBytes\": 56863301632, \"freeBytes\": 39452549120}, ",
            "\"disks\": [{\"filesystem\": {\"label\": \"kernel\", \"totalBytes\": 253055008768, \"usedBytes\": 9023508480}}], ",
            "\"gpus\": [{\"name\": \"NVIDIA L4\", \"memoryUsedBytes\": 4123000832, \"memoryTotalBytes\": 24152899584, ",
            "\"gpuUtilization\": 0.11, \"memoryUtilization\": 0.03, \"everUsed\": true}]}\n",
            "DASH_PROBE_ERR gpu-t4-b resources endpoint returned HTTP 502\n",
            "[colab] unrelated banner line\n",
        );
        let loads = parse_probe_output(out, now);
        assert_eq!(loads.len(), 2);
        let a = &loads["gpu-l4-a"];
        assert_eq!(a.gpus.len(), 1);
        assert_eq!(a.gpus[0].name.as_deref(), Some("NVIDIA L4"));
        assert_eq!(a.gpus[0].util_pct, Some(11.0));
        assert_eq!(a.gpus[0].mem_used_mb, Some(3932.0));
        assert_eq!(a.gpus[0].mem_total_mb, Some(23034.0));
        assert_eq!(a.ram_total_gb, Some(53.0));
        assert_eq!(a.ram_used_gb, Some(16.2));
        assert_eq!(a.disk_used_gb, Some(9.0));
        assert_eq!(a.disk_total_gb, Some(253.1));
        assert_eq!(a.cpu_pct, None);
        assert_eq!(a.uptime_secs, None);
        assert!(a.error.is_none());
        assert!(loads["gpu-t4-b"].error.as_deref().unwrap().contains("HTTP 502"));
    }

    #[test]
    fn probe_payload_tolerates_missing_sections() {
        let l = parse_probe_payload(r#"{"gpus": [{"name": "Tesla T4", "gpuUtilization": 1.7}]}"#, Utc::now()).unwrap();
        assert_eq!(l.gpus[0].util_pct, Some(100.0));
        assert_eq!(l.gpus[0].mem_total_mb, None);
        assert_eq!(l.ram_total_gb, None);
        assert_eq!(l.disk_total_gb, None);
        let cpu_only = parse_probe_payload(r#"{"memory": {"totalBytes": 1073741824, "freeBytes": 0}, "disks": []}"#, Utc::now()).unwrap();
        assert!(cpu_only.gpus.is_empty());
        assert_eq!(cpu_only.ram_used_gb, Some(1.0));
        assert!(parse_probe_payload("not json", Utc::now()).is_err());
        assert!(parse_probe_payload("[]", Utc::now()).is_err());
    }

    #[test]
    fn probe_targets_includes_all_machines_with_valid_endpoints_grouped_by_account() {
        let mut seen = HashMap::new();
        let mut machines = build_machines(
            Some("acc_a"),
            &[
                sess("colabdash-flux", Some("own-1"), "L4"),
                sess("hs-l4", Some("cli-1"), "L4"),
                sess("?", Some("ext-1"), "L4"),
                sess("colabdash-qwen_vl", None, "A100"),
                sess("?", Some("bad endpoint;rm"), "T4"),
            ],
            &mut seen,
            Utc::now(),
        );
        machines.extend(build_machines(
            Some("acc_b"),
            &[sess("?", Some("b-ext-1"), "T4"), sess("?", Some("ext-1"), "L4")],
            &mut seen,
            Utc::now(),
        ));
        assert_eq!(
            probe_targets(&machines),
            vec![
                (Some("acc_a".to_string()), "own-1".to_string()),
                (Some("acc_a".to_string()), "cli-1".to_string()),
                (Some("acc_a".to_string()), "ext-1".to_string()),
                (Some("acc_b".to_string()), "b-ext-1".to_string()),
                (Some("acc_b".to_string()), "ext-1".to_string()),
            ]
        );
        assert_eq!(
            group_probe_targets(&machines),
            vec![
                (
                    Some("acc_a".to_string()),
                    vec!["own-1".to_string(), "cli-1".to_string(), "ext-1".to_string()]
                ),
                (
                    Some("acc_b".to_string()),
                    vec!["b-ext-1".to_string(), "ext-1".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn helper_py_uses_zero_kernel_http_endpoints() {
        assert!(!HELPER_PY.contains("ColabRuntime"));
        assert!(!HELPER_PY.contains("execute_code"));
        assert!(!HELPER_PY.contains("shutdown_kernel"));
        assert!(!HELPER_PY.contains("POST"));
        assert!(HELPER_PY.contains("/api/colab/resources"));
        assert!(HELPER_PY.contains("dash-heal-kernel"));
        assert!(HELPER_PY.contains("/api/kernels"));
    }

    #[test]
    fn parses_heal_kernel_output() {
        assert_eq!(
            parse_heal_output("banner\nDASH_HEAL ok k-123 1\n"),
            Some(KernelHealResult::Ok {
                kernel_id: "k-123".into(),
                live_count: 1,
            })
        );
        assert_eq!(
            parse_heal_output("DASH_HEAL pinned k-live 3 2\n"),
            Some(KernelHealResult::Pinned {
                kernel_id: "k-live".into(),
                live_count: 3,
                reaped: 2,
            })
        );
        assert_eq!(parse_heal_output("DASH_HEAL cleared 0\n"), Some(KernelHealResult::Cleared));
        assert_eq!(parse_heal_output("DASH_HEAL clean 0\n"), Some(KernelHealResult::Clean));
        assert_eq!(parse_heal_output("DASH_HEAL skipped no_session\n"), Some(KernelHealResult::Skipped));
        assert_eq!(parse_heal_output("unrelated\n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn dash_heal_kernel_pins_live_kernel_reaps_orphans_and_clears_when_empty() {
        let Ok(py) = which_python3() else { return };
        let dir = std::env::temp_dir().join(format!("cd-heal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let helper_path = dir.join("helper.py");
        std::fs::write(&helper_path, HELPER_PY).unwrap();

        let runner = r#"
import http.server, json, os, sys, threading, types

deleted = []
kernels_payload = []

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/api/kernels":
            body = json.dumps(kernels_payload).encode()
            self.send_response(200)
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_response(404)
            self.end_headers()
    def do_DELETE(self):
        deleted.append(self.path)
        self.send_response(204)
        self.end_headers()
    def log_message(self, *args):
        pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
port = srv.server_address[1]
threading.Thread(target=srv.serve_forever, daemon=True).start()

# Provide lightweight stubs for typer, colab_cli, and (if absent) requests.
try:
    import requests as _req  # noqa: F401
except ImportError:
    import urllib.request, urllib.error
    req_mod = types.ModuleType("requests")
    class _Resp:
        def __init__(self, status, text):
            self.status_code = status
            self.ok = 200 <= status < 300
            self.text = text
        def raise_for_status(self):
            if not self.ok:
                raise RuntimeError(f"HTTP {self.status_code}")
    def _do(method, url, headers=None, timeout=None):
        req = urllib.request.Request(url, headers=headers or {}, method=method)
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return _Resp(r.status, r.read().decode())
    req_mod.get = lambda u, headers=None, timeout=None: _do("GET", u, headers, timeout)
    req_mod.delete = lambda u, headers=None, timeout=None: _do("DELETE", u, headers, timeout)
    sys.modules["requests"] = req_mod

typer_mod = types.ModuleType("typer")
cmds = {}
class _App:
    def command(self, name=None, hidden=False):
        def dec(fn):
            cmds[name or fn.__name__] = fn
            return fn
        return dec
    def __call__(self):
        pass
typer_mod.Argument = lambda default=None: default
typer_mod.echo = lambda msg: print(msg)
typer_mod.Exit = SystemExit
sys.modules["typer"] = typer_mod

class _Sess:
    def __init__(self, url, token, kernel_id, session_id):
        self.url = url
        self.token = token
        self.kernel_id = kernel_id
        self.session_id = session_id

sess = _Sess(f"http://127.0.0.1:{port}", "tok-1", "k-old", "s-old")
saved = []
class _Store:
    def get(self, name):
        return sess if name == "colabdash-qwen_vl" else None
    def add(self, s):
        saved.append((s.kernel_id, s.session_id))
    def list(self):
        return {}

state_obj = types.SimpleNamespace(store=_Store(), client=types.SimpleNamespace(list_assignments=lambda: []))
colab_cli = types.ModuleType("colab_cli")
colab_cli_cli = types.ModuleType("colab_cli.cli")
colab_cli_cli.app = _App()
colab_cli_common = types.ModuleType("colab_cli.common")
colab_cli_common.state = state_obj
sys.modules["colab_cli"] = colab_cli
sys.modules["colab_cli.cli"] = colab_cli_cli
sys.modules["colab_cli.common"] = colab_cli_common

helper_path = sys.argv[1]
sys.argv = ["colab"]
with open(helper_path) as f:
    exec(compile(f.read(), helper_path, "exec"), {"__name__": "__main__"})

# Case 1: stale kernel_id; live active kernel + orphan 0-connection kernel -> pins live and reaps orphan
kernels_payload = [
    {"id": "k-orphan", "execution_state": "idle", "connections": 0, "last_activity": "2026-12-08T10:00:00Z"},
    {"id": "k-live", "execution_state": "idle", "connections": 1, "last_activity": "2026-12-08T10:05:00Z"},
]
cmds["dash-heal-kernel"]("colabdash-qwen_vl")
assert sess.kernel_id == "k-live", sess.kernel_id
assert sess.session_id is None
assert deleted == ["/api/kernels/k-orphan"], deleted

# Case 2: stale kernel_id; 0 live kernels -> clears kernel_id and session_id
sess.kernel_id = "k-gone"
sess.session_id = "s-gone"
kernels_payload = []
cmds["dash-heal-kernel"]("colabdash-qwen_vl")
assert sess.kernel_id is None and sess.session_id is None

srv.shutdown()
"#;
        let out = std::process::Command::new(&py)
            .args(["-c", runner, helper_path.to_str().unwrap()])
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "python helper heal test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("DASH_HEAL pinned k-live 2 1"), "{stdout}");
        assert!(stdout.contains("DASH_HEAL cleared 0"), "{stdout}");
    }

    #[test]
    fn parses_zero_kernel_probe_payload() {
        let now = Utc::now();
        let l = parse_probe_payload(
            r#"{"gpus": [["NVIDIA L4", 37.0, 1160.0, 23034.0, null, null]], "mem_kb": [55530568, 51537504], "disk": [3206336512, 253055008768], "uptime": 1363.2}"#,
            now,
        )
        .unwrap();
        assert_eq!(l.gpus.len(), 1);
        assert_eq!(l.gpus[0].name.as_deref(), Some("NVIDIA L4"));
        assert_eq!(l.gpus[0].util_pct, Some(37.0));
        assert_eq!(l.gpus[0].mem_used_mb, Some(1160.0));
        assert_eq!(l.gpus[0].mem_total_mb, Some(23034.0));
        assert_eq!(l.gpus[0].temp_c, None);
        assert_eq!(l.cpu_pct, None);
        assert_eq!(l.ram_total_gb, Some(53.0));
        assert_eq!(l.disk_total_gb, Some(253.1));
        assert_eq!(l.uptime_secs, Some(1363.2));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unassign_command_runs_helper_via_shebang_python_with_auth_flags() {
        use std::os::unix::fs::PermissionsExt;
        let Ok(py) = which_python3() else { return };
        let dir = std::env::temp_dir().join(format!("cd-unassign-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_bin = dir.join("colab");
        std::fs::write(&fake_bin, format!("#!{py}\nprint('unused')\n")).unwrap();
        std::fs::set_permissions(&fake_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = ColabAccountContext {
            account_id: "acc".into(),
            authorized_user_path: dir.join("authorized_user.json"),
            sessions_path: dir.join("sessions.json"),
        };
        let invoker = ColabInvoker::Native(fake_bin);
        let mut cmd = build_helper_command(&invoker, Some(&ctx), &["dash-unassign", "ep-123"]).unwrap();
        // Replace the helper with a probe that echoes argv and the credentials env var.
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(b"import os, sys\nprint(sys.argv[1:], os.environ.get('GOOGLE_APPLICATION_CREDENTIALS'))\n")
            .await
            .unwrap();
        drop(stdin);
        let out = child.wait_with_output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("'--auth', 'adc', '--config'"), "{text}");
        assert!(text.contains("'dash-unassign', 'ep-123'"), "{text}");
        assert!(text.contains("authorized_user.json"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn which_python3() -> Result<String, ()> {
        let out = std::process::Command::new("sh")
            .args(["-c", "command -v python3"])
            .output()
            .map_err(|_| ())?;
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if p.is_empty() { Err(()) } else { Ok(p) }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_timeout_kills_its_whole_process_group() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        // `colab` resolves to a mock whose shebang interpreter is a hanging shell script that
        // leaves a descendant behind; the real CLI and its Python are never touched.
        let guard = MockColabPathGuard::new("#!/bin/sh\nexit 0\n");
        let fake_py = guard.dir.join("fake-interp");
        let pid_file = guard.dir.join("descendant.pid");
        std::fs::write(
            &fake_py,
            format!(
                // Only the helper call (`<interp> -`, script on stdin) hangs and records its
                // descendant; anything else resolving the mock `colab` meanwhile (a parallel
                // `colab version` probe) exits at once and cannot overwrite the pid file.
                "#!/bin/sh\n[ \"$1\" = - ] || exit 0\nsleep 30 &\necho $! > '{}'\nsleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_py, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            guard.dir.join("colab"),
            format!("#!{}\n", fake_py.display()),
        )
        .unwrap();

        let state = AppState::new(crate::config::AppConfig::default());
        let res = tokio::time::timeout(
            Duration::from_secs(10),
            run_helper(&state, &["dash-unassign", "ep-1"], 1),
        )
        .await
        .expect("helper call must be bounded by its timeout");
        assert!(res.unwrap_err().contains("timed out"));
        assert!(
            state.child_pgids.lock().unwrap().is_empty(),
            "timed-out helper must be removed from the shutdown pgid registry"
        );

        let descendant: u32 = std::fs::read_to_string(&pid_file)
            .expect("fake interpreter should have started")
            .trim()
            .parse()
            .unwrap();
        // A killed descendant can linger as a zombie until its reaper runs, and `kill -0`
        // succeeds on zombies: poll, and count state Z as dead.
        let is_running = |pid: u32| match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .is_some_and(|state| state != "Z" && state != "X"),
            Err(_) => false,
        };
        let mut alive = true;
        for _ in 0..50 {
            alive = is_running(descendant);
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if alive {
            let _ = std::process::Command::new("kill").arg(descendant.to_string()).status();
        }
        assert!(!alive, "timed-out helper left descendant {descendant} running");
    }
}
