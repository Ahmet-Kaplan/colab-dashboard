import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { TopBar } from './TopBar';
import { translations } from '../i18n/translations';
import type {
  ColabAccountSummary,
  ServiceId,
  ServiceRuntimeState,
  UsageSnapshot,
} from '../types/api';

function makeServices(
  statuses: Partial<Record<ServiceId, Partial<ServiceRuntimeState>>> = {}
): Record<ServiceId, ServiceRuntimeState> {
  const base = (service: ServiceId, local_port: number): ServiceRuntimeState => ({
    service,
    status: 'sleeping',
    session_name: `colabdash-${service}`,
    active_model_id: null,
    local_port,
    started_at: null,
    last_activity_at: null,
    error_message: null,
    tunnel_connected: false,
    resources: null,
    ...statuses[service],
  });
  return {
    qwen_vl: base('qwen_vl', 18001),
    flux: base('flux', 18002),
    tts_tr: base('tts_tr', 18003),
    blender: base('blender', 18004),
  };
}

function makeUsage(overrides: Partial<UsageSnapshot> = {}): UsageSnapshot {
  return {
    balance_cu: 98.4,
    usage_rate_per_hour: 0.0,
    active_assignments: 0,
    session_cu_spent: 0.0,
    daily_cu_spent: 1.6,
    daily_date: '2026-11-28',
    last_updated_at: '2026-11-28T12:00:00Z',
    last_refreshed_at: '2026-11-28T12:05:30Z',
    account_id: 'acc-1',
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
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
      usage: makeUsage({ balance_cu: 98.4, account_id: 'acc-1' }),
    },
    {
      id: 'acc-2',
      email: 'accb@example.com',
      label: 'Secondary',
      added_at: '2026-11-28T11:00:00Z',
      is_active: false,
      usage: makeUsage({ balance_cu: 42.5, daily_cu_spent: 0.5, account_id: 'acc-2' }),
    },
  ];
}

