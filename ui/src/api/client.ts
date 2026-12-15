import {
  invoke as tauriInvoke,
  type InvokeArgs,
  type InvokeOptions,
} from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { toBackendError } from './backendError';
import type {
  ColabAccountSummary,
  DriveConnectionState,
  LogEntry,
  MachineInfo,
  McpCallRecord,
  ServiceRuntimeState,
  UpdateCheckResult,
  UpdateProgressEvent,
  UsageSnapshot,
} from '../types/api';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

/**
 * Tauri `invoke` whose rejections carrying a backend error code (`{ code, message }`) are
 * rethrown as {@link BackendError}s, so callers keep reading `err.message` / `String(err)`.
 */
export async function invoke<T>(
  cmd: string,
  // Forward exactly the arguments given, like a direct `invoke` call.
  ...rest: [args?: InvokeArgs, options?: InvokeOptions]
): Promise<T> {
  try {
    return await tauriInvoke<T>(cmd, ...rest);
  } catch (err) {
    throw toBackendError(err);
  }
}

export function isTauriEnv(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauriEnv()) {
    await invoke<void>('open_external_url', { url });
    return;
  }
  if (typeof window !== 'undefined' && typeof window.open === 'function') {
    window.open(url, '_blank', 'noopener,noreferrer');
  }
}

export function buildAuthHeaders(apiKey?: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
  };
  if (apiKey && apiKey.trim().length > 0) {
    headers['Authorization'] = `Bearer ${apiKey.trim()}`;
  }
  return headers;
}

export type TrayDestructiveAction = 'kill_all' | 'quit';

export interface TrayConfirmRequest {
  action: TrayDestructiveAction;
}

export interface BackendEventHandlers {
  onServiceStateChanged?: (runtime: ServiceRuntimeState) => void;
  onUsageUpdated?: (usage: UsageSnapshot) => void;
  onDriveStateChanged?: (drive: DriveConnectionState) => void;
  onAccountsUpdated?: (accounts: ColabAccountSummary[]) => void;
  onLogAppended?: (entry: LogEntry) => void;
  onMcpActivityUpdated?: (record: McpCallRecord) => void;
  onMachinesUpdated?: (machines: MachineInfo[]) => void;
  onUpdateAvailable?: (info: UpdateCheckResult) => void;
  onUpdateProgress?: (progress: UpdateProgressEvent) => void;
  onNavigateTab?: (tab: string) => void;
  onTrayConfirmAction?: (request: TrayConfirmRequest) => void;
}

/** Backend event name for each handler, in subscription order (Rust `emit` names). */
const BACKEND_EVENTS: { [K in keyof BackendEventHandlers]-?: string } = {
  onServiceStateChanged: 'service-state-changed',
  onUsageUpdated: 'usage-updated',
  onDriveStateChanged: 'drive-state-changed',
  onAccountsUpdated: 'accounts-updated',
  onLogAppended: 'log-appended',
  onMcpActivityUpdated: 'mcp-activity-updated',
  onMachinesUpdated: 'machines-updated',
  onUpdateAvailable: 'update-available',
  onNavigateTab: 'navigate-tab',
  onUpdateProgress: 'update-progress',
  onTrayConfirmAction: 'tray-confirm-action',
};

export async function subscribeToBackendEvents(
  handlers: BackendEventHandlers
): Promise<() => void> {
  if (!isTauriEnv()) return () => {};

  const unlisteners: UnlistenFn[] = [];
  for (const key of Object.keys(BACKEND_EVENTS) as Array<keyof BackendEventHandlers>) {
    if (!handlers[key]) continue;
    unlisteners.push(
      await listen(BACKEND_EVENTS[key], (ev) => {
        (handlers[key] as ((payload: unknown) => void) | undefined)?.(ev.payload);
      })
    );
  }

  return () => {
    for (const fn of unlisteners) fn();
  };
}

export async function openMainDashboard(tab?: string): Promise<void> {
  if (!isTauriEnv()) {
    if (tab) {
      window.location.hash = '';
    }
    return;
  }
  await invoke<void>('open_main_dashboard', { tab: tab ?? null });
}

export async function confirmTrayQuit(): Promise<void> {
  if (!isTauriEnv()) return;
  await invoke<void>('confirm_tray_quit');
}
