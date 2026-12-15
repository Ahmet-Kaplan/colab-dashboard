import type {
  ColabAccountSummary,
  DashboardState,
  DriveConnectionState,
  UsageSnapshot,
} from '../types/api';

// Pure state transitions for the dashboard snapshot, shared by live events and IPC replies.

function usageTimestampMs(u: UsageSnapshot | null | undefined): number {
  if (!u) return 0;
  return Date.parse(u.last_refreshed_at ?? u.last_updated_at ?? '') || 0;
}

export function emptyUsageSnapshot(accountId: string | null = null): UsageSnapshot {
  return {
    balance_cu: null,
    usage_rate_per_hour: null,
    active_assignments: 0,
    session_cu_spent: 0,
    daily_cu_spent: 0,
    daily_date: '',
    last_updated_at: null,
    last_refreshed_at: null,
    account_id: accountId,
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
  };
}

export function resolveAccountsUpdateState(
  prev: DashboardState,
  rawAccounts: ColabAccountSummary[]
): Pick<DashboardState, 'accounts' | 'active_account_id' | 'usage'> {
  const list = Array.isArray(rawAccounts) ? rawAccounts : [];
  const active = list.find((a) => a.is_active) ?? null;

  let nextUsage = prev.usage;
  let preservePrevUsageOnActiveRow = false;

  if (!active) {
    nextUsage = prev.active_account_id != null ? emptyUsageSnapshot() : prev.usage;
  } else if (active.id !== prev.active_account_id) {
    nextUsage = active.usage ?? emptyUsageSnapshot(active.id);
  } else if (
    active.usage != null &&
    (usageTimestampMs(active.usage) >= usageTimestampMs(prev.usage) ||
      prev.usage.account_id !== active.id)
  ) {
    nextUsage = active.usage;
  } else if (active.usage != null && prev.usage.account_id === active.id) {
    preservePrevUsageOnActiveRow = true;
  }

  const nextAccounts = preservePrevUsageOnActiveRow
    ? list.map((acc) => (acc.id === active?.id ? { ...acc, usage: prev.usage } : acc))
    : list;

  return {
    accounts: nextAccounts,
    active_account_id: active?.id ?? null,
    usage: nextUsage,
  };
}

export function buildRouterUrls(port: number) {
  return {
    api_base_url: `http://127.0.0.1:${port}/v1`,
    openai_base_url: `http://127.0.0.1:${port}/openai/v1`,
    anthropic_base_url: `http://127.0.0.1:${port}/anthropic`,
  };
}

export function normalizeDashboardState(raw: DashboardState): DashboardState {
  const port = raw.config?.api_port ?? 8765;
  const fallback = buildRouterUrls(port);
  return {
    ...raw,
    api_base_url: raw.api_base_url || fallback.api_base_url,
    openai_base_url: raw.openai_base_url || fallback.openai_base_url,
    anthropic_base_url: raw.anthropic_base_url || fallback.anthropic_base_url,
    drive_status: raw.drive_status ?? 'disabled',
    drive_auth_url: raw.drive_auth_url ?? null,
    drive_error: raw.drive_error ?? null,
    drive_cache_path: raw.drive_cache_path ?? raw.config.drive_cache_path,
    accounts: Array.isArray(raw.accounts) ? raw.accounts : [],
    active_account_id: raw.active_account_id ?? null,
  };
}

/** Applies a usage snapshot (live `usage-updated` or a manual refresh) to its account row. */
export function applyUsageUpdate(prev: DashboardState, usage: UsageSnapshot): DashboardState {
  const targetId = usage.account_id ?? prev.active_account_id ?? null;
  const accounts = (prev.accounts ?? []).map((acc) =>
    (targetId && acc.id === targetId) || (!targetId && acc.is_active)
      ? { ...acc, usage }
      : acc
  );
  const isForActiveAccount =
    !usage.account_id || usage.account_id === prev.active_account_id;
  return {
    ...prev,
    usage: isForActiveAccount ? usage : prev.usage,
    accounts,
  };
}

/**
 * Merges a Drive connection update; optional fields keep their previous value when absent.
 * A missing update (null/undefined from an older or stubbed backend) leaves the state unchanged
 * rather than crashing the whole window.
 */
export function applyDriveState(
  prev: DashboardState,
  drive: DriveConnectionState | null | undefined
): DashboardState {
  if (!drive || typeof drive !== 'object') return prev;
  return {
    ...prev,
    drive_status: drive.drive_status,
    drive_auth_url: drive.drive_auth_url,
    drive_error: drive.drive_error,
    drive_cache_path: drive.drive_cache_path,
    drive_account_email: drive.drive_account_email ?? prev.drive_account_email ?? null,
    drive_used_gb: drive.drive_used_gb ?? prev.drive_used_gb ?? null,
    drive_total_gb: drive.drive_total_gb ?? prev.drive_total_gb ?? null,
    drive_cache_used_gb: drive.drive_cache_used_gb ?? prev.drive_cache_used_gb ?? null,
    drive_persistent_configured:
      drive.drive_persistent_configured ?? prev.drive_persistent_configured ?? false,
    drive_client_reauth_needed:
      drive.drive_client_reauth_needed ?? prev.drive_client_reauth_needed ?? false,
    drive_auth_auto_detect:
      drive.drive_status === 'auth_required'
        ? (drive.drive_auth_auto_detect ?? prev.drive_auth_auto_detect ?? null)
        : null,
  };
}

/** The Drive connection view of a dashboard snapshot, with defaults for missing fields. */
export function driveConnectionOf(state: DashboardState): DriveConnectionState {
  return {
    drive_status: state.drive_status ?? 'disabled',
    drive_auth_url: state.drive_auth_url ?? null,
    drive_error: state.drive_error ?? null,
    drive_cache_path: state.drive_cache_path ?? state.config.drive_cache_path,
    drive_account_email: state.drive_account_email ?? null,
    drive_used_gb: state.drive_used_gb ?? null,
    drive_total_gb: state.drive_total_gb ?? null,
    drive_cache_used_gb: state.drive_cache_used_gb ?? null,
    drive_persistent_configured: state.drive_persistent_configured ?? false,
    drive_client_reauth_needed: state.drive_client_reauth_needed ?? false,
    drive_auth_auto_detect:
      state.drive_status === 'auth_required' ? (state.drive_auth_auto_detect ?? null) : null,
  };
}