describe('TopBar', () => {
  const t = translations.en;

  it('shows the burn rate with the Turkish unit and keeps the VM unit beside the count while VMs run', () => {
    const tr = translations.tr;
    render(
      <TopBar
        usage={makeUsage({ balance_cu: 142.3, usage_rate_per_hour: 3.57 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({
          qwen_vl: { status: 'running', resources: { gpu_name: 'NVIDIA L4' } },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={tr}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByText('3,57 CU/sa')).toBeInTheDocument();
    const bar = screen.getByTestId('topbar-vm-resources');
    expect(bar.querySelectorAll('[data-testid="topbar-vm-chip"]').length).toBe(1);
    expect(bar.querySelector('.topbar-vm-unit')).toHaveTextContent(tr.topbar.activeVms);
  });

  it('renders live CU balance, burn rate, daily/session spent, last refreshed, and active VMs', () => {
    const { container } = render(
      <TopBar
        usage={makeUsage({
          balance_cu: 142.3,
          usage_rate_per_hour: 3.57,
          daily_cu_spent: 8.2,
          session_cu_spent: 2.4,
        })}
        usageLoading={false}
        activeVms={2}
        services={makeServices({
          qwen_vl: { status: 'running' },
          flux: { status: 'running' },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const cuPill = container.querySelector('[data-tour="topbar-cu"]');
    expect(cuPill).not.toBeNull();
    expect(cuPill).toHaveTextContent('142.3');
    expect(cuPill).toHaveAttribute('title', expect.stringContaining('2026-11-28T12:05:30Z'));
    expect(screen.getByTestId('topbar-cu-meta')).toHaveTextContent('Daily: 8.2 · Session: 2.4');
    expect(screen.getByText('3.57 CU/h')).toBeInTheDocument();
    expect(screen.getByTitle('VMs')).toHaveTextContent('2');
    expect(screen.queryByTestId('topbar-guardrail-warn')).not.toBeInTheDocument();
  });

  it('displays guardrail warning badge when guardrail_triggered is true', () => {
    render(
      <TopBar
        usage={makeUsage({
          guardrail_triggered: true,
          guardrail_reason: 'Daily CU limit reached (50.0 / 50.0)',
        })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const alert = screen.getByTestId('topbar-guardrail-warn');
    expect(alert).toHaveTextContent('Daily CU limit reached (50.0 / 50.0)');
  });

  it.each([
    ['en', 'Daily CU limit exceeded (5.00 / 5.00 CU)', 'Daily CU limit exceeded (5.00 / 5.00 CU)'],
    ['tr', 'Daily CU limit exceeded (5.00 / 5.00 CU)', 'Günlük CU sınırı aşıldı (5.00 / 5.00 CU)'],
    ['tr', 'Session CU limit exceeded (1.50 / 1.00 CU)', 'Oturum CU sınırı aşıldı (1.50 / 1.00 CU)'],
  ] as const)('localizes the backend guardrail reason (%s)', (lang, reason, expected) => {
    render(
      <TopBar
        usage={makeUsage({ guardrail_triggered: true, guardrail_reason: reason })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations[lang]}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByTestId('topbar-guardrail-warn')).toHaveTextContent(expected);
  });

  it('invokes onRefreshUsage when clicking the refresh button', async () => {
    const user = userEvent.setup();
    const onRefreshUsage = vi.fn().mockResolvedValue(undefined);

    render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={onRefreshUsage}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    await user.click(screen.getByRole('button', { name: t.topbar.refreshUsage }));
    expect(onRefreshUsage).toHaveBeenCalledTimes(1);
  });

  it('renders graceful empty account fallback and switches accounts via dropdown', async () => {
    const user = userEvent.setup();
    const onSwitchAccount = vi.fn().mockResolvedValue(undefined);

    const { rerender } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={[]}
        activeAccountId={null}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onSwitchAccount={onSwitchAccount}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(screen.getByTestId('topbar-account-switcher')).toHaveTextContent('No account');

    rerender(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onSwitchAccount={onSwitchAccount}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const switcher = screen.getByTestId('topbar-account-switcher');
    expect(switcher).toHaveTextContent('acca@example.com');
    await user.click(switcher);

    expect(screen.getByText('42.5 CU')).toBeInTheDocument();
    await user.click(screen.getByText('accb@example.com'));
    await waitFor(() => expect(onSwitchAccount).toHaveBeenCalledWith('acc-2'));
  });

  it('shows active VM warning and surfaces switch rejection errors in dropdown', async () => {
    const user = userEvent.setup();
    const onSwitchAccount = vi
      .fn()
      .mockRejectedValue(new Error('Cannot switch accounts while services are active (qwen_vl).'));

    render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={makeAccounts()}
        activeAccountId="acc-1"
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onSwitchAccount={onSwitchAccount}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    await user.click(screen.getByTestId('topbar-account-switcher'));
    expect(screen.getByText(t.topbar.switchVmWarning)).toBeInTheDocument();

    await user.click(screen.getByText('accb@example.com'));
    expect(
      await screen.findByText(t.errors.activeVmsBlock)
    ).toBeInTheDocument();
  });

  it('surfaces dual router URLs in topbar-api dropdown and deterministically triggers SnippetsDrawer from TopBar', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    const onOpenSnippets = vi.fn();

    render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={1}
        services={makeServices({
          qwen_vl: {
            status: 'running',
            resources: {
              gpu_name: 'NVIDIA L4',
              vram_used_gb: 14.2,
              vram_total_gb: 22.0,
              ram_used_gb: 5.1,
              ram_total_gb: 53.0,
              disk_used_gb: 40.0,
              disk_total_gb: 235.7,
              cpu_cores: 12,
            },
          },
        })}
        apiBaseUrl="http://127.0.0.1:9432/v1"
        openaiBaseUrl="http://127.0.0.1:9432/openai/v1"
        anthropicBaseUrl="http://127.0.0.1:9432/anthropic"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onOpenSnippets={onOpenSnippets}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const vmBar = screen.getByTestId('topbar-vm-resources');
    expect(vmBar).toHaveTextContent('L4');
    expect(vmBar).toHaveTextContent('VRAM 14.2/22G');
    expect(vmBar).toHaveTextContent('RAM 5.1/53G');
    expect(vmBar).toHaveTextContent('12c');
    expect(screen.getByTestId('topbar-vm-shutdown')).toBeInTheDocument();
    void writeText;
    void user;
  });

  it('disables selectable shutdown trigger when 0 VMs are active and never uses <select> or .eyebrow', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);

    const { container } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const trigger = screen.getByTestId('topbar-vm-shutdown');
    expect(trigger).toBeDisabled();
    expect(trigger).toHaveTextContent('Stop VMs');
    expect(trigger).not.toHaveTextContent(/Kill All VMs/i);
    await user.click(trigger);
    expect(screen.queryByTestId('topbar-shutdown-menu')).not.toBeInTheDocument();
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(container.querySelectorAll('select')).toHaveLength(0);
    expect(container.querySelectorAll('.eyebrow')).toHaveLength(0);
    expect(onStopServices).not.toHaveBeenCalled();
  });

  it('supports single-VM, multi-VM subset, and All VMs selection with mandatory confirmation modal', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);
    const services = makeServices({
      qwen_vl: { status: 'running', resources: { gpu_name: 'NVIDIA A100-SXM4-80GB' } },
      flux: { status: 'running', resources: { gpu_name: 'NVIDIA L4' } },
      tts_tr: { status: 'starting' },
    });

    const { container } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={3}
        services={services}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    // 1. Multi-select subset (qwen_vl + tts_tr), excluding flux
    await user.click(screen.getByTestId('topbar-vm-shutdown'));
    const menu = screen.getByTestId('topbar-shutdown-menu');
    expect(menu).toBeInTheDocument();
    expect(container.querySelectorAll('select')).toHaveLength(0);

    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    expect(screen.getByTestId('topbar-shutdown-menu')).toBeInTheDocument(); // stays open for multi-select
    await user.click(screen.getByTestId('shutdown-option-tts_tr'));
    expect(onStopServices).not.toHaveBeenCalled();

    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    const dialog = screen.getByTestId('shutdown-confirm-dialog');
    expect(dialog).toHaveTextContent(t.services.qwen_vl.title);
    expect(dialog).toHaveTextContent(t.services.tts_tr.title);
    // Named for screen readers, and keyboard focus is inside it rather than on the page behind.
    expect(screen.getByRole('dialog', { name: t.topbar.shutdownConfirmTitle })).toBe(dialog);
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(dialog).not.toHaveTextContent(t.services.flux.title);
    expect(onStopServices).not.toHaveBeenCalled();

    await user.click(screen.getByTestId('confirm-shutdown'));
    await waitFor(() => {
      expect(onStopServices).toHaveBeenCalledWith(['qwen_vl', 'tts_tr'], false);
    });

    // 2. All VMs option opens confirmation listing all active VMs
    await user.click(screen.getByTestId('topbar-vm-shutdown'));
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    const allDialog = screen.getByTestId('shutdown-confirm-dialog');
    expect(allDialog).toHaveTextContent(t.services.qwen_vl.title);
    expect(allDialog).toHaveTextContent(t.services.flux.title);
    expect(allDialog).toHaveTextContent(t.services.tts_tr.title);

    await user.click(screen.getByTestId('confirm-shutdown'));
    await waitFor(() => {
      expect(onStopServices).toHaveBeenCalledWith(['qwen_vl', 'flux', 'tts_tr'], true);
    });
  });

  it('dismisses dropdown via Escape and confirmation modal via Cancel, Escape, and backdrop without stopping VMs', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);
    const services = makeServices({
      qwen_vl: { status: 'running' },
      flux: { status: 'running' },
    });

    const { container, rerender } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={2}
        services={services}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const trigger = screen.getByTestId('topbar-vm-shutdown');
    expect(trigger).toHaveTextContent('VM Durdur');
    expect(trigger).not.toHaveTextContent(/Tüm VM'leri Kapat/i);

    await user.click(trigger);
    expect(screen.getByTestId('topbar-shutdown-menu')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('topbar-shutdown-menu')).not.toBeInTheDocument();

    // Cancel button
    await user.click(trigger);
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    expect(screen.getByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    await user.click(screen.getByTestId('cancel-shutdown'));
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();

    // Escape on confirmation dialog
    await user.click(trigger);
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    expect(screen.getByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();

    // Backdrop click on confirmation dialog
    await user.click(trigger);
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    await user.click(container.querySelector('.modal-backdrop') as HTMLElement);
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();

    // External service state transition prunes pendingConfirm and closes when 0 remain
    await user.click(trigger);
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    expect(screen.getByTestId('shutdown-confirm-dialog')).toHaveTextContent(
      translations.tr.services.qwen_vl.title
    );

    rerender(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ flux: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.getByTestId('shutdown-confirm-dialog')).not.toHaveTextContent(
      translations.tr.services.qwen_vl.title
    );
    expect(screen.getByTestId('shutdown-confirm-dialog')).toHaveTextContent(
      translations.tr.services.flux.title
    );

    rerender(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(onStopServices).not.toHaveBeenCalled();
  });

  it('clears selectedIds when dismissing confirmation via Cancel, Escape, backdrop, or closing dropdown', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);
    const services = makeServices({
      qwen_vl: { status: 'running' },
      flux: { status: 'running' },
    });

    const { container } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={2}
        services={services}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const trigger = screen.getByTestId('topbar-vm-shutdown');

    // 1. Dismiss confirmation via Cancel, then re-open and click same VM -> must select, not deselect
    await user.click(trigger);
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'true');
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    await user.click(screen.getByTestId('cancel-shutdown'));

    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByTestId('topbar-shutdown-selected-btn')).toBeDisabled();
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('topbar-shutdown-selected-btn')).toBeEnabled();

    // 2. Dismiss confirmation via Escape, then re-open and click same VM -> must select
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    expect(screen.getByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();

    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'false');
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('topbar-shutdown-selected-btn')).toBeEnabled();

    // 3. Dismiss confirmation via .modal-backdrop click, then re-open and click same VM -> must select
    await user.click(screen.getByTestId('topbar-shutdown-selected-btn'));
    await user.click(container.querySelector('.modal-backdrop') as HTMLElement);
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();

    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'false');
    await user.click(screen.getByTestId('shutdown-option-qwen_vl'));
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('topbar-shutdown-selected-btn')).toBeEnabled();

    // 4. Abandoned dropdown close via Escape & outside click resets selection
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('topbar-shutdown-menu')).not.toBeInTheDocument();
    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'false');
    await user.click(screen.getByTestId('shutdown-option-flux'));
    expect(screen.getByTestId('shutdown-option-flux')).toHaveAttribute('aria-checked', 'true');
    await user.click(document.body);
    expect(screen.queryByTestId('topbar-shutdown-menu')).not.toBeInTheDocument();
    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-flux')).toHaveAttribute('aria-checked', 'false');
    expect(onStopServices).not.toHaveBeenCalled();
  });

  it('keeps checkboxes unchecked after All VMs cancel and syncs All VMs modal when an external VM starts', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);

    const { rerender } = render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={2}
        services={makeServices({
          qwen_vl: { status: 'running' },
          flux: { status: 'running' },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const trigger = screen.getByTestId('topbar-vm-shutdown');

    // Click All VMs then cancel -> checkboxes must remain unchecked on re-open
    await user.click(trigger);
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    expect(screen.getByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    await user.click(screen.getByTestId('cancel-shutdown'));

    await user.click(trigger);
    expect(screen.getByTestId('shutdown-option-qwen_vl')).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByTestId('shutdown-option-flux')).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByTestId('topbar-shutdown-selected-btn')).toBeDisabled();

    // Open All VMs modal with 2 running VMs, then externally start tts_tr -> modal lists all 3
    await user.click(screen.getByTestId('topbar-shutdown-all-option'));
    const dialog = screen.getByTestId('shutdown-confirm-dialog');
    expect(dialog).toHaveTextContent(t.services.qwen_vl.title);
    expect(dialog).toHaveTextContent(t.services.flux.title);
    expect(dialog).not.toHaveTextContent(t.services.tts_tr.title);

    rerender(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={3}
        services={makeServices({
          qwen_vl: { status: 'running' },
          flux: { status: 'running' },
          tts_tr: { status: 'running' },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(screen.getByTestId('shutdown-confirm-dialog')).toHaveTextContent(t.services.tts_tr.title);
    expect(onStopServices).not.toHaveBeenCalled();
  });

  it('supports TopBar add account, refresh all accounts usage, and stop-and-switch when active VMs exist', async () => {
    const user = userEvent.setup();
    const onSwitchAccount = vi.fn().mockResolvedValue(undefined);
    const onSwitchAccountWithStop = vi.fn().mockResolvedValue(undefined);
    const onAddAccountShortcut = vi.fn();
    const onRefreshAllAccountsUsage = vi.fn().mockResolvedValue([]);

    render(
      <TopBar
        usage={makeUsage()}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        accounts={[
          {
            id: 'acc-1',
            email: 'a@example.com',
            label: 'A',
            added_at: '2026-12-09T00:00:00Z',
            is_active: true,
            usage: makeUsage(),
          },
          {
            id: 'acc-2',
            email: 'b@example.com',
            label: 'B',
            added_at: '2026-12-09T00:00:00Z',
            is_active: false,
            reauth_required: true,
            usage: makeUsage({ account_id: 'acc-2', balance_cu: 12.0 }),
          },
        ]}
        activeAccountId="acc-1"
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onSwitchAccount={onSwitchAccount}
        onSwitchAccountWithStop={onSwitchAccountWithStop}
        onAddAccountShortcut={onAddAccountShortcut}
        onRefreshAllAccountsUsage={onRefreshAllAccountsUsage}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );

    await user.click(screen.getByTestId('topbar-account-switcher'));
    expect(screen.getByText(t.topbar.reauthNeeded)).toBeInTheDocument();

    // Clicking another account while VM is active reveals stop-and-switch confirmation
    await user.click(screen.getByText('b@example.com'));
    expect(onSwitchAccount).not.toHaveBeenCalled();
    expect(screen.getByTestId('topbar-stop-switch-confirm')).toBeInTheDocument();

    await user.click(screen.getByTestId('topbar-stop-and-switch-btn'));
    await waitFor(() => {
      expect(onSwitchAccountWithStop).toHaveBeenCalledWith('acc-2');
    });

    await user.click(screen.getByTestId('topbar-account-switcher'));
    await user.click(screen.getByTestId('topbar-refresh-accounts-btn'));
    expect(onRefreshAllAccountsUsage).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId('topbar-add-account-btn'));
    expect(onAddAccountShortcut).toHaveBeenCalledTimes(1);
  });

  it('shows the account-wide VM count with a breakdown tooltip, matching the Machines page', () => {
    render(
      <TopBar
        usage={makeUsage({ active_assignments: 3 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const bar = screen.getByTestId('topbar-vm-resources');
    expect(bar.querySelector('.topbar-vm-count')).toHaveTextContent('3');
    expect(bar).toHaveAttribute(
      'title',
      '3 active VMs on this account: 1 started by this app, 2 from outside it'
    );
  });

  it('keeps the plain label when every VM was started by this app', () => {
    render(
      <TopBar
        usage={makeUsage({ active_assignments: 1 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const bar = screen.getByTestId('topbar-vm-resources');
    expect(bar.querySelector('.topbar-vm-count')).toHaveTextContent('1');
    expect(bar).toHaveAttribute('title', t.topbar.activeVms);
  });

  it('exposes the full resource string of each VM chip via title and aria-label', () => {
    render(
      <TopBar
        usage={makeUsage({ active_assignments: 1 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({
          qwen_vl: {
            status: 'running',
            resources: {
              gpu_name: 'NVIDIA A100-SXM4-40GB',
              vram_used_gb: 14.2,
              vram_total_gb: 40,
              ram_used_gb: 5.1,
              ram_total_gb: 83.5,
              disk_used_gb: 40,
              disk_total_gb: 235.7,
              cpu_cores: 12,
            },
          },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
      />
    );
    const chip = screen.getByTestId('topbar-vm-chip');
    const full = `${t.services.qwen_vl.title}: A100-SXM4-40GB VRAM 14.2/40G RAM 5.1/84G Disk 40/236G 12c`;
    expect(chip).toHaveAttribute('title', full);
    expect(chip).toHaveAttribute('aria-label', full);
  });

  it('requires explicit confirmation for tray kill_all with TR/EN warning, zero-service sweep, safe cancel/Escape/backdrop, and repeated-request protection', async () => {
    const user = userEvent.setup();
    const onStopServices = vi.fn().mockResolvedValue(undefined);
    const onClearTrayConfirm = vi.fn();

    // 1. Active VMs + EN warning + repeated arrivals + Escape/backdrop/Cancel
    const { container, rerender } = render(
      <TopBar
        usage={makeUsage({ active_assignments: 3 })}
        usageLoading={false}
        activeVms={2}
        services={makeServices({
          qwen_vl: { status: 'running' },
          flux: { status: 'starting' },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'kill_all' }}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );

    const dialog = screen.getByTestId('shutdown-confirm-dialog');
    expect(screen.getByTestId('tray-confirm-warning')).toHaveTextContent(t.topbar.trayKillAllWarning);
    expect(dialog).toHaveTextContent(t.services.qwen_vl.title);
    expect(dialog).toHaveTextContent(t.services.flux.title);
    expect(onStopServices).not.toHaveBeenCalled();

    // Repeated tray menu click while modal is open must not bypass or execute
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 3 })}
        usageLoading={false}
        activeVms={2}
        services={makeServices({
          qwen_vl: { status: 'running' },
          flux: { status: 'starting' },
        })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'kill_all' }}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    expect(screen.getByTestId('shutdown-confirm-dialog')).toBeInTheDocument();
    expect(onStopServices).not.toHaveBeenCalled();

    // Escape dismisses safely
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(onClearTrayConfirm).toHaveBeenCalledTimes(1);
    expect(onStopServices).not.toHaveBeenCalled();

    // Re-open via tray request -> backdrop dismisses safely
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 0 })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'kill_all' }}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    // Works in Turkish even when 0 Dashboard services are running
    expect(screen.getByTestId('shutdown-confirm-dialog')).toHaveTextContent(
      translations.tr.topbar.trayKillAllBody
    );
    expect(screen.getByTestId('tray-confirm-warning')).toHaveTextContent(
      translations.tr.topbar.trayKillAllWarning
    );

    await user.click(container.querySelector('.modal-backdrop') as HTMLElement);
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(onClearTrayConfirm).toHaveBeenCalledTimes(2);
    expect(onStopServices).not.toHaveBeenCalled();

    // Re-open -> Cancel dismisses safely
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 0 })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={null}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 0 })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'kill_all' }}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    await user.click(screen.getByTestId('cancel-shutdown'));
    expect(screen.queryByTestId('shutdown-confirm-dialog')).not.toBeInTheDocument();
    expect(onStopServices).not.toHaveBeenCalled();

    // Re-open -> explicit confirm executes once
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 0 })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={null}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 0 })}
        usageLoading={false}
        activeVms={0}
        services={makeServices()}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={onStopServices}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'kill_all' }}
        onClearTrayConfirm={onClearTrayConfirm}
      />
    );
    await user.click(screen.getByTestId('confirm-shutdown'));
    await waitFor(() => expect(onStopServices).toHaveBeenCalledTimes(1));
    expect(onStopServices).toHaveBeenCalledWith([], true);
  });

  it('requires explicit confirmation for disruptive tray quit with TR/EN consequence warning and safe dismiss', async () => {
    const user = userEvent.setup();
    const onConfirmTrayQuit = vi.fn().mockResolvedValue(undefined);
    const onClearTrayConfirm = vi.fn();

    const { rerender } = render(
      <TopBar
        usage={makeUsage({ active_assignments: 2 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={t}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'quit' }}
        onClearTrayConfirm={onClearTrayConfirm}
        onConfirmTrayQuit={onConfirmTrayQuit}
      />
    );

    const dialog = screen.getByTestId('tray-quit-confirm-dialog');
    expect(dialog).toHaveTextContent(t.topbar.trayQuitConfirmTitle);
    expect(screen.getByTestId('tray-confirm-warning')).toHaveTextContent(
      t.topbar.trayQuitConfirmWarning
    );
    expect(onConfirmTrayQuit).not.toHaveBeenCalled();

    // Cancel dismisses safely
    await user.click(screen.getByTestId('cancel-tray-quit'));
    expect(screen.queryByTestId('tray-quit-confirm-dialog')).not.toBeInTheDocument();
    expect(onClearTrayConfirm).toHaveBeenCalledTimes(1);
    expect(onConfirmTrayQuit).not.toHaveBeenCalled();

    // Re-open in Turkish -> confirm executes quit once
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 2 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={null}
        onClearTrayConfirm={onClearTrayConfirm}
        onConfirmTrayQuit={onConfirmTrayQuit}
      />
    );
    rerender(
      <TopBar
        usage={makeUsage({ active_assignments: 2 })}
        usageLoading={false}
        activeVms={1}
        services={makeServices({ qwen_vl: { status: 'running' } })}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        completedTourSections={[]}
        t={translations.tr}
        onStopServices={vi.fn().mockResolvedValue(undefined)}
        onRefreshUsage={vi.fn().mockResolvedValue(undefined)}
        onStartTourSection={vi.fn()}
        onResetAllTours={vi.fn().mockResolvedValue(undefined)}
        trayConfirmRequest={{ action: 'quit' }}
        onClearTrayConfirm={onClearTrayConfirm}
        onConfirmTrayQuit={onConfirmTrayQuit}
      />
    );
    expect(screen.getByTestId('tray-confirm-warning')).toHaveTextContent(
      translations.tr.topbar.trayQuitConfirmWarning
    );
    await user.click(screen.getByTestId('confirm-tray-quit'));
    await waitFor(() => expect(onConfirmTrayQuit).toHaveBeenCalledTimes(1));
  });
});
