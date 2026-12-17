import { render, screen, within, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { SettingsPage } from './SettingsPage';
import { translations } from '../i18n/translations';
import type {
  AppConfig,
  ColabAccountSummary,
  DriveConnectionState,
  DriveStatus,
  OAuthPendingInfo,
} from '../types/api';

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  return {
    api_port: 8765,
    api_key: null,
    auto_wake: true,
    close_to_tray: true,
    hf_token: null,
    use_drive_cache: false,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    daily_cu_limit: 50,
    session_cu_limit: 20,
    language: 'en',
    tutorial_completed: true,
    tutorial_sha: null,
    completed_tour_sections: [],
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
    ...overrides,
  };
}

function makeAccounts(): ColabAccountSummary[] {
  return [
    {
      id: 'acc-1',
      email: 'acca@example.com',
      label: 'Primary',
      added_at: '2026-11-28T10:00:00Z',
      is_active: true,
      usage: {
        balance_cu: 98.4,
        usage_rate_per_hour: 1.96,
        active_assignments: 1,
        session_cu_spent: 2.1,
        daily_cu_spent: 5.4,
        daily_date: '2026-11-28',
        last_updated_at: '2026-11-28T12:00:00Z',
        last_refreshed_at: '2026-11-28T12:05:00Z',
        account_id: 'acc-1',
        guardrail_triggered: false,
        guardrail_reason: null,
        raw_output: null,
      },
    },
    {
      id: 'acc-2',
      email: 'accb@example.com',
      label: 'Backup',
      added_at: '2026-11-28T11:00:00Z',
      is_active: false,
      usage: {
        balance_cu: 31.2,
        usage_rate_per_hour: 0.0,
        active_assignments: 0,
        session_cu_spent: 0.0,
        daily_cu_spent: 0.8,
        daily_date: '2026-11-28',
        last_updated_at: '2026-11-28T11:30:00Z',
        last_refreshed_at: '2026-11-28T11:35:00Z',
        account_id: 'acc-2',
        guardrail_triggered: false,
        guardrail_reason: null,
        raw_output: null,
      },
    },
  ];
}

