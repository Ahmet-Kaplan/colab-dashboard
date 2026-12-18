import { Profiler } from 'react';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppConfig,
  ColabAccountSummary,
  ColabSetupStatus,
  DashboardState,
  DriveConnectionState,
  LogEntry,
  McpCallRecord,
  OAuthPendingInfo,
  UpdateCheckResult,
  UpdateProgressEvent,
  UsageSnapshot,
} from './types/api';

type ListenHandler = (event: { payload: unknown }) => void;

const { invokeMock, listeners } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listeners: new Map<string, ListenHandler>(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (eventName: string, handler: ListenHandler) => {
    listeners.set(eventName, handler);
    return () => {
      listeners.delete(eventName);
    };
  }),
}));

import { App, TOAST_DURATION_MS } from './App';
import { applyConfigPatch, type ConfigPatch } from './api/configPatch';
import { TUTORIAL_SHA } from './tour/tutorialSha';
import { translations } from './i18n/translations';

const translationsEn = translations.en;

function buildDashboard(overrides: Partial<DashboardState> = {}): DashboardState {
  const usageA: UsageSnapshot = {
    balance_cu: 98.4,
    usage_rate_per_hour: 0.0,
    active_assignments: 0,
    session_cu_spent: 0.0,
    daily_cu_spent: 1.6,
    daily_date: '2026-11-28',
    last_updated_at: '2026-11-28T12:00:00Z',
    last_refreshed_at: '2026-11-28T12:00:00Z',
    account_id: 'acc-a',
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
  };

  const usageB: UsageSnapshot = {
    ...usageA,
    balance_cu: 55.0,
    daily_cu_spent: 0.4,
    account_id: 'acc-b',
  };

  const accounts: ColabAccountSummary[] = [
    {
      id: 'acc-a',
      email: 'acca@example.com',
      label: 'Primary',
      added_at: '2026-11-28T10:00:00Z',
      is_active: true,
      usage: usageA,
    },
    {
      id: 'acc-b',
      email: 'accb@example.com',
      label: 'Secondary',
      added_at: '2026-11-28T11:00:00Z',
      is_active: false,
      usage: usageB,
    },
  ];

  return {
    config: {
      api_port: 8765,
      api_key: null,
      auto_wake: true,
      close_to_tray: true,
      hf_token: null,
      use_drive_cache: true,
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      daily_cu_limit: 50,
      session_cu_limit: 20,
      language: 'en',
      tutorial_completed: true,
      tutorial_sha: TUTORIAL_SHA,
      completed_tour_sections: ['dashboard', 'chat', 'flux', 'tts', 'mcp', 'logs', 'settings'],
      mcp_enabled: true,
      mcp_port: 8766,
      mcp_require_approval: false,
      services: {
        qwen_vl: {
          selected_model_id: 'qwen25-vl-7b',
          gpu: 'T4',
          high_mem: false,
          idle_timeout_minutes: 15,
          local_port: 18001,
        },
        flux: {
          selected_model_id: 'flux-1-dev-bnb-4bit',
          gpu: 'L4',
          high_mem: false,
          idle_timeout_minutes: 10,
          local_port: 18002,
        },
        tts_tr: {
          selected_model_id: 'coqui-xtts-v2-tr',
          gpu: 'T4',
          high_mem: false,
          idle_timeout_minutes: 15,
          local_port: 18003,
        },
        blender: {
          selected_model_id: 'blender-5.2-lts',
          gpu: 'L4',
          high_mem: false,
          idle_timeout_minutes: 15,
          local_port: 18004,
        },
      },
      custom_models: [],
    },
    services: {
      qwen_vl: {
        service: 'qwen_vl',
        status: 'sleeping',
        session_name: 'colabdash-qwen_vl',
        active_model_id: null,
        local_port: 18001,
        started_at: null,
        last_activity_at: null,
        error_message: null,
        tunnel_connected: false,
      },
      flux: {
        service: 'flux',
        status: 'sleeping',
        session_name: 'colabdash-flux',
        active_model_id: null,
        local_port: 18002,
        started_at: null,
        last_activity_at: null,
        error_message: null,
        tunnel_connected: false,
      },
      tts_tr: {
        service: 'tts_tr',
        status: 'sleeping',
        session_name: 'colabdash-tts_tr',
        active_model_id: null,
        local_port: 18003,
        started_at: null,
        last_activity_at: null,
        error_message: null,
        tunnel_connected: false,
      },
      blender: {
        service: 'blender',
        status: 'sleeping',
        session_name: 'colabdash-blender',
        active_model_id: null,
        local_port: 18004,
        started_at: null,
        last_activity_at: null,
        error_message: null,
        tunnel_connected: false,
      },
    },
    usage: usageA,
    catalog: [],
    api_base_url: 'http://127.0.0.1:8765/v1',
    drive_status: 'disabled',
    drive_auth_url: null,
    drive_error: null,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    accounts,
    active_account_id: 'acc-a',
    ...overrides,
  };
}