describe('SettingsPage (R3 Drive & R4 Multi-Account)', () => {
  it('replaces the redundant Models form with a link to the Models page and keeps Blender idle timeout', async () => {
    const user = userEvent.setup();
    const onOpenModelsPage = vi.fn();
    render(
      <SettingsPage
        config={makeConfig()}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onOpenModelsPage={onOpenModelsPage}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    await user.click(screen.getByRole('tab', { name: 'Models' }));
    expect(screen.queryByRole('textbox', { name: t.settings.hfRepoLabel })).toBeNull();
    await user.click(screen.getByTestId('settings-open-models-btn'));
    expect(onOpenModelsPage).toHaveBeenCalledTimes(1);
    expect(
      screen.getByLabelText(`${t.services.blender.title} — ${t.settings.idleSection}`)
    ).toBeInTheDocument();
  });

  const t = translations.en;

  it('preserves E2E selector invariants and toggles/saves Drive cache config', async () => {
    const user = userEvent.setup();
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);

    const { container } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    // Save button is the very first button.btn-primary on the page
    const primaryButtons = container.querySelectorAll('button.btn-primary');
    expect(primaryButtons.length).toBeGreaterThanOrEqual(1);
    expect(primaryButtons[0]).toHaveTextContent('Save');

    // Locate the cache path by its accessible label, independent of the advanced fields.
    const cards = Array.from(container.querySelectorAll('div.card'));
    const driveCard = cards.find((c) => c.textContent?.includes('Google Drive'));
    expect(driveCard).toBeDefined();
    const switches = driveCard!.querySelectorAll('button.switch');
    expect(switches).toHaveLength(1);
    const pathInput = screen.getByLabelText(t.settings.driveCachePath) as HTMLInputElement;
    expect(pathInput).toBeDisabled();

    await user.click(switches[0]);
    expect(pathInput).toBeEnabled();

    await user.clear(pathInput);
    await user.type(pathInput, '/content/drive/MyDrive/custom-cache');
    await user.click(primaryButtons[0]);

    await waitFor(() => {
      expect(onSaveConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          use_drive_cache: true,
          drive_cache_path: '/content/drive/MyDrive/custom-cache',
        })
      );
    });
  });

  it('shows how many page tours have been seen next to the replay button', () => {
    render(
      <SettingsPage
        config={makeConfig({ completed_tour_sections: ['dashboard', 'chat'] })}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByTestId('settings-guidance-progress')).toHaveTextContent('2 of 7 page tours seen');
  });

  it('groups general preferences and exposes one settings panel at a time', () => {
    const { container } = render(
      <SettingsPage
        config={makeConfig()}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const children = Array.from(container.querySelector('.settings-grid')!.children);
    expect(children).toHaveLength(4);
    expect(screen.getAllByRole('tab')).toHaveLength(6);
    expect(screen.getByRole('tabpanel')).toHaveAccessibleName('General');
    for (const child of children) {
      expect(child).toHaveClass('settings-grid-item');
      expect(child.firstElementChild).toHaveClass('card');
    }
    // The sections below the grid are cards too, App Updates included.
    for (const id of ['accounts-settings-card', 'settings-updates-card']) {
      expect(screen.getByTestId(id)).toHaveClass('card');
    }
  });

  it('renders all 5 DriveStatus states, connectDrive, auth_required URL, confirmDriveAuth, and drive_error', async () => {
    const user = userEvent.setup();
    const onConnectDrive = vi.fn().mockResolvedValue(undefined);
    const onConfirmDriveAuth = vi.fn().mockResolvedValue(undefined);

    const statuses: DriveStatus[] = [
      'disabled',
      'configured',
      'mounting',
      'auth_required',
      'mounted',
      'error',
    ];
    const { rerender } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
        onConfirmDriveAuth={onConfirmDriveAuth}
      />
    );

    for (const st of statuses) {
      const driveState: DriveConnectionState = {
        drive_status: st,
        drive_auth_url:
          st === 'auth_required' ? 'https://accounts.google.com/o/oauth2/auth?mock=1' : null,
        drive_error: st === 'error' ? 'Drive mount failed: permission denied' : null,
        drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      };
      rerender(
        <SettingsPage
        request={{ section: 'access' }}
          config={makeConfig({ use_drive_cache: true })}
          driveState={driveState}
          t={t}
          onSaveConfig={vi.fn().mockResolvedValue(undefined)}
          onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
          onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
          onResetAllTours={vi.fn().mockResolvedValue(undefined)}
          onConnectDrive={onConnectDrive}
          onConfirmDriveAuth={onConfirmDriveAuth}
        />
      );
      expect(screen.getByTestId('drive-status-badge')).toHaveTextContent(
        t.settings.driveStatusText[st]
      );
    }

    // Verify error box when error status is active
    expect(screen.getByTestId('drive-error-box')).toHaveTextContent(
      'Drive mount failed: permission denied'
    );
    await user.click(screen.getByRole('button', { name: /Retry Drive/i }));
    expect(onConnectDrive).toHaveBeenCalledTimes(1);

    // Switch to auth_required and confirm auth URL + confirmDriveAuth
    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?mock=1',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
        onConfirmDriveAuth={onConfirmDriveAuth}
      />
    );

    const authLink = screen.getByRole('link', {
      name: t.drive.openUrl,
    });
    expect(authLink).toHaveAttribute('href', 'https://accounts.google.com/o/oauth2/auth?mock=1');

    expect(screen.queryByRole('button', { name: t.settings.driveConnect })).toBeNull();
    await user.click(screen.getByRole('tab', { name: 'Hugging Face' }));
    await user.click(screen.getByRole('button', { name: /Confirm Drive Authorized/i }));
    expect(onConfirmDriveAuth).toHaveBeenCalledTimes(1);
  });

  it('displays per-account CU isolation and supports loopback + manual OAuth add, import CLI, refresh all, switch, and remove', async () => {
    const user = userEvent.setup();
    const pendingInfo: OAuthPendingInfo = {
      auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=teststate',
      state: 'teststate',
      redirect_uri: 'http://127.0.0.1:43210/callback',
    };

    const onStartAddAccount = vi.fn().mockResolvedValue(pendingInfo);
    const onCompleteAddAccount = vi.fn().mockResolvedValue(makeAccounts()[0]);
    const onImportCliAccount = vi.fn().mockResolvedValue(makeAccounts()[1]);
    const onRefreshAllAccountsUsage = vi.fn().mockResolvedValue(makeAccounts());
    const onSwitchAccount = vi.fn().mockResolvedValue(undefined);
    const onRemoveAccount = vi.fn().mockResolvedValue(undefined);
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        activeVms={0}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onStartAddAccount={onStartAddAccount}
        onCompleteAddAccount={onCompleteAddAccount}
        onImportCliAccount={onImportCliAccount}
        onRefreshAllAccountsUsage={onRefreshAllAccountsUsage}
        onSwitchAccount={onSwitchAccount}
        onRemoveAccount={onRemoveAccount}
      />
    );

    const row1 = screen.getByTestId('account-row-acc-1');
    const row2 = screen.getByTestId('account-row-acc-2');
    expect(row1).toHaveTextContent('acca@example.com');
    expect(row1).toHaveTextContent('98.4 CU');
    expect(row1).toHaveTextContent('1.96 CU/h');
    expect(row1).toHaveTextContent('Daily: 5.4');
    expect(row1).toHaveTextContent('Session: 2.1');
    expect(row1).toHaveTextContent('Active');

    expect(row2).toHaveTextContent('accb@example.com');
    expect(row2).toHaveTextContent('31.2 CU');
    expect(row2).toHaveTextContent('0.00 CU/h');
    expect(row2).toHaveTextContent('Daily: 0.8');

    // Contiguous "Add Account" button auto-opens browser and auto-completes loopback in one click
    const addBtn = screen.getByRole('button', { name: /add account/i });
    await user.click(addBtn);
    await waitFor(() => {
      expect(onStartAddAccount).toHaveBeenCalledTimes(1);
      expect(openSpy).toHaveBeenCalledWith(
        pendingInfo.auth_url,
        '_blank',
        'noopener,noreferrer'
      );
      expect(onCompleteAddAccount).toHaveBeenCalledWith(null);
    });

    // Re-open with pending loopback and test manual fallback submission
    onCompleteAddAccount.mockImplementationOnce(
      () => new Promise<ColabAccountSummary>(() => {})
    );
    await user.click(addBtn);
    const manualInput = await screen.findByPlaceholderText(t.accounts.oauthManualPlaceholder);
    await user.type(manualInput, 'http://127.0.0.1:43210/callback?code=authcode123&state=teststate');
    await user.click(screen.getByRole('button', { name: t.accounts.oauthManualSubmit }));
    expect(onCompleteAddAccount).toHaveBeenCalledWith(
      'http://127.0.0.1:43210/callback?code=authcode123&state=teststate'
    );

    // Import CLI, Refresh All CU, Switch, Remove
    await user.click(screen.getByRole('button', { name: /Import CLI Account/i }));
    expect(onImportCliAccount).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: /Refresh All CU/i }));
    expect(onRefreshAllAccountsUsage).toHaveBeenCalledTimes(1);

    const switchButtons = screen.getAllByRole('button', { name: t.accounts.switch });
    expect(switchButtons[0]).toBeDisabled();
    expect(switchButtons[1]).toBeEnabled();
    await user.click(switchButtons[1]);
    expect(onSwitchAccount).toHaveBeenCalledWith('acc-2');

    const removeButtons = screen.getAllByRole('button', { name: t.accounts.remove });
    await user.click(removeButtons[1]);
    expect(onRemoveAccount).toHaveBeenCalledWith('acc-2');

    openSpy.mockRestore();
  });

  it('shows active VM warning banner and surfaces backend active-VM rejection on remove/switch', async () => {
    const user = userEvent.setup();
    const onRemoveAccount = vi
      .fn()
      .mockRejectedValue(
        new Error('Cannot remove the active account while services are active (qwen_vl).')
      );

    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        activeVms={1}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onRemoveAccount={onRemoveAccount}
      />
    );

    expect(screen.getByTestId('accounts-vm-warning')).toHaveTextContent(t.accounts.activeVmWarning);
    const removeButtons = screen.getAllByRole('button', { name: t.accounts.remove });
    await user.click(removeButtons[0]);

    expect(await screen.findByTestId('accounts-error-box')).toHaveTextContent(
      t.errors.activeVmsBlock
    );
  });

  it('preserves unsaved draft edits across identical config object references and syncs genuine updates', async () => {
    const user = userEvent.setup();
    const initialConfig = makeConfig({ use_drive_cache: false });
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);

    const { container, rerender } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={initialConfig}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const driveCard = Array.from(container.querySelectorAll('div.card')).find((c) =>
      c.textContent?.includes('Google Drive')
    )!;
    const driveSwitch = driveCard.querySelector('button.switch')!;
    const pathInput = screen.getByLabelText(t.settings.driveCachePath) as HTMLInputElement;

    await user.click(driveSwitch);
    await user.clear(pathInput);
    await user.type(pathInput, '/content/drive/MyDrive/unsaved-edit');
    expect(pathInput.value).toBe('/content/drive/MyDrive/unsaved-edit');

    // Rerender with a new object reference holding identical config values (simulates poll)
    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(pathInput.value).toBe('/content/drive/MyDrive/unsaved-edit');
    expect(driveSwitch).toHaveClass('on');

    // Genuine backend config update still syncs draft
    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({
          use_drive_cache: true,
          drive_cache_path: '/content/drive/MyDrive/saved-from-backend',
        })}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(pathInput.value).toBe('/content/drive/MyDrive/saved-from-backend');
  });

  it('keeps manual submit and cancel enabled while loopback OAuth is waiting and supersedes stale loopback promise', async () => {
    const user = userEvent.setup();
    const pendingInfo: OAuthPendingInfo = {
      auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=loopback',
      state: 'loopback',
      redirect_uri: 'http://127.0.0.1:43210/callback',
    };

    let rejectLoopback!: (err: Error) => void;
    let resolveManual!: (acc: ColabAccountSummary) => void;

    const onStartAddAccount = vi.fn().mockResolvedValue(pendingInfo);
    const onCompleteAddAccount = vi.fn((code?: string | null) => {
      if (code == null) {
        return new Promise<ColabAccountSummary>((_, reject) => {
          rejectLoopback = reject;
        });
      }
      return new Promise<ColabAccountSummary>((resolve) => {
        resolveManual = resolve;
      });
    });

    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onStartAddAccount={onStartAddAccount}
        onCompleteAddAccount={onCompleteAddAccount}
      />
    );

    // 1. Manual submit supersedes auto-started in-flight loopback
    await user.click(screen.getByRole('button', { name: /add account/i }));
    expect(await screen.findByTestId('oauth-loopback-waiting')).toBeInTheDocument();
    const cancelBtn = screen.getByRole('button', { name: t.accounts.cancel });
    const manualInput = screen.getByPlaceholderText(t.accounts.oauthManualPlaceholder);
    const submitBtn = screen.getByRole('button', { name: t.accounts.oauthManualSubmit });
    expect(cancelBtn).toBeEnabled();

    await user.type(manualInput, 'manual-fallback-code');
    expect(submitBtn).toBeEnabled();

    await user.click(submitBtn);
    expect(onCompleteAddAccount).toHaveBeenCalledWith('manual-fallback-code');

    // Late rejection of superseded loopback promise must be ignored
    rejectLoopback(new Error('Loopback aborted by manual code'));
    await waitFor(() => {
      expect(screen.queryByTestId('accounts-error-box')).not.toBeInTheDocument();
    });
    expect(screen.getByTestId('oauth-pending-box')).toBeInTheDocument();

    resolveManual(makeAccounts()[1]);
    await waitFor(() => {
      expect(screen.queryByTestId('oauth-pending-box')).not.toBeInTheDocument();
    });

    // 2. Cancel supersedes auto-started in-flight loopback and clears any prior error
    let rejectLoopback2!: (err: Error) => void;
    onCompleteAddAccount.mockImplementationOnce(
      () =>
        new Promise<ColabAccountSummary>((_, reject) => {
          rejectLoopback2 = reject;
        })
    );

    await user.click(screen.getByRole('button', { name: /add account/i }));
    expect(await screen.findByTestId('oauth-loopback-waiting')).toBeInTheDocument();
    const cancelBtn2 = screen.getByRole('button', { name: t.accounts.cancel });
    expect(cancelBtn2).toBeEnabled();
    await user.click(cancelBtn2);

    expect(screen.queryByTestId('oauth-pending-box')).not.toBeInTheDocument();
    rejectLoopback2(new Error('Loopback listener timed out'));
    await waitFor(() => {
      expect(screen.queryByTestId('accounts-error-box')).not.toBeInTheDocument();
    });

    openSpy.mockRestore();
  });

  it('clears stale driveActionError when driveState transitions to mounted or disabled', async () => {
    const user = userEvent.setup();
    const onConnectDrive = vi
      .fn()
      .mockRejectedValue(new Error('No active Colab VM is running.'));

    const { rerender } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'error',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
      />
    );

    await user.click(screen.getByRole('button', { name: /Retry Drive/i }));
    expect(await screen.findByTestId('drive-error-box')).toHaveTextContent(
      'No active Colab VM is running.'
    );

    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'mounted',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
      />
    );

    expect(screen.queryByTestId('drive-error-box')).not.toBeInTheDocument();

    // Also verify disabled clears driveActionError
    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?mock=1',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
      />
    );
    await user.click(screen.getByRole('button', { name: /Connect Drive/i }));
    expect(await screen.findByTestId('drive-error-box')).toHaveTextContent(
      'No active Colab VM is running.'
    );

    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
      />
    );

    expect(screen.queryByTestId('drive-error-box')).not.toBeInTheDocument();
  });

  it('uses activeAccountId over stale acc.is_active when highlighting active account row', () => {
    const mismatched = makeAccounts().map((a) => ({ ...a, is_active: true }));
    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        accounts={mismatched}
        activeAccountId="acc-2"
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(screen.getByTestId('account-row-acc-1')).not.toHaveClass('active');
    expect(screen.getByTestId('account-row-acc-2')).toHaveClass('active');
  });

  it('clears driveActionError when starting disabled, failing connectDrive, toggling use_drive_cache off, and saving', async () => {
    const user = userEvent.setup();
    const onConnectDrive = vi
      .fn()
      .mockRejectedValue(new Error('No active Colab VM is running.'));
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);

    const { container } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        driveState={{
          drive_status: 'disabled',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={onConnectDrive}
      />
    );

    const driveCard = Array.from(container.querySelectorAll('div.card')).find((c) =>
      c.textContent?.includes('Google Drive')
    )!;
    const driveSwitch = driveCard.querySelector('button.switch')!;

    // Toggle Drive cache ON, attempt Connect Drive -> shows drive-error-box
    await user.click(driveSwitch);
    await user.click(screen.getByRole('button', { name: /Connect Drive/i }));

    expect(await screen.findByTestId('drive-error-box')).toHaveTextContent(
      'No active Colab VM is running.'
    );

    // Toggle Drive cache OFF and click Save -> clears drive-error-box even though drive_status stayed 'disabled'
    await user.click(driveSwitch);
    const saveButton = container.querySelector('button.btn-primary')!;
    await user.click(saveButton);

    await waitFor(() => {
      expect(onSaveConfig).toHaveBeenCalledWith(
        expect.objectContaining({ use_drive_cache: false })
      );
      expect(screen.queryByTestId('drive-error-box')).not.toBeInTheDocument();
    });
  });

  it('invokes onCancelAddAccount when cancelling OAuth flow', async () => {
    const user = userEvent.setup();
    const pendingInfo: OAuthPendingInfo = {
      auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=cancel',
      state: 'cancel',
      redirect_uri: 'http://127.0.0.1:43210/callback',
    };
    const onCancelAddAccount = vi.fn();
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onStartAddAccount={vi.fn().mockResolvedValue(pendingInfo)}
        onCompleteAddAccount={vi.fn(() => new Promise<ColabAccountSummary>(() => {}))}
        onCancelAddAccount={onCancelAddAccount}
      />
    );

    await user.click(screen.getByRole('button', { name: /add account/i }));
    expect(await screen.findByTestId('oauth-loopback-waiting')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: t.accounts.cancel }));

    expect(onCancelAddAccount).toHaveBeenCalledTimes(1);
    openSpy.mockRestore();
  });

  it('surfaces reauth_required badge/button and stop-and-switch action when active VMs exist', async () => {
    const user = userEvent.setup();
    const accounts = makeAccounts();
    accounts[1].reauth_required = true;
    const onStartAddAccount = vi.fn().mockResolvedValue({
      auth_url: 'https://accounts.google.com/o/oauth2/v2/auth?state=reauth',
      state: 'reauth',
      redirect_uri: 'http://127.0.0.1:43210/callback',
    });
    const onSwitchAccountWithStop = vi.fn().mockResolvedValue(undefined);
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    render(
      <SettingsPage
        request={{ section: 'accounts' }}
        config={makeConfig()}
        accounts={accounts}
        activeAccountId="acc-1"
        activeVms={1}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onStartAddAccount={onStartAddAccount}
        onCompleteAddAccount={vi.fn(() => new Promise<ColabAccountSummary>(() => {}))}
        onSwitchAccountWithStop={onSwitchAccountWithStop}
      />
    );

    expect(screen.getByTestId('account-reauth-badge-acc-2')).toHaveTextContent(
      t.accounts.reauthRequired
    );
    await user.click(screen.getByTestId('account-stop-switch-acc-2'));
    expect(onSwitchAccountWithStop).toHaveBeenCalledWith('acc-2');

    await user.click(screen.getByTestId('account-reauth-btn-acc-2'));
    expect(onStartAddAccount).toHaveBeenCalledTimes(1);
    openSpy.mockRestore();
  });

  it('shows no-VM hint for configured Drive and triggers Setup Check callback', async () => {
    const user = userEvent.setup();
    const onOpenOnboarding = vi.fn();
    render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'configured',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        activeVms={0}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onOpenOnboarding={onOpenOnboarding}
      />
    );

    expect(screen.getByTestId('drive-status-badge')).toHaveTextContent(t.settings.driveStatusText.configured);
    expect(screen.getByTestId('drive-no-vm-hint')).toHaveTextContent(t.drive.noVmHint);
    await user.click(screen.getByRole('tab', { name: t.settings.sections.general }));
    await user.click(screen.getByTestId('settings-setup-check-btn'));
    expect(onOpenOnboarding).toHaveBeenCalledTimes(1);
  });

  it('displays visible dual router URLs with copy buttons, updates live on port change, and supports key generate/toggle/copy/clear', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);

    const { container } = render(
      <SettingsPage
        request={{ section: 'api' }}
        config={makeConfig({ api_port: 8765, api_key: null })}
        openaiBaseUrl="http://127.0.0.1:8765/openai/v1"
        anthropicBaseUrl="http://127.0.0.1:8765/anthropic"
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    // Local API card heading matches E2E regex and Save remains first btn-primary
    const primaryButtons = container.querySelectorAll('button.btn-primary');
    expect(primaryButtons[0]).toHaveTextContent('Save');
    const apiHeading = Array.from(container.querySelectorAll('h3')).find((h) =>
      /Local (OpenAI )?API|API Router|Dual .*API|Yerel .*API/i.test(h.textContent ?? '')
    );
    expect(apiHeading).toBeDefined();

    // Visible <code> elements for both router URLs
    const openaiRow = screen.getByTestId('settings-openai-url-row');
    const anthropicRow = screen.getByTestId('settings-anthropic-url-row');
    expect(openaiRow.querySelector('code')?.textContent).toBe('http://127.0.0.1:8765/openai/v1');
    expect(anthropicRow.querySelector('code')?.textContent).toBe('http://127.0.0.1:8765/anthropic');

    await user.click(screen.getByTestId('settings-copy-openai-url'));
    expect(writeText).toHaveBeenCalledWith('http://127.0.0.1:8765/openai/v1');
    await user.click(screen.getByTestId('settings-copy-anthropic-url'));
    expect(writeText).toHaveBeenCalledWith('http://127.0.0.1:8765/anthropic');

    // Editing api_port updates visible router URLs live
    const apiCard = openaiRow.closest('div.card')!;
    const portInput = apiCard.querySelector('input[type="number"]') as HTMLInputElement;
    await user.clear(portInput);
    await user.type(portInput, '9432');
    expect(openaiRow.querySelector('code')?.textContent).toBe('http://127.0.0.1:9432/openai/v1');
    expect(anthropicRow.querySelector('code')?.textContent).toBe('http://127.0.0.1:9432/anthropic');

    // Generate, toggle visibility, copy, and clear API key
    const keyInput = screen.getByTestId('settings-api-key-input') as HTMLInputElement;
    expect(keyInput.type).toBe('password');
    await user.click(screen.getByRole('button', { name: t.settings.generateKey }));
    expect(keyInput.value).toMatch(/^sk-colab-[0-9a-f]{48}$/);

    await user.click(screen.getByTestId('settings-toggle-api-key'));
    expect(keyInput.type).toBe('text');
    await user.click(screen.getByTestId('settings-toggle-api-key'));
    expect(keyInput.type).toBe('password');

    const generated = keyInput.value;
    await user.click(screen.getByTestId('settings-copy-api-key'));
    expect(writeText).toHaveBeenCalledWith(generated);

    // Clear key and verify Save persists api_key: null and new port 9432
    await user.click(screen.getByTestId('settings-clear-api-key'));
    expect(keyInput.value).toBe('');

    await user.click(primaryButtons[0]);
    await waitFor(() => {
      expect(onSaveConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          api_port: 9432,
          api_key: null,
        })
      );
    });
  });
  it('saves non-positive CU guardrail limits as unlimited (null) instead of a silently ignored number', async () => {
    const user = userEvent.setup();
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsPage
        config={makeConfig({ daily_cu_limit: 50, session_cu_limit: 20 })}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const [dailyInput, sessionInput] = screen.getAllByPlaceholderText(
      t.settings.unlimitedPlaceholder
    ) as HTMLInputElement[];
    await user.clear(dailyInput);
    await user.type(dailyInput, '-5');
    await user.clear(sessionInput);
    await user.type(sessionInput, '0');
    await user.click(screen.getByRole('button', { name: t.settings.save }));

    await waitFor(() => expect(onSaveConfig).toHaveBeenCalledTimes(1));
    const saved = onSaveConfig.mock.calls[0][0] as AppConfig;
    // The backend guardrail only enforces limits > 0; anything else must be shown as unlimited.
    expect(saved.daily_cu_limit).toBeNull();
    expect(saved.session_cu_limit).toBeNull();
    expect(dailyInput.value).toBe('');
    expect(sessionInput.value).toBe('');
  });

  it('keeps a valid fractional CU limit as-is', async () => {
    const user = userEvent.setup();
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsPage
        config={makeConfig({ daily_cu_limit: null, session_cu_limit: null })}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const [dailyInput] = screen.getAllByPlaceholderText(t.settings.unlimitedPlaceholder) as HTMLInputElement[];
    await user.type(dailyInput, '12.5');
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    await waitFor(() => expect(onSaveConfig).toHaveBeenCalledTimes(1));
    expect((onSaveConfig.mock.calls[0][0] as AppConfig).daily_cu_limit).toBe(12.5);
  });

  it('lets numeric settings be cleared and retyped, then saves the clamped values', async () => {
    const user = userEvent.setup();
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsPage
        config={makeConfig()}
        t={t}
        onSaveConfig={onSaveConfig}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const idle = screen.getByLabelText(`${t.services.qwen_vl.title} — ${t.settings.idleSection}`) as HTMLInputElement;
    expect(idle.value).toBe('15');
    await user.click(idle);
    await user.keyboard('{Backspace}{Backspace}');
    expect(idle.value).toBe('');
    await user.keyboard('30');
    expect(idle.value).toBe('30');

    const cooldown = screen.getByLabelText(t.settings.retryCooldownLabel) as HTMLInputElement;
    await user.clear(cooldown);
    await user.type(cooldown, '1');
    expect(cooldown.value).toBe('1');
    expect(screen.getByRole('alert')).toHaveTextContent('5');
    await user.tab();
    expect(cooldown.value).toBe('5');

    await user.click(screen.getByRole('tab', { name: t.settings.sections.api }));
    const mcp = screen.getByLabelText(t.settings.mcpPort) as HTMLInputElement;
    await user.clear(mcp);
    await user.type(mcp, '99999');
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    await waitFor(() => expect(onSaveConfig).toHaveBeenCalledTimes(1));
    const saved = onSaveConfig.mock.calls[0][0] as AppConfig;
    expect(saved.services.qwen_vl.idle_timeout_minutes).toBe(30);
    expect(saved.provision_retry_cooldown_secs).toBe(5);
    expect(saved.mcp_port).toBe(65535);
  });
});

describe('SettingsPage error sanitizing', () => {
  const t = translations.en;
  const LEAK =
    'Error: failed to write /' + 'home/alice/.config/colab-dashboard/config.json: Permission denied Bearer abc.def.ghi';

  it('shows a sanitized save error instead of the raw backend text', async () => {
    const user = userEvent.setup();
    render(
      <SettingsPage
        config={makeConfig()}
        t={t}
        onSaveConfig={vi.fn().mockRejectedValue(new Error(LEAK))}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    const box = await screen.findByTestId('settings-save-error');
    expect(box).toHaveTextContent('Permission denied');
    expect(box).toHaveTextContent(t.settings.saveErrorHint);
    expect(box.textContent).not.toMatch(/\/home\/alice|abc\.def\.ghi|^Error:/);
  });

  it('sanitizes the backend drive_error shown in the Drive card', () => {
    render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          drive_status: 'error',
          drive_auth_url: null,
          drive_error: 'mount failed: /' + 'home/alice/.cache/drive Bearer xyz.secret',
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const box = screen.getByTestId('drive-error-box');
    expect(box).toHaveTextContent('mount failed');
    expect(box).toHaveTextContent(t.drive.settingsErrorHint);
    expect(box.textContent).not.toMatch(/\/home\/alice|xyz\.secret/);
  });
});

describe('SettingsPage own Google OAuth client for the Drive login', () => {
  const t = translations.en;
  const DRIVE = {
    drive_status: 'configured' as DriveStatus,
    drive_auth_url: null,
    drive_error: null,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
  };

  function renderPage(
    config: AppConfig,
    driveState: DriveConnectionState = DRIVE,
    onSaveConfig = vi.fn().mockResolvedValue(undefined)
  ) {
    render(
      <SettingsPage
        request={{ section: 'access' }}
        config={config}
        driveState={driveState}
        t={t}
        onSaveConfig={onSaveConfig}
        onConnectDrive={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    return onSaveConfig;
  }

  it('is closed and empty by default, and saves nothing new (default Colab OAuth client stays)', async () => {
    const user = userEvent.setup();
    const onSave = renderPage(makeConfig());
    expect(screen.getByTestId('drive-client')).not.toBeVisible();
    expect(screen.getByLabelText(t.settings.hfToken)).not.toBeVisible();
    expect(screen.getByRole('tab', { name: 'Google Drive', selected: true })).toHaveTextContent('Google Drive');
    expect(screen.queryByTestId('drive-client-reauth')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    // The config never had the fields (older backend): the save does not invent them.
    expect(onSave.mock.calls[0][0]).not.toHaveProperty('drive_client_id');
    expect(onSave.mock.calls[0][0]).not.toHaveProperty('drive_client_secret');
  });

  it('keeps a masked wizard draft across page tabs and Drive refreshes, then saves from Review', async () => {
    const user = userEvent.setup();
    const save = vi.fn().mockResolvedValue(undefined);
    const props = {
      config: makeConfig(), t, onSaveConfig: save, onAddCustomModel: vi.fn(),
      onRemoveCustomModel: vi.fn(), onResetAllTours: vi.fn(),
    };
    const { rerender } = render(<SettingsPage {...props} />);
    const general = screen.getByRole('tab', { name: 'General' });
    await user.click(general);
    await user.keyboard('{ArrowRight}');
    const access = screen.getByRole('tab', { name: 'Model access' });
    expect(access).toHaveFocus();
    await user.click(screen.getByRole('button', { name: 'Next' }));
    const token = screen.getByLabelText(t.settings.hfToken);
    await user.type(token, 'synthetic-private-value');
    await user.click(screen.getByRole('button', { name: t.settings.showKey }));
    expect(token).toHaveAttribute('type', 'text');
    await user.click(general);
    rerender(<SettingsPage {...props} config={makeConfig({ use_drive_cache: true })} />);
    await user.click(access);
    expect(token).toHaveAttribute('type', 'password');
    expect(token).toHaveValue('synthetic-private-value');
    await user.click(screen.getByRole('button', { name: t.settings.wizard.reviewAction }));
    const review = screen.getByRole('tabpanel', { name: 'Review' });
    expect(review).not.toHaveTextContent('synthetic-private-value');
    expect(review).toHaveTextContent(props.config.drive_cache_path);
    expect(save).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: t.settings.wizard.finish }));
    expect(save).toHaveBeenCalledWith(expect.objectContaining({
      hf_token: 'synthetic-private-value', use_drive_cache: true,
    }));
  });

  it('navigates tabs by keyboard, preserves edits, and masks credentials on return', async () => {
    const user = userEvent.setup();
    const save = renderPage(makeConfig());
    const drive = screen.getByRole('tab', { name: 'Google Drive' });
    const hf = screen.getByRole('tab', { name: 'Hugging Face' });
    const review = screen.getByRole('tab', { name: t.settings.wizard.review });
    await user.click(screen.getByRole('switch', { name: t.settings.useDriveCache }));
    await user.click(drive);
    await user.keyboard('{ArrowLeft}');
    expect(review).toHaveFocus();
    expect(screen.getByRole('tabpanel', { name: 'Review' })).toBeVisible();
    await user.keyboard('{Home}{ArrowRight}');
    expect(hf).toHaveFocus();
    expect(hf).toHaveAttribute('aria-selected', 'true');
    const panel = screen.getByRole('tabpanel', { name: 'Hugging Face' });
    expect(hf).toHaveAttribute('aria-controls', panel.id);
    const token = within(panel).getByLabelText(t.settings.hfToken);
    await user.type(token, 'example');
    await user.click(within(panel).getByRole('button', { name: t.settings.showKey }));
    expect(token).toHaveAttribute('type', 'text');
    await user.click(drive);
    expect(screen.getByRole('switch', { name: t.settings.useDriveCache })).toBeChecked();
    await user.keyboard('{End}');
    expect(review).toHaveFocus();
    await user.keyboard('{ArrowLeft}');
    expect(token).toHaveAttribute('type', 'password');
    expect(token).toHaveValue('example');
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ hf_token: 'example', use_drive_cache: true }));
  });

  it('saves a trimmed client, hides the secret by default and asks to save before connecting', async () => {
    const user = userEvent.setup();
    const onSave = renderPage(makeConfig({ use_drive_cache: true }));
    await user.click(screen.getByRole('button', { name: /Advanced OAuth/ }));
    const id = screen.getByLabelText(t.settings.driveClientId) as HTMLInputElement;
    const secret = screen.getByLabelText(t.settings.driveClientSecret) as HTMLInputElement;
    expect(secret.type).toBe('password');

    await user.type(id, '  my-client.apps.example  ');
    expect(screen.getByTestId('drive-client-secret-missing')).toHaveTextContent(
      t.settings.driveClientSecretMissing
    );
    expect(screen.getByTestId('drive-client-save-first')).toBeInTheDocument();
    expect(screen.getByTestId('drive-desktop-connect')).toBeDisabled();
    await user.type(secret, ' my-client-secret ');
    expect(screen.queryByTestId('drive-client-secret-missing')).not.toBeInTheDocument();
    expect(screen.getByTestId('drive-desktop-connect')).toBeDisabled();

    const card = screen.getByTestId('drive-client');
    await user.click(within(card).getByRole('button', { name: t.settings.showKey }));
    expect(secret.type).toBe('text');

    await user.click(screen.getByRole('button', { name: t.settings.save }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(onSave.mock.calls[0][0]).toMatchObject({
      drive_client_id: 'my-client.apps.example',
      drive_client_secret: 'my-client-secret',
    });
  });

  it('clearing both fields saves null again', async () => {
    const user = userEvent.setup();
    const onSave = renderPage(
      makeConfig({ drive_client_id: 'my-client.apps.example', drive_client_secret: 'my-secret' })
    );
    await user.click(screen.getByRole('button', { name: /Advanced OAuth/ }));
    expect(screen.getByTestId('drive-client')).toBeVisible();
    await user.clear(screen.getByLabelText(t.settings.driveClientId));
    await user.clear(screen.getByLabelText(t.settings.driveClientSecret));
    await user.click(screen.getByRole('button', { name: t.settings.save }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(onSave.mock.calls[0][0]).toMatchObject({
      drive_client_id: null,
      drive_client_secret: null,
    });
  });

  it('explains what to do when the saved login belongs to another client, in both directions', () => {
    renderPage(
      makeConfig({
        use_drive_cache: true,
        drive_client_id: 'my-client.apps.example',
        drive_client_secret: 'my-secret',
      }),
      { ...DRIVE, drive_persistent_configured: true, drive_client_reauth_needed: true }
    );
    expect(screen.getByTestId('drive-client-reauth')).toHaveTextContent(t.settings.driveClientReauth);
    expect(screen.queryByTestId('drive-client-in-use')).not.toBeInTheDocument();
    const reconnect = screen.getByTestId('drive-desktop-connect');
    expect(reconnect).toBeEnabled();
    expect(reconnect).toHaveTextContent(t.settings.driveDesktopCacheReconnect);
  });

  it('shows a hint when a login made with an own client outlives the setting', async () => {
    const user = userEvent.setup();
    renderPage(makeConfig({ use_drive_cache: true }), {
      ...DRIVE,
      drive_persistent_configured: true,
      drive_client_reauth_needed: true,
    });
    await user.click(screen.getByRole('button', { name: /Advanced OAuth/ }));
    expect(screen.getByTestId('drive-client')).toBeVisible();
    expect(screen.getByTestId('drive-client-reauth')).toHaveTextContent(
      t.settings.driveClientReauthShared
    );
  });

  it('with the model cache off exposes desktop reconnect and disconnect without VM connect', async () => {
    const tauriApi = await import('../api/tauri');
    const setupSpy = vi.spyOn(tauriApi, 'setupPersistentDrive').mockResolvedValueOnce({
      ...DRIVE,
      drive_persistent_configured: true,
      drive_client_reauth_needed: false,
    });
    const inspectSpy = vi.spyOn(tauriApi, 'inspectDriveCache');

    const user = userEvent.setup();
    renderPage(
      makeConfig({
        use_drive_cache: false,
        drive_client_id: 'my-client.apps.example',
        drive_client_secret: 'my-secret',
      }),
      { ...DRIVE, drive_persistent_configured: true, drive_client_reauth_needed: true }
    );
    expect(screen.getByTestId('drive-desktop-disconnect')).toBeEnabled();
    expect(screen.getByRole('button', { name: t.settings.drivePersistentClear })).toBeEnabled();
    const reconnect = screen.getByTestId('drive-desktop-connect');
    expect(reconnect).toBeEnabled();
    expect(reconnect).toHaveTextContent(t.settings.driveDesktopCacheReconnect);
    expect(screen.queryByRole('button', { name: t.settings.driveConnect })).not.toBeInTheDocument();
    expect(screen.queryByTestId('drive-desktop-cache-inspect')).not.toBeInTheDocument();
    expect(screen.queryByTestId('settings-open-drive-cache-btn')).not.toBeInTheDocument();

    await user.click(reconnect);
    await waitFor(() => expect(setupSpy).toHaveBeenCalledTimes(1));
    expect(inspectSpy).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: /Advanced OAuth/ }));
    expect(screen.getByTestId('drive-client-reauth')).toHaveTextContent(t.settings.driveClientReauth);

    setupSpy.mockRestore();
    inspectSpy.mockRestore();
  });

  it('confirms when the saved login already uses the configured client', () => {
    renderPage(
      makeConfig({
        use_drive_cache: true,
        drive_client_id: 'my-client.apps.example',
        drive_client_secret: 'my-secret',
      }),
      { ...DRIVE, drive_persistent_configured: true, drive_client_reauth_needed: false }
    );
    expect(screen.getByTestId('drive-client-in-use')).toHaveTextContent(t.settings.driveClientInUse);
    expect(screen.queryByTestId('drive-client-reauth')).not.toBeInTheDocument();
  });

  it('has the same keys in Turkish', () => {
    for (const key of Object.keys(t.settings).filter((k) => k.startsWith('driveClient'))) {
      const tr = (translations.tr.settings as unknown as Record<string, string>)[key];
      expect(tr, key).toBeTruthy();
    }
    for (const key of Object.keys(t.settings).filter((k) => k.startsWith('driveDesktopCache'))) {
      const tr = (translations.tr.settings as unknown as Record<string, string>)[key];
      expect(tr, key).toBeTruthy();
    }
    expect(translations.tr.drive.authAutoChecking).toBeTruthy();
    expect(translations.tr.drive.authManualFallback).toBeTruthy();
  });

  it('shows auto-checking vs manual-fallback status in Settings Drive auth box', () => {
    const { rerender } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          ...DRIVE,
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?settings=13',
          drive_auth_auto_detect: 'checking',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={vi.fn().mockResolvedValue(undefined)}
        onConfirmDriveAuth={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByTestId('drive-auth-box')).not.toHaveTextContent(/then confirm here/i);
    expect(screen.queryByTestId('settings-drive-auth-manual-fallback')).not.toBeInTheDocument();
    expect(screen.getByTestId('settings-drive-auth-auto-checking')).toHaveTextContent(
      t.drive.authAutoChecking
    );
    expect(screen.getByRole('button', { name: t.settings.driveConfirmAuth })).toBeEnabled();

    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: true })}
        driveState={{
          ...DRIVE,
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?settings=13',
          drive_auth_auto_detect: 'manual_only',
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={vi.fn().mockResolvedValue(undefined)}
        onConfirmDriveAuth={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByTestId('settings-drive-auth-manual-fallback')).toHaveTextContent(
      t.drive.authManualFallback
    );
  });

  it('exposes desktop Google Drive connect and disconnect when Drive cache is disabled, while hiding cache-only controls', async () => {
    const tauriApi = await import('../api/tauri');
    const setupSpy = vi.spyOn(tauriApi, 'setupPersistentDrive').mockResolvedValueOnce({
      ...DRIVE,
      drive_persistent_configured: true,
    });
    const clearSpy = vi.spyOn(tauriApi, 'clearPersistentDrive').mockResolvedValueOnce({
      ...DRIVE,
      drive_persistent_configured: false,
    });
    const inspectSpy = vi.spyOn(tauriApi, 'inspectDriveCache');

    const user = userEvent.setup();
    const { rerender } = render(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        driveState={{
          ...DRIVE,
          drive_status: 'disabled',
          drive_persistent_configured: false,
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onOpenDriveCachePage={vi.fn()}
      />
    );

    expect(screen.getByTestId('drive-desktop-cache-manager')).toBeInTheDocument();
    const connectBtn = screen.getByTestId('drive-desktop-connect');
    expect(connectBtn).toBeEnabled();
    expect(connectBtn).toHaveTextContent(t.settings.driveDesktopCacheConnect);
    expect(screen.queryByTestId('drive-desktop-disconnect')).not.toBeInTheDocument();
    expect(screen.queryByTestId('drive-desktop-cache-inspect')).not.toBeInTheDocument();
    expect(screen.queryByTestId('settings-open-drive-cache-btn')).not.toBeInTheDocument();

    await user.click(connectBtn);
    await waitFor(() => expect(setupSpy).toHaveBeenCalledTimes(1));
    expect(inspectSpy).not.toHaveBeenCalled();

    rerender(
      <SettingsPage
        request={{ section: 'access' }}
        config={makeConfig({ use_drive_cache: false })}
        driveState={{
          ...DRIVE,
          drive_status: 'disabled',
          drive_persistent_configured: true,
        }}
        t={t}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        onConnectDrive={vi.fn().mockResolvedValue(undefined)}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        onOpenDriveCachePage={vi.fn()}
      />
    );

    expect(screen.queryByTestId('drive-desktop-connect')).not.toBeInTheDocument();
    const disconnectBtn = screen.getByTestId('drive-desktop-disconnect');
    expect(disconnectBtn).toBeEnabled();
    expect(screen.queryByTestId('drive-desktop-cache-inspect')).not.toBeInTheDocument();
    expect(screen.queryByTestId('settings-open-drive-cache-btn')).not.toBeInTheDocument();

    await user.click(disconnectBtn);
    await waitFor(() => expect(clearSpy).toHaveBeenCalledTimes(1));

    setupSpy.mockRestore();
    clearSpy.mockRestore();
    inspectSpy.mockRestore();
  });

  it('lets the user cancel a pending browser approval and retry without changing the VM status', async () => {
    const api = await import('../api/tauri');
    let stop!: () => void;
    const setup = vi.spyOn(api, 'setupPersistentDrive').mockImplementationOnce(
      () => new Promise((_, reject) => {
        stop = () => reject(new Error('Desktop Drive OAuth cancelled'));
      })
    ).mockRejectedValueOnce({ code: 'UNKNOWN', message: 'Drive API disabled (403)' });
    const cancel = vi.spyOn(api, 'cancelDesktopDriveAuth').mockImplementationOnce(async () => {
      stop();
      return true;
    });
    const user = userEvent.setup();
    renderPage(makeConfig({ use_drive_cache: true }), { ...DRIVE, drive_status: 'mounted' });
    await user.click(screen.getByTestId('drive-desktop-connect'));
    expect(screen.getByText(t.settings.driveDesktopWaiting)).toBeVisible();
    await user.click(screen.getByRole('button', { name: t.settings.driveDesktopCancel }));
    expect(cancel).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('alert')).toBeNull();
    await user.click(await screen.findByTestId('drive-desktop-connect'));
    expect(await screen.findByText(t.settings.driveApiDisabled)).toBeVisible();
    expect(screen.getByTestId('drive-status-badge')).toHaveTextContent(t.settings.driveStatusText.mounted);
    expect(screen.getByTestId('drive-desktop-connect')).toBeEnabled();
    setup.mockRestore();
    cancel.mockRestore();
  });

  it('connects native desktop Google Drive OAuth and inspects the cache summary', async () => {
    const tauriApi = await import('../api/tauri');
    const setupSpy = vi.spyOn(tauriApi, 'setupPersistentDrive').mockResolvedValueOnce({
      ...DRIVE,
      drive_persistent_configured: true,
    });
    const inspectSpy = vi.spyOn(tauriApi, 'inspectDriveCache').mockResolvedValueOnce({
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      remote_subpath: 'colab-dashboard-cache',
      desktop_auth_configured: true,
      exists: true,
      total_bytes: 1024 ** 3,
      file_count: 3,
      drive_used_gb: 5.0,
      drive_total_gb: 15.0,
      entries: [{ name: 'huggingface', is_dir: true, size_bytes: null, mod_time: null }],
    });

    const user = userEvent.setup();
    renderPage(makeConfig({ use_drive_cache: true }), {
      ...DRIVE,
      drive_persistent_configured: false,
    });

    await user.click(screen.getByTestId('drive-desktop-connect'));
    await waitFor(() => expect(setupSpy).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(inspectSpy).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId('drive-cache-entry-huggingface')).toBeInTheDocument();

    setupSpy.mockRestore();
    inspectSpy.mockRestore();
  });

  it('inspects local desktop Drive cache read-only without exposing destructive actions', async () => {
    const tauriApi = await import('../api/tauri');
    const inspectSpy = vi.spyOn(tauriApi, 'inspectDriveCache').mockResolvedValueOnce({
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      remote_subpath: 'colab-dashboard-cache',
      desktop_auth_configured: true,
      exists: true,
      total_bytes: 2 * 1024 ** 3,
      file_count: 14,
      drive_used_gb: 5.0,
      drive_total_gb: 15.0,
      entries: [
        { name: 'huggingface', is_dir: true, size_bytes: null, mod_time: null },
        { name: 'README.txt', is_dir: false, size_bytes: 2048, mod_time: null },
      ],
    });

    const user = userEvent.setup();
    renderPage(makeConfig({ use_drive_cache: true }), {
      ...DRIVE,
      drive_persistent_configured: true,
    });

    const panel = screen.getByTestId('drive-desktop-cache-manager');
    expect(panel).toHaveTextContent(t.settings.drivePersistentReady);

    await user.click(screen.getByTestId('drive-desktop-cache-inspect'));
    await waitFor(() => expect(inspectSpy).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId('drive-cache-entry-huggingface')).toBeInTheDocument();
    expect(screen.getByTestId('drive-cache-entry-README.txt')).toBeInTheDocument();
    expect(screen.queryByTestId('drive-desktop-cache-clear')).not.toBeInTheDocument();
    expect(within(panel).queryByRole('button', { name: /delete|clear|purge/i })).not.toBeInTheDocument();

    inspectSpy.mockRestore();
  });

  it('opens the dedicated Drive Cache page from DriveCacheSection when handler is provided', async () => {
    const user = userEvent.setup();
    const onOpenDriveCachePage = vi.fn();
    render(
      <SettingsPage
        config={makeConfig({ use_drive_cache: true })}
        driveState={{ ...DRIVE, drive_persistent_configured: true }}
        t={t}
        onSaveConfig={vi.fn(async () => {})}
        onResetAllTours={vi.fn(async () => {})}
        onOpenDriveCachePage={onOpenDriveCachePage}
        request={{ section: 'access' }}
      />
    );

    const openBtn = screen.getByTestId('settings-open-drive-cache-btn');
    await user.click(openBtn);
    expect(onOpenDriveCachePage).toHaveBeenCalledTimes(1);
  });
});