describe('App Tauri IPC & Live Events Integration', () => {
  let currentDashboard: DashboardState;
  let currentSetupStatus: ColabSetupStatus | null;

  beforeEach(() => {
    listeners.clear();
    window.__TAURI_INTERNALS__ = {};
    currentDashboard = buildDashboard();
    currentSetupStatus = null;

    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_dashboard_state':
          return structuredClone(currentDashboard);
        case 'check_colab_setup':
          return currentSetupStatus ? structuredClone(currentSetupStatus) : null;
        case 'save_config': {
          const nextCfg = args?.config as AppConfig;
          currentDashboard.config = structuredClone(nextCfg);
          currentDashboard.drive_cache_path = nextCfg.drive_cache_path;
          currentDashboard.drive_status = nextCfg.use_drive_cache ? 'configured' : 'disabled';
          return structuredClone(nextCfg);
        }
        case 'update_config': {
          const nextCfg = applyConfigPatch(currentDashboard.config, args?.patch as ConfigPatch);
          currentDashboard.config = structuredClone(nextCfg);
          currentDashboard.drive_cache_path = nextCfg.drive_cache_path;
          currentDashboard.drive_status = nextCfg.use_drive_cache ? 'configured' : 'disabled';
          return structuredClone(nextCfg);
        }
        case 'dismiss_onboarding': {
          const dismissed = typeof args?.dismissed === 'boolean' ? args.dismissed : true;
          currentDashboard.config.onboarding_dismissed = dismissed;
          return structuredClone(currentDashboard.config);
        }
        case 'start_service': {
          const sid = String(args?.service ?? 'qwen_vl') as keyof DashboardState['services'];
          currentDashboard.services[sid] = {
            ...currentDashboard.services[sid],
            status: 'running',
            tunnel_connected: true,
          };
          return structuredClone(currentDashboard);
        }
        case 'stop_service': {
          const sid = String(args?.service ?? 'qwen_vl') as keyof DashboardState['services'];
          currentDashboard.services[sid] = {
            ...currentDashboard.services[sid],
            status: 'sleeping',
            tunnel_connected: false,
            resources: null,
          };
          return structuredClone(currentDashboard);
        }
        case 'stop_services': {
          const list = Array.isArray(args?.services)
            ? (args.services as Array<keyof DashboardState['services']>)
            : [];
          for (const sid of list) {
            if (!currentDashboard.services[sid]) continue;
            currentDashboard.services[sid] = {
              ...currentDashboard.services[sid],
              status: 'sleeping',
              tunnel_connected: false,
              resources: null,
            };
          }
          return structuredClone(currentDashboard);
        }
        case 'kill_all_vms': {
          for (const sid of ['qwen_vl', 'flux', 'tts_tr'] as const) {
            currentDashboard.services[sid] = {
              ...currentDashboard.services[sid],
              status: 'sleeping',
              tunnel_connected: false,
              resources: null,
            };
          }
          return structuredClone(currentDashboard);
        }
        case 'sync_tutorial_sha':
          return structuredClone(currentDashboard.config);
        case 'get_logs':
          return [];
        case 'get_mcp_activity':
          return [];
        case 'refresh_usage': {
          const next: UsageSnapshot = {
            ...currentDashboard.usage,
            balance_cu: 111.5,
            last_refreshed_at: '2026-11-28T12:10:00Z',
          };
          currentDashboard.usage = next;
          return structuredClone(next);
        }
        case 'confirm_drive_auth': {
          const drive: DriveConnectionState = {
            drive_status: 'mounted',
            drive_auth_url: null,
            drive_error: null,
            drive_cache_path: currentDashboard.drive_cache_path,
          };
          currentDashboard.drive_status = 'mounted';
          currentDashboard.drive_auth_url = null;
          return drive;
        }
        case 'switch_account': {
          const targetId = String(args?.accountId ?? '');
          currentDashboard.active_account_id = targetId;
          currentDashboard.accounts = currentDashboard.accounts.map((a) => ({
            ...a,
            is_active: a.id === targetId,
          }));
          const active = currentDashboard.accounts.find((a) => a.id === targetId);
          if (active?.usage) currentDashboard.usage = structuredClone(active.usage);
          return null;
        }
        case 'start_add_account': {
          const pending: OAuthPendingInfo = {
            auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=abc',
            state: 'abc',
            redirect_uri: 'http://127.0.0.1:44444/callback',
          };
          return pending;
        }
        case 'complete_add_account': {
          const codeOrRedirect = args?.codeOrRedirect as string | null | undefined;
          if (codeOrRedirect == null) {
            // Simulate waiting on browser loopback until manual code or callback arrives
            return new Promise<ColabAccountSummary>(() => {});
          }
          const added: ColabAccountSummary = {
            id: 'acc-c',
            email: 'accc@example.com',
            label: 'New Account',
            added_at: '2026-11-28T12:15:00Z',
            is_active: false,
            usage: {
              ...currentDashboard.usage,
              balance_cu: 77.7,
              account_id: 'acc-c',
            },
          };
          currentDashboard.accounts.push(added);
          return structuredClone(added);
        }
        case 'remove_account': {
          const targetId = String(args?.accountId ?? '');
          currentDashboard.accounts = currentDashboard.accounts.filter((a) => a.id !== targetId);
          return null;
        }
        default:
          return null;
      }
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    delete window.__TAURI_INTERNALS__;
  });

  it('remembers the loaded settings language for the next boot screen', async () => {
    window.localStorage.removeItem('colab-dashboard.language');
    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toBeInTheDocument();
    });
    // Cached by a passive effect, which may run just after the commit that shows the top bar.
    await waitFor(() => {
      expect(window.localStorage.getItem('colab-dashboard.language')).toBe(
        currentDashboard.config.language
      );
    });
  });

  it('updates CU balance & guardrail automatically on usage-updated event and handles manual refresh', async () => {
    const user = userEvent.setup();
    render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });
    expect(listeners.has('usage-updated')).toBe(true);
    expect(listeners.has('drive-state-changed')).toBe(true);
    expect(listeners.has('accounts-updated')).toBe(true);

    act(() => {
      listeners.get('usage-updated')?.({
        payload: {
          ...currentDashboard.usage,
          balance_cu: 142.3,
          usage_rate_per_hour: 3.57,
          daily_cu_spent: 9.1,
          session_cu_spent: 3.4,
          guardrail_triggered: true,
          guardrail_reason: 'Session CU guardrail triggered',
          last_refreshed_at: '2026-11-28T12:08:00Z',
        },
      });
    });

    await waitFor(() => {
      expect(screen.getByText('142.3')).toBeInTheDocument();
      expect(screen.getByText('3.57 CU/h')).toBeInTheDocument();
      expect(screen.getByTestId('topbar-guardrail-warn')).toHaveTextContent(
        'Session CU guardrail triggered'
      );
    });

    await user.click(screen.getByRole('button', { name: 'Refresh CU usage' }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('refresh_usage');
      expect(screen.getByText('111.5')).toBeInTheDocument();
    });
  });

  it('reacts to drive-state-changed and completes confirm_drive_auth in Settings', async () => {
    const user = userEvent.setup();
    render(<App />);

    await waitFor(() => {
      expect(screen.getAllByTestId('service-drive-indicator')).toHaveLength(3);
    });
    expect(screen.getAllByTestId('service-drive-indicator')[0]).toHaveTextContent('Drive: Disabled');

    act(() => {
      listeners.get('drive-state-changed')?.({
        payload: {
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?drive=1',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        },
      });
    });

    await waitFor(() => {
      expect(screen.getAllByTestId('service-drive-indicator')[0]).toHaveTextContent(
        'Drive: Auth Needed'
      );
    });

    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.access }));
    expect(within(await screen.findByTestId('drive-auth-box')).getByRole('link'))
      .toHaveAttribute('href', 'https://accounts.google.com/o/oauth2/auth?drive=1');

    await user.click(
      within(screen.getByTestId('drive-auth-box')).getByRole('button', {
        name: /Confirm Drive Authorized/i,
      })
    );
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('confirm_drive_auth');
      expect(screen.getByTestId('drive-status-badge')).toHaveTextContent('Mounted');
    });
  });

  it('switches accounts via TopBar and adds/removes accounts via Settings with exact camelCase args', async () => {
    const user = userEvent.setup();
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);
    render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });

    // Switch account in TopBar
    await user.click(screen.getByTestId('topbar-account-switcher'));
    await user.click(screen.getByText('accb@example.com'));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('switch_account', { accountId: 'acc-b' });
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('accb@example.com');
      expect(screen.getByText('55.0')).toBeInTheDocument();
    });

    // Add account in Settings: auto-opens external URL + auto-starts loopback + allows manual paste
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.accounts }));
    await user.click(await screen.findByRole('button', { name: /add account/i }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('start_add_account');
      expect(invokeMock).toHaveBeenCalledWith('open_external_url', {
        url: 'https://accounts.google.com/o/oauth2/v2/auth?state=abc',
      });
      expect(invokeMock).toHaveBeenCalledWith('complete_add_account', {
        codeOrRedirect: null,
      });
      expect(screen.getByTestId('oauth-pending-box')).toBeInTheDocument();
    });

    const input = screen.getByPlaceholderText(/http:\/\/127\.0\.0\.1:/i);
    await user.type(input, 'manual-code-xyz');
    await user.click(screen.getByRole('button', { name: 'Submit Code' }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('complete_add_account', {
        codeOrRedirect: 'manual-code-xyz',
      });
      expect(screen.getByText('accc@example.com')).toBeInTheDocument();
    });

    // Remove newly added account
    const removeButtons = screen.getAllByRole('button', { name: 'Remove' });
    await user.click(removeButtons[removeButtons.length - 1]);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('remove_account', { accountId: 'acc-c' });
    });

    // Receive live accounts-updated event
    act(() => {
      listeners.get('accounts-updated')?.({
        payload: [
          {
            id: 'acc-a',
            email: 'acca@example.com',
            label: 'Primary',
            added_at: '2026-11-28T10:00:00Z',
            is_active: true,
            usage: { ...currentDashboard.usage, balance_cu: 199.9, account_id: 'acc-a' },
          },
        ],
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
      expect(screen.getByText('199.9')).toBeInTheDocument();
    });

    openSpy.mockRestore();
  });

  it('defensively handles partial E2E DashboardState payloads lacking drive_* and accounts fields', async () => {
    const partial = buildDashboard() as unknown as Record<string, unknown>;
    delete partial.drive_status;
    delete partial.drive_auth_url;
    delete partial.drive_error;
    delete partial.drive_cache_path;
    delete partial.accounts;
    delete partial.active_account_id;
    currentDashboard = partial as unknown as DashboardState;

    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('No account');
    });
  });

  it('ignores non-active usage-updated on TopBar, prevents stale accounts-updated CU regression, and clears CU on null/empty accounts', async () => {
    const user = userEvent.setup();
    render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
      expect(screen.getByText('98.4')).toBeInTheDocument();
    });

    // 1. Emit usage-updated for NON-active account (acc-b) -> TopBar must stay 98.4
    act(() => {
      listeners.get('usage-updated')?.({
        payload: {
          ...currentDashboard.usage,
          balance_cu: 45.5,
          daily_cu_spent: 0.5,
          account_id: 'acc-b',
          last_refreshed_at: '2026-11-28T12:15:00Z',
        },
      });
    });

    expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    expect(screen.getByText('98.4')).toBeInTheDocument();
    expect(screen.queryByText('45.5')).not.toBeInTheDocument();

    // 2. Emit fresh usage-updated for active acc-a, then older accounts-updated -> TopBar must NOT regress
    act(() => {
      listeners.get('usage-updated')?.({
        payload: {
          ...currentDashboard.usage,
          balance_cu: 99.0,
          account_id: 'acc-a',
          last_refreshed_at: '2026-11-28T12:20:00Z',
        },
      });
    });
    expect(screen.getByText('99.0')).toBeInTheDocument();

    act(() => {
      listeners.get('accounts-updated')?.({
        payload: [
          {
            id: 'acc-a',
            email: 'acca@example.com',
            label: 'Primary',
            added_at: '2026-11-28T10:00:00Z',
            is_active: true,
            usage: {
              ...currentDashboard.usage,
              balance_cu: 120.0,
              account_id: 'acc-a',
              last_refreshed_at: '2026-11-28T12:00:00Z',
              last_updated_at: '2026-11-28T12:00:00Z',
            },
          },
          {
            id: 'acc-b',
            email: 'accb@example.com',
            label: 'Secondary',
            added_at: '2026-11-28T11:00:00Z',
            is_active: false,
            usage: {
              ...currentDashboard.usage,
              balance_cu: 45.5,
              account_id: 'acc-b',
              last_refreshed_at: '2026-11-28T12:15:00Z',
            },
          },
        ],
      });
    });

    expect(screen.getByText('99.0')).toBeInTheDocument();
    expect(screen.queryByText('120.0')).not.toBeInTheDocument();

    // Check Settings still reflects updated acc-b usage (45.5) while acc-a keeps 99.0
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.accounts }));
    expect(screen.getByTestId('account-row-acc-a')).toHaveTextContent('99.0 CU');
    expect(screen.getByTestId('account-row-acc-b')).toHaveTextContent('45.5 CU');

    // 3. Switch to account with usage: null -> clears prior CU (99.0)
    act(() => {
      listeners.get('accounts-updated')?.({
        payload: [
          {
            id: 'acc-c',
            email: 'accc@example.com',
            label: 'Fresh',
            added_at: '2026-11-28T12:25:00Z',
            is_active: true,
            usage: null,
          },
        ],
      });
    });

    expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('accc@example.com');
    expect(screen.queryByText('99.0')).not.toBeInTheDocument();
    expect(document.querySelector('[data-tour="topbar-cu"]')).toHaveTextContent('—');

    // 4. Remove last account (accounts: []) -> clears prior account & shows No account
    act(() => {
      listeners.get('accounts-updated')?.({
        payload: [],
      });
    });

    expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('No account');
    expect(document.querySelector('[data-tour="topbar-cu"]')).toHaveTextContent('—');
  });

  it('clears Settings driveActionError when drive-state-changed transitions to mounted or disabled', async () => {
    const user = userEvent.setup();
    invokeMock.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'get_dashboard_state':
          return structuredClone(currentDashboard);
        case 'sync_tutorial_sha':
          return structuredClone(currentDashboard.config);
        case 'get_logs':
        case 'get_mcp_activity':
          return [];
        case 'connect_drive':
          throw new Error('No active Colab VM is running.');
        default:
          return null;
      }
    });

    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });

    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.access }));
    await user.click(screen.getByRole('button', { name: /Connect Drive/i }));

    expect(await screen.findByTestId('drive-error-box')).toHaveTextContent(
      'No active Colab VM is running.'
    );

    act(() => {
      listeners.get('drive-state-changed')?.({
        payload: {
          drive_status: 'mounted',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        },
      });
    });

    await waitFor(() => {
      expect(screen.queryByTestId('drive-error-box')).not.toBeInTheDocument();
      expect(screen.getByTestId('drive-status-badge')).toHaveTextContent('Mounted');
    });
  });

  it('preserves unsaved Settings edits across >5s Tauri polling and >1.3s preview polling', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });

    let pollCount = 0;
    invokeMock.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'get_dashboard_state':
          pollCount += 1;
          return structuredClone(currentDashboard);
        case 'sync_tutorial_sha':
          return structuredClone(currentDashboard.config);
        case 'get_logs':
        case 'get_mcp_activity':
          return [];
        default:
          return null;
      }
    });

    const { unmount } = render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });

    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.access }));

    await user.click(screen.getByRole('tab', { name: 'Hugging Face' }));
    const hfInput = screen.getByLabelText(translationsEn.settings.hfToken);
    await user.type(hfInput, 'token-unsaved-edit');
    await user.click(screen.getByRole('tab', { name: 'Google Drive' }));
    const driveSwitch = screen.getByRole('switch', { name: translationsEn.settings.useDriveCache });
    const pathInput = screen.getByLabelText(translationsEn.settings.driveCachePath);
    await user.clear(pathInput);
    await user.type(pathInput, '/content/drive/MyDrive/unsaved-tauri-poll');
    await user.click(driveSwitch); // toggles use_drive_cache false

    const initialPolls = pollCount;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5300);
    });

    expect(pollCount).toBeGreaterThan(initialPolls);
    expect(hfInput).toHaveValue('token-unsaved-edit');
    expect(pathInput).toHaveValue('/content/drive/MyDrive/unsaved-tauri-poll');
    expect(driveSwitch).not.toHaveClass('on');

    unmount();

    // Browser-preview mode (!isTauriEnv()) polls every 1200ms
    delete window.__TAURI_INTERNALS__;
    const preview = render(<App />);
    await waitFor(() => {
      expect(preview.getByTestId('topbar-account-switcher')).toHaveTextContent(
        'primary@example.com'
      );
    });

    await user.click(preview.getByRole('button', { name: /Ayarlar/i }));
    await user.click(await screen.findByRole('tab', { name: translations.tr.settings.sections.access }));
    const previewSwitch = preview.getByRole('switch', { name: translations.tr.settings.useDriveCache });
    const previewPathInput = preview.getByLabelText(translations.tr.settings.driveCachePath);

    await user.click(previewSwitch);
    await user.clear(previewPathInput);
    await user.type(previewPathInput, '/content/drive/MyDrive/unsaved-preview-poll');

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });

    expect(previewSwitch).toHaveClass('on');
    expect(previewPathInput).toHaveValue('/content/drive/MyDrive/unsaved-preview-poll');
  });

  it('prevents an in-flight syncState poll started before a mutation from overwriting fresher post-mutation state', async () => {
    let resolveStalePoll: ((d: DashboardState) => void) | null = null;
    let getDashboardCall = 0;
    const staleSnapshot = buildDashboard();

    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_dashboard_state': {
          getDashboardCall += 1;
          if (getDashboardCall === 2) {
            return new Promise<DashboardState>((resolve) => {
              resolveStalePoll = resolve;
            });
          }
          return structuredClone(currentDashboard);
        }
        case 'sync_tutorial_sha':
          return structuredClone(currentDashboard.config);
        case 'get_logs':
        case 'get_mcp_activity':
          return [];
        case 'switch_account': {
          const targetId = String(args?.accountId ?? '');
          currentDashboard.active_account_id = targetId;
          currentDashboard.accounts = currentDashboard.accounts.map((a) => ({
            ...a,
            is_active: a.id === targetId,
          }));
          const active = currentDashboard.accounts.find((a) => a.id === targetId);
          if (active?.usage) currentDashboard.usage = structuredClone(active.usage);
          return null;
        }
        default:
          return null;
      }
    });

    vi.useFakeTimers({ shouldAdvanceTime: true });
    const fakeUser = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });

    // Trigger periodic syncState poll #2 (remains pending)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5100);
    });
    expect(resolveStalePoll).not.toBeNull();

    // Perform switch_account while poll #2 is in-flight
    await fakeUser.click(screen.getByTestId('topbar-account-switcher'));
    await fakeUser.click(screen.getByText('accb@example.com'));

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('accb@example.com');
      expect(screen.getByText('55.0')).toBeInTheDocument();
    });

    // Now resolve the stale pre-mutation poll with old acc-a data
    await act(async () => {
      resolveStalePoll?.(staleSnapshot);
    });

    // Must remain acc-b (55.0), NOT revert to acc-a (98.4)
    expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('accb@example.com');
    expect(screen.getByText('55.0')).toBeInTheDocument();
  });

  it('suppresses toast error flash when abandoned loopback complete_add_account(null) rejects after Cancel or manual submit', async () => {
    const user = userEvent.setup();
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    let rejectLoopback1!: (err: Error) => void;
    let rejectLoopback2!: (err: Error) => void;
    let resolveManual!: (acc: ColabAccountSummary) => void;
    let loopbackCall = 0;

    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_dashboard_state':
          return structuredClone(currentDashboard);
        case 'sync_tutorial_sha':
          return structuredClone(currentDashboard.config);
        case 'get_logs':
        case 'get_mcp_activity':
          return [];
        case 'start_add_account':
          return {
            auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=race',
            state: 'race',
            redirect_uri: 'http://127.0.0.1:44444/callback',
          } satisfies OAuthPendingInfo;
        case 'complete_add_account': {
          const codeOrRedirect = args?.codeOrRedirect as string | null | undefined;
          if (codeOrRedirect == null) {
            loopbackCall += 1;
            const idx = loopbackCall;
            return new Promise<ColabAccountSummary>((_, reject) => {
              if (idx === 1) rejectLoopback1 = reject;
              else rejectLoopback2 = reject;
            });
          }
          return new Promise<ColabAccountSummary>((resolve) => {
            resolveManual = resolve;
          });
        }
        default:
          return null;
      }
    });

    const { container } = render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });

    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.accounts }));

    // 1. Cancel mid-auto-loopback -> calls cancel_add_account & abandoned complete_add_account(null) rejects -> NO .toast error flash
    await user.click(await screen.findByRole('button', { name: /add account/i }));
    await waitFor(() => {
      expect(screen.getByTestId('oauth-loopback-waiting')).toBeInTheDocument();
    });
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(invokeMock).toHaveBeenCalledWith('cancel_add_account');
    expect(screen.queryByTestId('oauth-pending-box')).not.toBeInTheDocument();

    await act(async () => {
      rejectLoopback1(new Error('Loopback timed out after 180s'));
    });

    expect(container.querySelector('.toast')).toBeNull();
    expect(screen.queryByTestId('accounts-error-box')).not.toBeInTheDocument();

    // 2. Manual Submit Code mid-auto-loopback -> manual succeeds -> abandoned loopback rejects -> NO error toast & manual account preserved
    await user.click(await screen.findByRole('button', { name: /add account/i }));
    await waitFor(() => {
      expect(screen.getByTestId('oauth-loopback-waiting')).toBeInTheDocument();
    });

    const manualInput = screen.getByPlaceholderText(/http:\/\/127\.0\.0\.1:/i);
    await user.type(manualInput, 'manual-code-race');
    await user.click(screen.getByRole('button', { name: 'Submit Code' }));

    const manualAccount: ColabAccountSummary = {
      id: 'acc-manual',
      email: 'manual@example.com',
      label: 'Manual',
      added_at: '2026-11-28T12:30:00Z',
      is_active: false,
      usage: {
        ...currentDashboard.usage,
        balance_cu: 88.8,
        account_id: 'acc-manual',
      },
    };
    currentDashboard.accounts.push(manualAccount);

    await act(async () => {
      resolveManual(structuredClone(manualAccount));
    });

    await waitFor(() => {
      expect(screen.getByText('manual@example.com')).toBeInTheDocument();
      expect(screen.queryByTestId('oauth-pending-box')).not.toBeInTheDocument();
    });

    await act(async () => {
      rejectLoopback2(new Error('OAuth callback listener closed before receiving authorization code.'));
    });

    const toastEl = container.querySelector('.toast');
    if (toastEl) {
      expect(toastEl.textContent).not.toMatch(/OAuth callback listener closed/i);
      expect(toastEl.textContent).toContain('manual@example.com');
    }
    expect(screen.queryByTestId('accounts-error-box')).not.toBeInTheDocument();
    expect(screen.getByText('manual@example.com')).toBeInTheDocument();

    openSpy.mockRestore();
  });

  it('ignores stray usage-updated carrying non-null account_id when active_account_id is null (0 accounts)', async () => {
    currentDashboard = buildDashboard({
      accounts: [],
      active_account_id: null,
      usage: {
        balance_cu: null,
        usage_rate_per_hour: null,
        active_assignments: 0,
        session_cu_spent: 0,
        daily_cu_spent: 0,
        daily_date: '',
        last_updated_at: null,
        last_refreshed_at: null,
        account_id: null,
        guardrail_triggered: false,
        guardrail_reason: null,
        raw_output: null,
      },
    });

    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('No account');
    });
    expect(document.querySelector('[data-tour="topbar-cu"]')).toHaveTextContent('—');

    // Stray event with non-null account_id must NOT leak into TopBar when active_account_id === null
    act(() => {
      listeners.get('usage-updated')?.({
        payload: {
          balance_cu: 55.0,
          usage_rate_per_hour: 1.5,
          active_assignments: 1,
          session_cu_spent: 1.0,
          daily_cu_spent: 2.0,
          daily_date: '2026-11-28',
          last_updated_at: '2026-11-28T12:30:00Z',
          last_refreshed_at: '2026-11-28T12:30:00Z',
          account_id: 'acc-b',
          guardrail_triggered: false,
          guardrail_reason: null,
          raw_output: null,
        },
      });
    });

    expect(document.querySelector('[data-tour="topbar-cu"]')).toHaveTextContent('—');
    expect(screen.queryByText('55.0')).not.toBeInTheDocument();

    // Legacy single-account mode (account_id: null) still updates TopBar
    act(() => {
      listeners.get('usage-updated')?.({
        payload: {
          balance_cu: 64.2,
          usage_rate_per_hour: 0.0,
          active_assignments: 0,
          session_cu_spent: 0,
          daily_cu_spent: 0.5,
          daily_date: '2026-11-28',
          last_updated_at: '2026-11-28T12:31:00Z',
          last_refreshed_at: '2026-11-28T12:31:00Z',
          account_id: null,
          guardrail_triggered: false,
          guardrail_reason: null,
          raw_output: null,
        },
      });
    });

    expect(screen.getByText('64.2')).toBeInTheDocument();
  });

  it('surfaces global Drive auth banner across Dashboard and Chat WakeStatusCard and clears on confirm', async () => {
    const user = userEvent.setup();
    render(<App />);

    await waitFor(() => {
      expect(screen.getAllByTestId('service-drive-indicator')).toHaveLength(3);
    });

    act(() => {
      listeners.get('service-state-changed')?.({
        payload: {
          ...currentDashboard.services.qwen_vl,
          status: 'starting',
          progress: {
            stage: 'mounting_drive',
            stage_index: 2,
            stage_total: 8,
            percent: 10,
            detail: 'Waiting for Google Drive authorization...',
            last_log_line: null,
            updated_at: null,
          },
        },
      });
      listeners.get('drive-state-changed')?.({
        payload: {
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?global=1',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        },
      });
    });

    const banner = await screen.findByTestId('global-drive-auth-banner');
    expect(banner).toHaveTextContent('https://accounts.google.com/o/oauth2/auth?global=1');
    expect(screen.getByTestId('service-drive-auth-qwen_vl')).toBeInTheDocument();

    await user.click(
      within(screen.getByRole('navigation')).getByRole('button', { name: /Chat & Vision/i })
    );
    expect(screen.getByTestId('global-drive-auth-banner')).toBeInTheDocument();
    expect(await screen.findByTestId('wake-drive-auth-box')).toHaveTextContent(
      'https://accounts.google.com/o/oauth2/auth?global=1'
    );

    await user.click(
      within(screen.getByTestId('global-drive-auth-banner')).getByRole('button', {
        name: /Confirm Drive Authorized/i,
      })
    );
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('confirm_drive_auth');
      expect(screen.queryByTestId('global-drive-auth-banner')).not.toBeInTheDocument();
    });
  });

  it('shows onboarding when CLI/auth/Drive are unconfigured and persists Enable Drive Cache', async () => {
    const user = userEvent.setup();
    currentDashboard = buildDashboard({
      accounts: [],
      active_account_id: null,
    });
    currentDashboard.config.use_drive_cache = false;
    currentDashboard.config.onboarding_dismissed = false;
    currentSetupStatus = {
      cli_found: false,
      cli_path: null,
      cli_version: null,
      authenticated: false,
      error: 'colab not found',
      accounts_count: 0,
      use_drive_cache: false,
      drive_status: 'disabled',
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      onboarding_dismissed: false,
    };

    render(<App />);

    const card = await screen.findByTestId('onboarding-setup-card');
    expect(card).toHaveTextContent('uv tool install google-colab-cli');
    expect(card).toHaveTextContent('No account linked');

    const pathInput = screen.getByTestId('onboarding-drive-path');
    await user.clear(pathInput);
    await user.type(pathInput, '/content/drive/MyDrive/custom-onboarding');
    await user.click(screen.getByTestId('onboarding-enable-drive'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('update_config', {
        patch: {
          use_drive_cache: true,
          drive_cache_path: '/content/drive/MyDrive/custom-onboarding',
          onboarding_dismissed: true,
        },
      });
      expect(screen.queryByTestId('onboarding-setup-card')).not.toBeInTheDocument();
    });
  });

  it('allows skipping onboarding without blocking service usage and reopens from Settings', async () => {
    const user = userEvent.setup();
    currentDashboard.config.use_drive_cache = false;
    currentDashboard.config.onboarding_dismissed = false;
    currentSetupStatus = {
      cli_found: true,
      cli_path: '/usr/bin/colab',
      cli_version: '0.9.0',
      authenticated: true,
      error: null,
      accounts_count: 2,
      use_drive_cache: false,
      drive_status: 'disabled',
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      onboarding_dismissed: false,
    };

    render(<App />);

    await screen.findByTestId('onboarding-setup-card');
    await user.click(screen.getByTestId('onboarding-skip'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('dismiss_onboarding', { dismissed: true });
      expect(screen.queryByTestId('onboarding-setup-card')).not.toBeInTheDocument();
    });

    // Services remain startable after skipping onboarding
    const startButtons = screen.getAllByRole('button', { name: 'Start' });
    await user.click(startButtons[0]);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('start_service', { service: 'qwen_vl' });
    });

    // Settings Setup Check reopens onboarding and re-checks setup
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    const callsBefore = invokeMock.mock.calls.filter((c) => c[0] === 'check_colab_setup').length;
    await user.click(screen.getByTestId('settings-setup-check-btn'));

    await waitFor(() => {
      expect(screen.getByTestId('onboarding-setup-card')).toBeInTheDocument();
      const callsAfter = invokeMock.mock.calls.filter((c) => c[0] === 'check_colab_setup').length;
      expect(callsAfter).toBeGreaterThan(callsBefore);
    });
  });

  it('recomputes dual router URLs immediately on port Save, opens SnippetsDrawer from TopBar, and sends Bearer auth from playgrounds', async () => {
    const user = userEvent.setup();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({ data: [{ b64_json: 'AA==' }] }),
        { status: 200, headers: { 'content-type': 'application/json' } }
      )
    );
    vi.stubGlobal('fetch', fetchMock);

    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-api-pill')).toHaveTextContent('127.0.0.1:8765');
    });

    // Navigate to Settings, change api_port to 9123 and generate an API key
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.api }));
    const openaiRow = screen.getByTestId('settings-openai-url-row');
    const apiCard = openaiRow.closest('div.card')!;
    const portInput = apiCard.querySelector('input[type="number"]') as HTMLInputElement;

    await user.clear(portInput);
    await user.type(portInput, '9123');
    await user.click(screen.getByRole('button', { name: tKeyOrRegex() }));
    const generatedKey = (screen.getByTestId('settings-api-key-input') as HTMLInputElement).value;
    expect(generatedKey).toMatch(/^sk-colab-/);

    // Note: update_config mock intentionally does NOT update currentDashboard.api_base_url;
    // handleSaveConfig must recompute api_base_url, openai_base_url, anthropic_base_url from saved.api_port!
    await user.click(screen.getAllByRole('button', { name: 'Save' })[0]);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-api-pill')).toHaveTextContent('127.0.0.1:9123');
      expect(screen.getByTestId('settings-openai-url-row')).toHaveTextContent(
        'http://127.0.0.1:9123/openai/v1'
      );
      expect(screen.getByTestId('settings-anthropic-url-row')).toHaveTextContent(
        'http://127.0.0.1:9123/anthropic'
      );
    });

    // Open SnippetsDrawer from TopBar and verify Codex + Claude Code reflect new port & key
    await user.click(screen.getByTestId('topbar-snippets-btn'));
    const drawer = screen.getByTestId('snippets-drawer');
    expect(drawer).toHaveTextContent('http://127.0.0.1:9123/openai/v1');
    expect(drawer).toHaveTextContent(generatedKey);
    await user.click(within(drawer).getByRole('button', { name: 'Claude Code' }));
    expect(drawer).toHaveTextContent('http://127.0.0.1:9123/anthropic');
    await user.click(drawer.querySelector('.modal-header button') as HTMLButtonElement);

    // Navigate to FLUX Playground and verify live Tauri fetch hits /openai/v1 with Bearer key
    await user.click(
      within(screen.getByRole('navigation')).getByRole('button', { name: /Image Studio/i })
    );
    await user.type(await screen.findByPlaceholderText(/Cinematic cyberpunk/i), 'Test prompt');
    await user.click(screen.getByRole('button', { name: 'Generate' }));

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        'http://127.0.0.1:9123/openai/v1/images/generations',
        expect.objectContaining({
          headers: expect.objectContaining({
            Authorization: `Bearer ${generatedKey}`,
          }),
        })
      );
    });

    vi.unstubAllGlobals();

    function tKeyOrRegex() {
      return /^Generate$/i;
    }
  });

  it('does not overwrite custom models added by another writer when Settings saves from a stale copy', async () => {
    const user = userEvent.setup();
    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-api-pill')).toHaveTextContent('127.0.0.1:8765');
    });

    // The MCP add-model tool adds a custom model after the UI loaded its config copy.
    const mcpModel = {
      id: 'mcp-added',
      service: 'qwen_vl',
      name: 'MCP model',
      description_en: 'added via MCP',
      hf_repo: 'org/mcp-added',
      recommended_gpu: 'T4',
    } as unknown as AppConfig['custom_models'][number];
    currentDashboard.config.custom_models = [mcpModel];
    // Tour progress recorded meanwhile (e.g. a newer section id) must survive the save too.
    const tourSections = [...(currentDashboard.config.completed_tour_sections ?? []), 'machines'];
    currentDashboard.config.completed_tour_sections = tourSections;

    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.api }));
    const apiCard = (await screen.findByTestId('settings-openai-url-row')).closest('div.card')!;
    const portInput = apiCard.querySelector('input[type="number"]') as HTMLInputElement;
    await user.clear(portInput);
    await user.type(portInput, '9123');
    await user.click(screen.getAllByRole('button', { name: 'Save' })[0]);

    await waitFor(() => expect(currentDashboard.config.api_port).toBe(9123));
    expect(currentDashboard.config.custom_models).toEqual([mcpModel]);
    expect(currentDashboard.config.completed_tour_sections).toEqual(tourSections);
    const updateCalls = invokeMock.mock.calls.filter((c) => c[0] === 'update_config');
    expect(updateCalls).toHaveLength(1);
    expect((updateCalls[0][1] as { patch: Record<string, unknown> }).patch).toEqual({
      api_port: 9123,
    });
    expect(invokeMock).not.toHaveBeenCalledWith('save_config', expect.anything());
  });

  it('displays live VM resources from service-state-changed and dispatches selective vs all VM shutdown via TopBar confirmation', async () => {
    const user = userEvent.setup();
    currentDashboard.services.qwen_vl = {
      ...currentDashboard.services.qwen_vl,
      status: 'running',
      tunnel_connected: true,
      resources: {
        gpu_name: 'NVIDIA A100-SXM4-80GB',
        vram_used_mb: 22528,
        vram_total_mb: 81920,
        ram_used_mb: 16384,
        ram_total_mb: 85504,
        disk_used_gb: 42.5,
        disk_total_gb: 235.7,
        cpu_cores: 12,
      },
    };
    currentDashboard.services.flux = {
      ...currentDashboard.services.flux,
      status: 'running',
      tunnel_connected: true,
      resources: {
        gpu_name: 'NVIDIA L4',
        vram_used_mb: 6144,
        vram_total_mb: 24576,
        ram_used_mb: 12288,
        ram_total_mb: 54272,
        disk_used_gb: 40.0,
        disk_total_gb: 235.7,
        cpu_cores: 12,
      },
    };
    currentDashboard.services.tts_tr = {
      ...currentDashboard.services.tts_tr,
      status: 'running',
      tunnel_connected: true,
      resources: {
        gpu_name: 'NVIDIA Tesla T4',
        vram_used_mb: 2048,
        vram_total_mb: 15360,
        ram_used_mb: 4096,
        ram_total_mb: 13312,
        disk_used_gb: 20.0,
        disk_total_gb: 112.6,
        cpu_cores: 2,
      },
    };

    render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('service-resources-qwen_vl')).toHaveTextContent(
        'NVIDIA A100-SXM4-80GB'
      );
    });
    expect(screen.getByTestId('service-resources-qwen_vl')).toHaveTextContent('22.0 / 80.0 GB');
    expect(screen.getByTestId('service-resources-flux')).toHaveTextContent('NVIDIA L4');
    expect(screen.getByTestId('service-resources-tts_tr')).toHaveTextContent('NVIDIA Tesla T4');

    // 1. Select single VM (flux) -> must emit stop_service (not kill_all_vms)
    await user.click(screen.getByTestId('topbar-vm-shutdown'));
    await user.click(screen.getByTestId('shutdown-option-flux'));
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    const singleDialog = screen.getByTestId('shutdown-confirm-dialog');
    expect(singleDialog).toHaveTextContent('Image Studio');
    expect(singleDialog).not.toHaveTextContent('Chat & Vision');
    await user.click(screen.getByTestId('confirm-shutdown'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('stop_service', { service: 'flux' });
      expect(invokeMock).not.toHaveBeenCalledWith('kill_all_vms');
      expect(screen.queryByTestId('service-resources-flux')).not.toBeInTheDocument();
    });

    // 2. Select 2 remaining VMs (qwen_vl + tts_tr) via checkboxes -> must emit stop_services
    await user.click(screen.getByTestId('topbar-vm-shutdown'));
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    await user.click(screen.getByTestId('shutdown-option-tts_tr'));
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    await user.click(screen.getByTestId('confirm-shutdown'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('stop_services', {
        services: ['qwen_vl', 'tts_tr'],
      });
      expect(screen.queryByTestId('service-resources-qwen_vl')).not.toBeInTheDocument();
      expect(screen.queryByTestId('service-resources-tts_tr')).not.toBeInTheDocument();
      expect(screen.getByTestId('topbar-vm-shutdown')).toBeDisabled();
    });

    // 3. Re-activate via service-state-changed and verify All VMs triggers kill_all_vms
    act(() => {
      listeners.get('service-state-changed')?.({
        payload: {
          ...currentDashboard.services.qwen_vl,
          status: 'running',
          tunnel_connected: true,
          resources: {
            gpu_name: 'NVIDIA A100-SXM4-80GB',
            vram_used_mb: 22528,
            vram_total_mb: 81920,
          },
        },
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId('service-resources-qwen_vl')).toHaveTextContent(
        'NVIDIA A100-SXM4-80GB'
      );
      expect(screen.getByTestId('topbar-vm-shutdown')).not.toBeDisabled();
    });

    await user.click(screen.getByTestId('topbar-vm-shutdown'));
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    await user.click(screen.getByTestId('confirm-shutdown'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('kill_all_vms');
      expect(screen.queryByTestId('service-resources-qwen_vl')).not.toBeInTheDocument();
    });
  });

  it('skips automatic check_colab_setup on mount when onboarding_dismissed is true and invokes it once when false', async () => {
    currentDashboard.config.onboarding_dismissed = true;
    const first = render(<App />);

    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });
    expect(invokeMock.mock.calls.filter((c) => c[0] === 'check_colab_setup')).toHaveLength(0);

    // Explicit Settings check still invokes check_colab_setup
    await userEvent.setup().click(screen.getByRole('button', { name: 'Settings' }));
    await userEvent.setup().click(screen.getByTestId('settings-setup-check-btn'));
    await waitFor(() => {
      expect(invokeMock.mock.calls.filter((c) => c[0] === 'check_colab_setup')).toHaveLength(1);
    });
    first.unmount();

    // When onboarding_dismissed is false, mount auto-checks check_colab_setup once
    invokeMock.mockClear();
    currentDashboard.config.onboarding_dismissed = false;
    currentSetupStatus = {
      cli_found: true,
      cli_path: '/usr/bin/colab',
      cli_version: '0.9.0',
      authenticated: true,
      error: null,
      accounts_count: 2,
      use_drive_cache: true,
      drive_status: 'mounted',
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      onboarding_dismissed: false,
    };

    render(<App />);
    await waitFor(() => {
      expect(invokeMock.mock.calls.filter((c) => c[0] === 'check_colab_setup')).toHaveLength(1);
    });
  });
  it('applies rapid service config edits cumulatively and in order while update_config is in flight', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    const pendingSaves: Array<{ patch: ConfigPatch; resolve: () => void }> = [];
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_config') {
        const patch = structuredClone(args?.patch as ConfigPatch);
        return new Promise<AppConfig>((resolve) => {
          pendingSaves.push({
            patch,
            resolve: () => {
              currentDashboard.config = applyConfigPatch(currentDashboard.config, patch);
              resolve(structuredClone(currentDashboard.config));
            },
          });
        });
      }
      return baseImpl(cmd, args);
    });

    const user = userEvent.setup();
    render(<App />);
    const card = await screen.findByTestId('service-card-qwen_vl');
    const retryBox = within(card).getByTestId('service-retry-gpus-qwen_vl');
    // Fallback GPUs sit in the folded "new machine" options.
    await user.click(within(retryBox).getByRole('button', { expanded: false }));

    await user.click(within(retryBox).getByRole('button', { name: 'L4' }));
    await user.click(within(retryBox).getByRole('button', { name: 'A100' }));

    // Settle saves one by one, applying each patch to the backend config.
    for (let i = 0; i < 10 && (pendingSaves.length > 0); i++) {
      const next = pendingSaves.shift()!;
      await act(async () => {
        next.resolve();
      });
    }

    const saveCalls = invokeMock.mock.calls.filter((c) => c[0] === 'update_config');
    const lastSent = (saveCalls[saveCalls.length - 1][1] as { patch: ConfigPatch }).patch;
    // Only the edited service field is sent, never the whole config.
    expect(lastSent).toEqual({ services: { qwen_vl: { retry_gpus: ['L4', 'A100'] } } });
    expect(currentDashboard.config.services.qwen_vl.retry_gpus).toEqual(['L4', 'A100']);
    await waitFor(() => expect(retryBox).toHaveTextContent('L4, A100'));
  });

  it('surfaces a toast and rolls back when a service config save fails', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_config') throw new Error('config write failed: disk full');
      return baseImpl(cmd, args);
    });

    const user = userEvent.setup();
    render(<App />);
    const card = await screen.findByTestId('service-card-qwen_vl');
    const retryBox = within(card).getByTestId('service-retry-gpus-qwen_vl');
    // Fallback GPUs sit in the folded "new machine" options.
    await user.click(within(retryBox).getByRole('button', { expanded: false }));
    await user.click(within(retryBox).getByRole('button', { name: 'L4' }));

    expect(await screen.findByText(/config write failed: disk full/)).toBeInTheDocument();
    await waitFor(() =>
      expect(retryBox).toHaveTextContent(translationsEn.services.retryNone)
    );
  });
  it('explains a failed background refresh and that it retries on its own', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    let loads = 0;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_dashboard_state' && ++loads > 1) {
        throw new Error('state read failed: /' + 'home/alice/.local/share/colab-dashboard/state.json');
      }
      return baseImpl(cmd, args);
    });
    vi.useFakeTimers({ shouldAdvanceTime: true });
    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    // The next 5 s background poll fails.
    await act(async () => {
      vi.advanceTimersByTime(5100);
    });
    const region = document.querySelector('.toast-region') as HTMLElement;
    await waitFor(() => expect(region).toHaveTextContent(translationsEn.toasts.syncFailed));
    expect(region).toHaveTextContent(translationsEn.toasts.syncFailedHint);
    expect(region).toHaveTextContent('state read failed');
    expect(region.textContent).not.toMatch(/\/home\/alice/);
  });

  it('keeps the dashboard on screen when a Drive command returns no connection state', async () => {
    // The e2e IPC bridge answers unknown commands with null; that must not blank the window.
    const user = userEvent.setup();
    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    await user.click(screen.getByRole('button', { name: translationsEn.quickLaunch.driveSetupPill }));
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getByTestId('service-card-qwen_vl')).toBeInTheDocument();
  });

  it('surfaces a sanitized toast (not an unhandled rejection) when adding a custom model fails', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'inspect_hf_model') {
        return {
          source: 'hugging_face',
          service: 'qwen_vl',
          valid: true,
          normalized_ref: 'org/my-model',
          drive_path: null,
          detected_format: 'transformers_safetensors',
          suggested_name: 'My model',
          recommended_gpu: 'L4',
          estimated_vram_gb: 16,
          total_size_bytes: 10_000_000_000,
          file_count: 3,
          supports_vision: false,
          requires_hf_token: false,
          rejection_code: null,
          rejection_reason: null,
          sample_files: ['config.json', 'model.safetensors'],
        };
      }
      if (cmd === 'add_custom_model') {
        throw new Error('catalog write failed: /' + 'home/alice/.config/colab-dashboard/models.json');
      }
      return baseImpl(cmd, args);
    });
    const user = userEvent.setup();
    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    // Follow the Settings -> Models link to the dedicated Models page
    await user.click(screen.getByRole('button', { name: new RegExp(translationsEn.nav.settings) }));
    await user.click(await screen.findByRole('tab', { name: translationsEn.settings.sections.models }));
    await user.click(await screen.findByTestId('settings-open-models-btn'));
    await user.click(await screen.findByTestId('models-toggle-wizard'));
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.type(
      screen.getByLabelText(translationsEn.models.wizard.hfRepoLabel),
      'org/my-model'
    );
    await user.click(screen.getByTestId('wizard-validate-btn'));
    await screen.findByTestId('wizard-validation-result');
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.click(screen.getByTestId('wizard-save-btn'));
    const toast = await screen.findByText(/catalog write failed/);
    expect(toast.textContent).not.toMatch(/\/home\/alice/);
    // The wizard stays open with the user's input so they can retry.
    expect(screen.getByTestId('models-wizard')).toBeInTheDocument();
  });

  it('still opens the first-visit tour when a live event updates state during the tour delay', async () => {
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    vi.useFakeTimers({ shouldAdvanceTime: true });
    render(<App />);
    await waitFor(() => {
      expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('acca@example.com');
    });
    await waitFor(() => expect(listeners.has('usage-updated')).toBe(true));

    // A routine usage push lands inside the 280ms delay before the tour opens.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      listeners.get('usage-updated')!({
        payload: { ...currentDashboard.usage, balance_cu: 97.0, last_refreshed_at: '2026-11-28T12:05:00Z' },
      });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });

    expect(document.querySelector('.tour-overlay')).not.toBeNull();
  });
  it('keeps a repeated identical toast visible for its full duration', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_config') throw new Error('config write failed: disk full');
      return baseImpl(cmd, args);
    });
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<App />);
    const card = await screen.findByTestId('service-card-qwen_vl');
    const retryBox = within(card).getByTestId('service-retry-gpus-qwen_vl');
    // Fallback GPUs sit in the folded "new machine" options.
    await user.click(within(retryBox).getByRole('button', { expanded: false }));

    await user.click(within(retryBox).getByRole('button', { name: 'L4' }));
    expect(await screen.findByText(/config write failed/)).toBeInTheDocument();
    await waitFor(() => expect(retryBox).toHaveTextContent(translationsEn.services.retryNone));

    // Error toasts last TOAST_DURATION_MS.error; re-trigger shortly before the first one expires.
    const errorMs = TOAST_DURATION_MS.error;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(errorMs - 1000);
    });
    // Same failure again: a fresh toast with the same text.
    await user.click(within(retryBox).getByRole('button', { name: 'L4' }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });
    // Past the first toast's lifetime but only ~1.5s into the second one: still visible.
    expect(document.querySelector('.toast')).toHaveTextContent(/config write failed/);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(errorMs);
    });
    expect(document.querySelector('.toast')).toBeNull();
  });

  it('announces error toasts in a persistent live region and lets the user dismiss them', async () => {
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_config') throw new Error('config write failed: disk full');
      return baseImpl(cmd, args);
    });
    const user = userEvent.setup();
    render(<App />);
    const card = await screen.findByTestId('service-card-qwen_vl');
    const region = document.querySelector('.toast-region') as HTMLElement;
    expect(region).toHaveAttribute('role', 'status');
    expect(region).toHaveAttribute('aria-live', 'polite');

    const retryBox = within(card).getByTestId('service-retry-gpus-qwen_vl');
    // Fallback GPUs sit in the folded "new machine" options.
    await user.click(within(retryBox).getByRole('button', { expanded: false }));
    await user.click(within(retryBox).getByRole('button', { name: 'L4' }));

    const toast = await within(region).findByText(/config write failed: disk full/);
    expect(toast.closest('.toast')).toHaveClass('toast-error');
    await user.click(
      within(region).getByRole('button', { name: translationsEn.toasts.dismiss })
    );
    expect(document.querySelector('.toast')).toBeNull();
  });

  it('keeps <html lang> in sync with the UI language', async () => {
    document.documentElement.lang = 'tr';
    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    expect(document.documentElement.lang).toBe('en');
  });

  it('shows the Blender card from a pushed state with its badges and keeps the dashboard on a card click', async () => {
    const user = userEvent.setup();
    currentDashboard.services.blender = {
      ...currentDashboard.services.blender,
      status: 'running',
      tunnel_connected: true,
      blender_meta: {
        blender_version: '5.2.5',
        cycles_device: 'OPTIX',
        drive_mounted: true,
        drive_sync_state: 'synced',
        dirty_scene: false,
        daemon_state: 'ready',
      },
    };
    render(<App />);
    const card = await screen.findByTestId('service-card-blender');
    expect(within(card).getByTestId('blender-badge-device')).toHaveTextContent('OPTIX');
    expect(within(card).getByTestId('blender-badge-version')).toHaveTextContent('5.2.5');
    // Neither the card nor its actions may navigate to a playground (it used to land on TTS).
    await user.click(card);
    await user.click(within(card).getByTestId('blender-copy-command'));
    expect(screen.getByTestId('service-card-blender')).toBeInTheDocument();
    expect(screen.getByTestId('service-card-qwen_vl')).toBeInTheDocument();
  });

  it('exposes each service status in the sidebar as text, not colour alone', async () => {
    currentDashboard.services.flux = { ...currentDashboard.services.flux, status: 'running' };
    render(<App />);
    const nav = await screen.findByRole('navigation');
    const fluxItem = within(nav).getByRole('button', {
      name: new RegExp(`${translationsEn.nav.flux}.*${translationsEn.status.running}`),
    });
    expect(fluxItem).toBeInTheDocument();
    expect(
      within(nav).getByRole('button', {
        name: new RegExp(`${translationsEn.nav.chat}.*${translationsEn.status.sleeping}`),
      })
    ).toBeInTheDocument();
  });

  it('names the tour dialog, moves focus into it and restores focus when it closes', async () => {
    currentDashboard.config.completed_tour_sections = ['dashboard', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'complete_tour_section') {
        currentDashboard.config.completed_tour_sections = [
          ...(currentDashboard.config.completed_tour_sections ?? []),
          String(args?.section),
        ];
        return structuredClone(currentDashboard.config);
      }
      return baseImpl(cmd, args);
    });
    const user = userEvent.setup();
    render(<App />);
    const nav = await screen.findByRole('navigation');
    const chatBtn = within(nav).getByRole('button', { name: new RegExp(translationsEn.nav.chat) });
    await user.click(chatBtn);

    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    expect(dialog).toHaveAccessibleName();
    expect(dialog).toHaveAccessibleDescription();
    await waitFor(() =>
      expect(document.activeElement).toBe(
        within(dialog).getByRole('button', {
          name: new RegExp(`${translationsEn.tour.next}|${translationsEn.tour.gotIt}`),
        })
      )
    );
    // Tab from the last control wraps to the first one inside the dialog.
    await user.tab();
    expect(dialog.contains(document.activeElement)).toBe(true);

    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(document.activeElement).toBe(chatBtn);
  });

  it('holds the dashboard tour while the first-run setup checklist is open, then starts it', async () => {
    currentDashboard.config.use_drive_cache = false;
    currentDashboard.config.onboarding_dismissed = false;
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    const user = userEvent.setup();
    render(<App />);
    await screen.findByTestId('onboarding-setup-card');
    // Well past the 280ms first-visit delay: the setup card must stay reachable.
    await new Promise((r) => setTimeout(r, 700));
    expect(screen.queryByRole('dialog')).toBeNull();
    await user.click(screen.getByTestId('onboarding-skip'));
    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    expect(dialog).toHaveTextContent(translationsEn.tour.sections.dashboard);
  });

  it('offers the dashboard tour from the setup card once CLI and account are ready, without auto-opening it', async () => {
    currentDashboard.config.use_drive_cache = false;
    currentDashboard.config.onboarding_dismissed = false;
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    currentSetupStatus = {
      cli_found: true,
      cli_path: '/usr/bin/colab',
      cli_version: '1.0.0',
      authenticated: true,
      error: null,
    };
    const user = userEvent.setup();
    render(<App />);
    const card = await screen.findByTestId('onboarding-setup-card');
    const prompt = await within(card).findByTestId('onboarding-tour-prompt');
    expect(prompt).toHaveTextContent(translationsEn.onboarding.tourPrompt);
    // Non-blocking: the tour does not open on its own while the card is up.
    await new Promise((r) => setTimeout(r, 700));
    expect(screen.queryByRole('dialog')).toBeNull();

    await user.click(within(prompt).getByRole('button', { name: translationsEn.onboarding.tourStart }));
    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    expect(dialog).toHaveTextContent(translationsEn.tour.sections.dashboard);
    // Starting the tour does not dismiss the checklist on the user's behalf.
    expect(invokeMock).not.toHaveBeenCalledWith('dismiss_onboarding', expect.anything());
    expect(screen.getByTestId('onboarding-setup-card')).toBeInTheDocument();
    // While the tour is open the prompt steps aside.
    expect(screen.queryByTestId('onboarding-tour-prompt')).toBeNull();
  });

  it('does not offer the tour while setup is incomplete or after the dashboard tour was seen', async () => {
    currentDashboard.config.use_drive_cache = false;
    currentDashboard.config.onboarding_dismissed = false;
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    currentSetupStatus = {
      cli_found: false,
      cli_path: null,
      cli_version: null,
      authenticated: true,
      error: 'colab not found',
    };
    const { unmount } = render(<App />);
    await screen.findByTestId('onboarding-setup-card');
    await screen.findByText(translationsEn.onboarding.cliMissing);
    expect(screen.queryByTestId('onboarding-tour-prompt')).toBeNull();
    unmount();

    currentDashboard.config.completed_tour_sections = ['dashboard', 'chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    currentSetupStatus = { ...currentSetupStatus, cli_found: true, cli_version: '1.0.0', error: null };
    render(<App />);
    await screen.findByTestId('onboarding-setup-card');
    await screen.findByText('1.0.0');
    expect(screen.queryByTestId('onboarding-tour-prompt')).toBeNull();
  });

  it('does not start the dashboard tour while the first-run setup probe is still running', async () => {
    currentDashboard.config.use_drive_cache = true;
    currentDashboard.config.onboarding_dismissed = false;
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'check_colab_setup') {
        // A slow `colab` CLI probe that ends up finding no CLI.
        await new Promise((r) => setTimeout(r, 700));
        return {
          cli_found: false,
          cli_path: null,
          cli_version: null,
          authenticated: false,
          error: null,
        } satisfies ColabSetupStatus;
      }
      return baseImpl(cmd, args);
    });
    render(<App />);
    await screen.findByTestId('onboarding-setup-card', {}, { timeout: 3000 });
    await new Promise((r) => setTimeout(r, 500));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('"Skip all tips" closes the tour, persists every page and no other page auto-opens', async () => {
    currentDashboard.config.completed_tour_sections = ['dashboard'];
    const baseImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'complete_tour_section') {
        const cur = currentDashboard.config.completed_tour_sections ?? [];
        if (!cur.includes(String(args?.section))) cur.push(String(args?.section));
        currentDashboard.config.completed_tour_sections = cur;
        return structuredClone(currentDashboard.config);
      }
      return baseImpl(cmd, args);
    });
    const user = userEvent.setup();
    render(<App />);
    const nav = await screen.findByRole('navigation');
    await user.click(within(nav).getByRole('button', { name: new RegExp(translationsEn.nav.chat) }));
    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    await user.click(within(dialog).getByRole('button', { name: translationsEn.tour.skipAll }));

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(await screen.findByText(translationsEn.tour.skippedAllToast)).toBeInTheDocument();
    await waitFor(() =>
      expect(currentDashboard.config.completed_tour_sections).toEqual(
        expect.arrayContaining(['dashboard', 'chat', 'flux', 'tts', 'mcp', 'logs', 'settings'])
      )
    );

    for (const view of ['flux', 'tts', 'mcp', 'logs', 'settings'] as const) {
      await user.click(within(nav).getByRole('button', { name: new RegExp(translationsEn.nav[view]) }));
      await new Promise((r) => setTimeout(r, 400));
      expect(screen.queryByRole('dialog'), `tour reopened on ${view}`).toBeNull();
    }
  });

  it('help menu reopens the setup checklist and can turn off every remaining tip', async () => {
    currentDashboard.config.completed_tour_sections = ['dashboard'];
    const user = userEvent.setup();
    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    const help = screen.getByRole('button', { name: translationsEn.topbar.tutorialTooltip });

    await user.click(help);
    await user.click(screen.getByTestId('help-setup-checklist'));
    expect(await screen.findByTestId('onboarding-setup-card')).toBeInTheDocument();

    await user.click(help);
    await user.click(screen.getByTestId('help-tips-off'));
    expect(await screen.findByText(translationsEn.tour.skippedAllToast)).toBeInTheDocument();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('complete_tour_section', expect.objectContaining({ section: 'settings' }))
    );
    const nav = screen.getByRole('navigation');
    await user.click(within(nav).getByRole('button', { name: new RegExp(translationsEn.nav.chat) }));
    await new Promise((r) => setTimeout(r, 400));
    expect(screen.queryByRole('dialog')).toBeNull();
    // Nothing left to turn off: the entry disappears.
    await user.click(help);
    expect(screen.queryByTestId('help-tips-off')).toBeNull();
  });

  it('skipping one page tour tells the user where to replay it', async () => {
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    const user = userEvent.setup();
    render(<App />);
    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    await user.click(within(dialog).getByRole('button', { name: translationsEn.tour.skip }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(await screen.findByText(translationsEn.tour.skippedToast)).toBeInTheDocument();
  });

  it('keeps keyboard focus on Back while stepping backwards through the tour', async () => {
    currentDashboard.config.completed_tour_sections = ['chat', 'flux', 'tts', 'mcp', 'logs', 'settings'];
    const user = userEvent.setup();
    render(<App />);
    const dialog = await screen.findByRole('dialog', {}, { timeout: 3000 });
    const next = () =>
      within(dialog).getByRole('button', {
        name: new RegExp(`${translationsEn.tour.next}|${translationsEn.tour.gotIt}`),
      });
    await waitFor(() => expect(document.activeElement).toBe(next()));
    await user.keyboard('{Enter}');
    await user.keyboard('{Enter}');
    const back = within(dialog).getByRole('button', { name: new RegExp(translationsEn.tour.back) });
    back.focus();
    await user.keyboard('{Enter}');
    expect(document.activeElement).toBe(back);
    expect(dialog.contains(document.activeElement)).toBe(true);
  });
  describe('live feeds (logs, MCP activity, updates, navigation)', () => {
    function logEntry(id: number, service: LogEntry['service'] = 'qwen_vl'): LogEntry {
      return {
        id,
        timestamp: new Date(Date.UTC(2026, 11, 10, 12, 0, id % 60)).toISOString(),
        service,
        level: 'info',
        message: `feed line ${id}`,
      };
    }

    function mcpRecord(id: string, status: McpCallRecord['status']): McpCallRecord {
      return {
        id,
        timestamp: '2026-12-10T12:00:00Z',
        client_name: 'claude',
        tool_name: `tool_${id}`,
        target_service: null,
        model_id: null,
        gpu: null,
        status,
        arguments_preview: '{}',
        result_preview: null,
        error: null,
        duration_ms: null,
        replay_recipe: null,
      };
    }

    function emit(event: string, payload: unknown) {
      const handler = listeners.get(event);
      if (!handler) throw new Error(`no listener for ${event}`);
      handler({ payload });
    }

    function overrideInvoke(extra: Record<string, (args?: Record<string, unknown>) => unknown>) {
      const baseImpl = invokeMock.getMockImplementation()!;
      invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) =>
        cmd in extra ? extra[cmd](args) : baseImpl(cmd, args)
      );
    }

    const consoleSection = () =>
      screen.getByRole('region', { name: translationsEn.dashboard.logsTitle });
    const consoleLines = () => consoleSection().querySelectorAll('.log-line');
    const nav = () => screen.getByRole('navigation');
    const navButton = (label: string) =>
      within(nav()).getByRole('button', { name: new RegExp(`^${label}`) });

    it('appends live logs once per id and shows the last 200 in the dashboard console', async () => {
      overrideInvoke({ get_logs: () => [logEntry(1), logEntry(2)] });
      render(<App />);
      await waitFor(() => expect(consoleLines()).toHaveLength(2));
      await waitFor(() => expect(listeners.has('log-appended')).toBe(true));

      act(() => {
        emit('log-appended', logEntry(2));
        emit('log-appended', logEntry(3));
      });
      expect(consoleLines()).toHaveLength(3);
      expect(within(consoleSection()).getByText('feed line 3')).toBeInTheDocument();

      act(() => {
        for (let i = 4; i < 300; i++) emit('log-appended', logEntry(i));
      });
      const lines = consoleLines();
      expect(lines).toHaveLength(200);
      expect(lines[0]).toHaveTextContent('feed line 100');
      expect(lines[199]).toHaveTextContent('feed line 299');
    });

    it('caps the live log buffer at 500 entries and filters the console by service', async () => {
      const user = userEvent.setup();
      render(<App />);
      await screen.findByTestId('service-card-qwen_vl');
      await waitFor(() => expect(listeners.has('log-appended')).toBe(true));

      // The first 100 entries are FLUX; once 600 arrive only the newest 500 (all Qwen) remain.
      act(() => {
        for (let i = 0; i < 600; i++) emit('log-appended', logEntry(i, i < 100 ? 'flux' : 'qwen_vl'));
      });
      await user.click(within(consoleSection()).getByRole('button', { name: 'Image Studio' }));
      expect(consoleLines()).toHaveLength(0);

      act(() => emit('log-appended', logEntry(600, 'flux')));
      expect(consoleLines()).toHaveLength(1);
      expect(consoleLines()[0]).toHaveTextContent('feed line 600');

      // The console filter survives navigating away from the dashboard and back.
      await user.click(navButton(translationsEn.nav.logs));
      await user.click(navButton(translationsEn.nav.dashboard));
      expect(
        within(consoleSection()).getByRole('button', { name: 'Image Studio' })
      ).toHaveAttribute('aria-pressed', 'true');
      expect(consoleLines()).toHaveLength(1);
    });

    it('clears logs for the filtered service only, then all logs', async () => {
      const user = userEvent.setup();
      overrideInvoke({
        get_logs: () => [logEntry(1, 'flux'), logEntry(2, 'qwen_vl'), logEntry(3, 'flux')],
      });
      render(<App />);
      await waitFor(() => expect(consoleLines()).toHaveLength(3));

      await user.click(within(consoleSection()).getByRole('button', { name: 'Image Studio' }));
      await user.click(
        within(consoleSection()).getByRole('button', { name: translationsEn.dashboard.logsClear })
      );
      expect(invokeMock).toHaveBeenCalledWith('clear_logs', { service: 'flux' });
      await waitFor(() => expect(consoleLines()).toHaveLength(0));

      await user.click(
        within(consoleSection()).getByRole('button', { name: translationsEn.dashboard.logsAll })
      );
      expect(consoleLines()).toHaveLength(1);
      expect(consoleLines()[0]).toHaveTextContent('feed line 2');

      await user.click(
        within(consoleSection()).getByRole('button', { name: translationsEn.dashboard.logsClear })
      );
      expect(invokeMock).toHaveBeenCalledWith('clear_logs', { service: null });
      await waitFor(() => expect(consoleLines()).toHaveLength(0));
    });

    it('shows live logs on the Logs page', async () => {
      const user = userEvent.setup();
      overrideInvoke({ get_logs: () => [logEntry(1)] });
      render(<App />);
      await screen.findByTestId('service-card-qwen_vl');
      await user.click(navButton(translationsEn.nav.logs));
      expect(await screen.findByText('feed line 1')).toBeInTheDocument();
      act(() => emit('log-appended', logEntry(2, 'flux')));
      expect(screen.getByText('feed line 2')).toBeInTheDocument();
    });

    it('updates MCP records in place, prepends new ones, caps at 200 and badges pending/running calls', async () => {
      const user = userEvent.setup();
      overrideInvoke({
        get_mcp_activity: () => [mcpRecord('a', 'pending_approval'), mcpRecord('b', 'completed')],
      });
      render(<App />);
      await screen.findByTestId('service-card-qwen_vl');
      const mcpNav = () => navButton(translationsEn.nav.mcp);
      await waitFor(() => expect(mcpNav().querySelector('.nav-badge')).toHaveTextContent('1'));

      act(() => emit('mcp-activity-updated', mcpRecord('a', 'completed')));
      expect(mcpNav().querySelector('.nav-badge')).toBeNull();

      act(() => {
        emit('mcp-activity-updated', mcpRecord('c', 'running'));
        emit('mcp-activity-updated', mcpRecord('d', 'pending_approval'));
      });
      expect(mcpNav().querySelector('.nav-badge')).toHaveTextContent('2');

      await user.click(mcpNav());
      await waitFor(() => expect(document.querySelectorAll('.mcp-audit-item')).toHaveLength(4));
      const tools = [...document.querySelectorAll('.mcp-audit-item strong')].map(
        (el) => el.textContent
      );
      expect(tools).toEqual(['tool_d', 'tool_c', 'tool_a', 'tool_b']);

      act(() => {
        for (let i = 0; i < 210; i++) emit('mcp-activity-updated', mcpRecord(`n${i}`, 'completed'));
      });
      const items = document.querySelectorAll('.mcp-audit-item');
      expect(items).toHaveLength(200);
      expect(items[0].querySelector('strong')).toHaveTextContent('tool_n209');
    });

    it('switches view on valid navigate-tab events and ignores unknown tabs', async () => {
      render(<App />);
      await screen.findByTestId('service-card-qwen_vl');
      await waitFor(() => expect(listeners.has('navigate-tab')).toBe(true));
      act(() => emit('navigate-tab', 'logs'));
      expect(navButton(translationsEn.nav.logs)).toHaveAttribute('aria-current', 'page');
      act(() => emit('navigate-tab', 'not-a-tab'));
      expect(navButton(translationsEn.nav.logs)).toHaveAttribute('aria-current', 'page');
      act(() => emit('navigate-tab', 'machines'));
      expect(screen.getByTestId('nav-machines')).toHaveAttribute('aria-current', 'page');
    });

    it('surfaces the cached and live update status and streams install progress to Settings', async () => {
      const user = userEvent.setup();
      const update = (latest: string): UpdateCheckResult => ({
        current_version: '0.2.5',
        latest_version: latest,
        update_available: true,
        no_releases_yet: false,
        release_name: null,
        release_notes: null,
        release_url: null,
        published_at: null,
        asset_name: null,
        asset_url: null,
        asset_size_bytes: null,
        install_mode: 'appimage',
        checked_at: '2026-12-10T12:00:00Z',
      });
      overrideInvoke({
        get_cached_update_status: () => update('0.3.0'),
        install_update: () => new Promise(() => {}),
      });
      render(<App />);
      expect(await screen.findByTestId('topbar-update-pill')).toHaveTextContent('v0.3.0');
      await waitFor(() => expect(listeners.has('update-available')).toBe(true));
      act(() => emit('update-available', update('0.4.0')));
      expect(screen.getByTestId('topbar-update-pill')).toHaveTextContent('v0.4.0');

      await user.click(screen.getByTestId('topbar-update-pill'));
      await user.click(await screen.findByTestId('install-update-btn'));
      const progress: UpdateProgressEvent = {
        stage: 'downloading',
        percent: 42,
        downloaded_bytes: 42,
        total_bytes: 100,
        message: 'downloading',
      };
      act(() => emit('update-progress', progress));
      expect(await screen.findByText('42%')).toBeInTheDocument();
    });

    it('removes every backend event listener when unmounted before subscribing finishes', async () => {
      const { unmount } = render(<App />);
      unmount();
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      expect([...listeners.keys()]).toEqual([]);
    });

    it('does not re-render the app shell for live logs or unchanged MCP badge counts', async () => {
      const user = userEvent.setup();
      let commits = 0;
      render(
        <Profiler id="app" onRender={() => (commits += 1)}>
          <App />
        </Profiler>
      );
      await screen.findByTestId('service-card-qwen_vl');
      await user.click(navButton(translationsEn.nav.settings));
      await userEvent.setup().click(await screen.findByRole('tab', { name: translationsEn.settings.sections.updates }));
      await screen.findByTestId('settings-updates-card');
      await waitFor(() => expect(listeners.has('log-appended')).toBe(true));
      await act(async () => {
        await new Promise((r) => setTimeout(r, 50));
      });

      commits = 0;
      act(() => {
        for (let i = 0; i < 20; i++) emit('log-appended', logEntry(1000 + i));
      });
      act(() => {
        for (let i = 0; i < 20; i++) emit('mcp-activity-updated', mcpRecord(`z${i}`, 'completed'));
      });
      expect(commits).toBe(0);
    });
  });

  it('opens Settings directly on the Hugging Face tab from a gated-model error on ServiceCard', async () => {
    const user = userEvent.setup();
    currentDashboard.catalog.push({
      id: 'bilge-gemma3-27b-translate',
      service: 'qwen_vl',
      name: 'BİLGE Gemma3 27B Translate',
      hf_repo: 'BILGEM-AI/Bilge-gemma3-27b-translate',
      recommended_gpu: 'A100',
      vram_gb: 20,
      description_en: 'Gated translation model',
      description_tr: 'Erişim onaylı çeviri modeli',
      supports_vision: true,
      supports_voice_clone: false,
      default_voice: null,
      requires_hf_token: true,
      custom_allowed: true,
      is_custom: false,
    });
    currentDashboard.config.services.qwen_vl.selected_model_id = 'bilge-gemma3-27b-translate';
    currentDashboard.services.qwen_vl.status = 'error';
    currentDashboard.services.qwen_vl.active_model_id = 'bilge-gemma3-27b-translate';
    currentDashboard.services.qwen_vl.error_code = 'HF_TOKEN_REQUIRED';
    currentDashboard.services.qwen_vl.error_message =
      'Hugging Face token required for `BİLGE Gemma3 27B Translate` (`BILGEM-AI/Bilge-gemma3-27b-translate`).';

    render(<App />);
    const hfBtn = await screen.findByTestId('service-open-hf-settings-qwen_vl');
    await user.click(hfBtn);

    const hfTab = await screen.findByRole('tab', { name: 'Hugging Face' });
    expect(hfTab).toHaveAttribute('aria-selected', 'true');
    const hfInput = screen.getByLabelText(translationsEn.settings.hfToken);
    expect(hfInput).toBeVisible();
  });

  it('shows an error toast on Dashboard when start_service or start_service_on_machine rejects without an inline card error, and suppresses duplicates when an inline error matches', async () => {
    const user = userEvent.setup();
    let mode: 'no-inline' | 'matching-inline' = 'no-inline';
    const prevImpl = invokeMock.getMockImplementation();
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_dashboard_state') return structuredClone(currentDashboard);
      if (cmd === 'get_logs') return [];
      if (cmd === 'get_mcp_activity') return [];
      if (cmd === 'list_machines') {
        return {
          machines: [
            {
              id: 'ep-idle-1',
              account_id: currentDashboard.active_account_id,
              name: 'idle-l4',
              origin: 'cli',
              hardware: 'L4',
              vram_gb: 24,
              service: null,
              status: 'running',
            },
          ],
          request: null,
        };
      }
      if (cmd === 'start_service') {
        if (mode === 'matching-inline') {
          currentDashboard.services.qwen_vl.status = 'error';
          currentDashboard.services.qwen_vl.error_code = 'HF_TOKEN_REQUIRED';
          currentDashboard.services.qwen_vl.error_message =
            'Hugging Face token required for BILGEM-AI/Bilge-gemma3-27b-translate';
          throw {
            code: 'HF_TOKEN_REQUIRED',
            message: 'Hugging Face token required for BILGEM-AI/Bilge-gemma3-27b-translate',
          };
        }
        throw new Error('Machine is no longer available');
      }
      if (cmd === 'start_service_on_machine') {
        throw new Error('Machine adoption failed');
      }
      return prevImpl ? prevImpl(cmd, args) : null;
    });

    render(<App />);
    const card = await screen.findByTestId('service-card-qwen_vl');

    // 1. Plain start rejects without setting runtime.error_message -> toast MUST appear.
    await user.click(within(card).getByRole('button', { name: translationsEn.services.start }));
    const region = document.querySelector('.toast-region') as HTMLElement;
    await waitFor(() => expect(region).toHaveTextContent('Machine is no longer available'));

    // Dismiss toast before next assertion.
    await user.click(within(region).getByRole('button', { name: translationsEn.toasts.dismiss }));
    await waitFor(() => expect(document.querySelector('.toast')).toBeNull());

    // 2. Start with matching inline error -> inline alert appears and NO duplicate toast.
    mode = 'matching-inline';
    await user.click(within(card).getByRole('button', { name: translationsEn.services.start }));
    await within(card).findByTestId('service-runtime-error');
    expect(document.querySelector('.toast')).toBeNull();

    // 3. start_service_on_machine rejects with sleeping/no inline error -> toast MUST appear.
    currentDashboard.services.qwen_vl.status = 'sleeping';
    currentDashboard.services.qwen_vl.error_code = null;
    currentDashboard.services.qwen_vl.error_message = null;
    const whereWrap = within(card).getByTestId('service-where-qwen_vl');
    await user.click(within(whereWrap).getByRole('button', { name: translationsEn.services.where }));
    await user.click(await screen.findByRole('option', { name: /idle-l4/ }));
    await user.click(within(card).getByRole('button', { name: translationsEn.services.startOnMachine }));
    await waitFor(() => expect(region).toHaveTextContent('Machine adoption failed'));
  });

  it('requires explicit confirmation for tray-confirm-action kill_all and quit events without bypassing on repeated or invalid events', async () => {
    const user = userEvent.setup();
    currentDashboard.services.qwen_vl.status = 'running';
    currentDashboard.usage.active_assignments = 1;

    render(<App />);
    await screen.findByTestId('service-card-qwen_vl');
    await waitFor(() => expect(listeners.has('tray-confirm-action')).toBe(true));

    const emitTray = (payload: unknown) => listeners.get('tray-confirm-action')?.({ payload });

    // Unknown/invalid payload does nothing
    act(() => emitTray({ action: 'unknown' }));
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(screen.queryByTestId('tray-quit-confirm-dialog')).not.toBeInTheDocument();

    // Tray kill_all opens confirmation dialog; repeated clicks do not bypass or call kill_all_vms
    act(() => emitTray({ action: 'kill_all' }));
    act(() => emitTray({ action: 'kill_all' }));
    expect(await screen.findByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    expect(screen.getByTestId('tray-confirm-warning')).toHaveTextContent(
      translationsEn.topbar.trayKillAllWarning
    );
    expect(invokeMock).not.toHaveBeenCalledWith('kill_all_vms');

    // Escape dismisses safely
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith('kill_all_vms');

    // Re-trigger and explicitly confirm -> calls kill_all_vms once
    act(() => emitTray({ action: 'kill_all' }));
    await user.click(await screen.findByTestId('confirm-shutdown'));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('kill_all_vms'));

    // Tray quit opens quit confirmation; Cancel prevents confirm_tray_quit
    act(() =>
      emitTray({
        action: 'quit',
      })
    );
    expect(await screen.findByTestId('tray-quit-confirm-dialog')).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith('confirm_tray_quit');

    await user.click(screen.getByTestId('cancel-tray-quit'));
    expect(screen.queryByTestId('tray-quit-confirm-dialog')).not.toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith('confirm_tray_quit');

    // Re-trigger and explicitly confirm -> calls confirm_tray_quit once
    act(() =>
      emitTray({
        action: 'quit',
      })
    );
    await user.click(await screen.findByTestId('confirm-tray-quit'));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('confirm_tray_quit'));
  });
});
