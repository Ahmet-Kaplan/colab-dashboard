import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MachinesPage } from './MachinesPage';
import { translations } from '../i18n/translations';
import * as api from '../api/tauri';
import { resetMockMachines } from '../api/tauri';
import type { MachineInfo, MachinesSnapshot, UsageHistoryReport, UsageSnapshot } from '../types/api';

// Runs against the mock backend in api/tauri.ts (no Tauri runtime in jsdom).
describe('MachinesPage', () => {
  beforeEach(() => {
    resetMockMachines();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
  });

  it('lists dashboard, CLI and external machines and samples live load on all machines with endpoints', async () => {
    const t = translations.tr;
    render(<MachinesPage t={t} language="tr" />);

    const external = await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    expect(within(external).getByText(t.machines.origin.external)).toBeInTheDocument();
    expect(within(external).getByText(t.machines.unnamed)).toBeInTheDocument();
    const cli = screen.getByTestId('machine-gpu-l4-s-mock-cli');
    expect(within(cli).getByText('ball2')).toBeInTheDocument();
    const own = screen.getByTestId('machine-gpu-a100-s-mock-dashboard');
    expect(within(own).getByText(t.services.qwen_vl.title)).toBeInTheDocument();

    // Live load meters appear after the first zero-kernel HTTP probe on all machines with endpoints.
    for (const card of [own, cli, external]) {
      await waitFor(() => expect(within(card).getAllByRole('meter').length).toBe(5), { timeout: 3000 });
      expect(card).toHaveAttribute('aria-busy', 'false');
    }
  });

  it('localizes the machine count heading', async () => {
    const t = translations.tr;
    render(<MachinesPage t={t} language="tr" />);
    await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    expect(screen.getByText(t.machines.countMany.replace('{count}', '3'))).toBeInTheDocument();
    expect(screen.queryByText('3 VMs')).toBeNull();
  });

  it('formats amounts and durations with the app language, not hardcoded English', async () => {
    const tr = translations.tr;
    const { container, unmount } = render(<MachinesPage t={tr} language="tr" />);
    await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    await waitFor(() => expect(container.textContent).toMatch(/\d+,\d{2} CU/));
    expect(container.textContent).not.toMatch(/\d+\.\d{2} CU/);
    expect(container.textContent).not.toMatch(/\b\d+[dhm]\b/);
    expect(container.textContent).toMatch(/\d+ (g|sa|dk)\b|\d+(g|sa|dk)\b/);
    unmount();

    const en = translations.en;
    const view = render(<MachinesPage t={en} language="en" />);
    await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    await waitFor(() => expect(view.container.textContent).toMatch(/\d+\.\d{2} CU/));
    expect(view.container.textContent).not.toMatch(/\d+,\d{2} CU/);
  });

  it('renders credit tiles and both charts, and switches range', async () => {
    const t = translations.en;
    const user = userEvent.setup();
    render(<MachinesPage t={t} language="en" />);

    expect(await screen.findByRole('img', { name: t.machines.balanceChart })).toBeInTheDocument();
    expect(screen.getByRole('img', { name: t.machines.spendChart })).toBeInTheDocument();
    expect(screen.getByText(t.machines.spentInRange)).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: t.machines.range['7d'] }));
    expect(screen.getByRole('tab', { name: t.machines.range['7d'] })).toHaveAttribute('aria-selected', 'true');

    await user.click(screen.getByRole('button', { name: t.machines.showTable }));
    expect(await screen.findByRole('table')).toBeInTheDocument();
  });

  it('asks for confirmation (with an external warning) before stopping a machine', async () => {
    const t = translations.en;
    const user = userEvent.setup();
    const onToast = vi.fn();
    render(<MachinesPage t={t} language="en" onToast={onToast} />);

    const external = await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    await user.click(within(external).getByRole('button', { name: t.machines.stop }));

    const dialog = screen.getByRole('dialog', { name: t.machines.confirmTitle });
    expect(within(dialog).getByText(t.machines.confirmExternal)).toBeInTheDocument();

    await user.click(within(dialog).getByRole('button', { name: t.machines.confirmYes }));
    await waitFor(() =>
      expect(screen.queryByTestId('machine-gpu-t4-s-mock-browser')).not.toBeInTheDocument()
    );
    expect(onToast).toHaveBeenCalled();
  });

  it('reports a failed stop as an error toast with a user-facing message', async () => {
    const t = translations.en;
    const user = userEvent.setup();
    const onToast = vi.fn();
    const stopSpy = vi
      .spyOn(api, 'stopMachine')
      .mockRejectedValue(new Error('Unassign failed: runtime busy'));
    render(<MachinesPage t={t} language="en" onToast={onToast} />);

    const external = await screen.findByTestId('machine-gpu-t4-s-mock-browser');
    await user.click(within(external).getByRole('button', { name: t.machines.stop }));
    const dialog = screen.getByRole('dialog', { name: t.machines.confirmTitle });
    await user.click(within(dialog).getByRole('button', { name: t.machines.confirmYes }));

    await waitFor(() => expect(onToast).toHaveBeenCalledWith(expect.any(String), 'error'));
    expect(onToast.mock.calls[0][0]).not.toMatch(/^Error:/);
    stopSpy.mockRestore();
  });

  it('shows skeletons while loading, then a measuring state before the first load sample', async () => {
    const t = translations.tr;
    render(<MachinesPage t={t} language="tr" />);

    // Before the list arrives: skeleton cards + credit skeleton, no empty-state text.
    expect(screen.getByRole('status', { name: t.machines.updating })).toBeInTheDocument();
    expect(screen.queryByText(t.machines.empty)).not.toBeInTheDocument();
    expect(screen.queryByText(t.machines.noHistory)).not.toBeInTheDocument();

    // List arrived, probe still running: per-card measuring caption.
    const card = await screen.findByTestId('machine-gpu-a100-s-mock-dashboard');
    expect(within(card).getByText(new RegExp(t.machines.loadPending))).toBeInTheDocument();
    expect(card).toHaveAttribute('aria-busy', 'true');

    // Probe finished: real meters replace the placeholders.
    await waitFor(() => expect(within(card).getAllByRole('meter').length).toBe(5), { timeout: 3000 });
    expect(within(card).queryByText(new RegExp(t.machines.loadPending))).not.toBeInTheDocument();
  });

  it('explains that live load is off instead of showing a spinner', async () => {
    const t = translations.en;
    const user = userEvent.setup();
    render(<MachinesPage t={t} language="en" />);
    await screen.findByTestId('machine-gpu-a100-s-mock-dashboard');
    await user.click(screen.getByRole('checkbox'));
    // Cards without a reading show the explanatory note.
    await waitFor(() => expect(screen.getAllByText(t.machines.loadOff).length).toBeGreaterThan(0));
  });

  it('does not probe while the window is unfocused', async () => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    const probe = vi.spyOn(api, 'probeMachineLoad');
    render(<MachinesPage t={translations.en} language="en" />);
    await screen.findByTestId('machine-gpu-a100-s-mock-dashboard');
    expect(probe).not.toHaveBeenCalled();
  });

  it('ignores stale out-of-order usage history responses when switching range rapidly', async () => {
    const user = userEvent.setup();
    let resolve24h!: (r: UsageHistoryReport) => void;
    let resolve7d!: (r: UsageHistoryReport) => void;
    const baseReport = (range: '24h' | '7d', totalSpent: number): UsageHistoryReport => ({
      account_key: 'default',
      range,
      from: '2026-12-08T00:00:00Z',
      to: '2026-12-09T00:00:00Z',
      samples: [
        {
          ts: '2026-12-09T00:00:00Z',
          balance_cu: 80.0,
          rate_per_hour: 1.0,
          active_assignments: 1,
        },
      ],
      buckets: [
        {
          start: '2026-12-09T00:00:00Z',
          end: '2026-12-09T01:00:00Z',
          spent_cu: totalSpent,
          topup_cu: 0,
          peak_rate_per_hour: 1.0,
          max_assignments: 1,
        },
      ],
      total_spent_cu: totalSpent,
      total_topup_cu: 0,
      current_balance_cu: 80.0,
      current_rate_per_hour: 1.0,
      peak_rate_per_hour: 1.0,
      avg_spent_per_hour: 1.0,
      hours_until_empty: 80.0,
      tracking_since: '2026-12-08T00:00:00Z',
    });

    vi.spyOn(api, 'getUsageHistory').mockImplementation((range) => {
      if (range === '24h') {
        return new Promise((r) => {
          resolve24h = r;
        });
      }
      return new Promise((r) => {
        resolve7d = r;
      });
    });

    render(<MachinesPage t={translations.en} language="en" />);
    await user.click(screen.getByRole('tab', { name: translations.en.machines.range['7d'] }));

    // Newer 7d resolves first with 42.5 CU spent; late 24h resolves after with 9.9 CU spent
    resolve7d(baseReport('7d', 42.5));
    await waitFor(() => expect(screen.getByText(/42\.50 CU/)).toBeInTheDocument());

    resolve24h(baseReport('24h', 9.9));
    await waitFor(() => expect(screen.getByText(/42\.50 CU/)).toBeInTheDocument());
    expect(screen.queryByText(/9\.90 CU/)).not.toBeInTheDocument();
  });
});

describe('MachinesPage account filter', () => {
  const t = translations.en;
  const acctA = { id: 'acc-a', email: 'alpha@example.com', label: 'Alpha', is_active: true };
  const acctB = { id: 'acc-b', email: 'beta@example.com', label: 'Beta', is_active: false };
  const mk = (id: string, name: string, accountId: string): MachineInfo => ({
    id,
    account_id: accountId,
    name,
    endpoint: id,
    hardware: 'L4',
    shape: 'Standard',
    variant: 'GPU',
    origin: 'cli',
    service: null,
    first_seen_at: '2026-12-10T10:00:00Z',
    can_stop: true,
    load: null,
  });
  const usage = (accountId: string): UsageSnapshot => ({
    balance_cu: 50,
    usage_rate_per_hour: 1,
    active_assignments: 1,
    session_cu_spent: 0,
    daily_cu_spent: 0,
    daily_date: '2026-12-10',
    last_updated_at: '2026-12-10T12:00:00Z',
    last_refreshed_at: '2026-12-10T12:00:00Z',
    account_id: accountId,
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
  });
  const snapFor = (activeId: string, machines: MachineInfo[]): MachinesSnapshot => ({
    machines,
    fetched_at: new Date().toISOString(),
    error: null,
    usage: usage(activeId),
    account_id: activeId,
    accounts: [acctA, acctB].map((a) => ({ ...a, is_active: a.id === activeId })),
  });

  afterEach(() => vi.restoreAllMocks());

  it('shows the total across accounts and filters the list to a selected account', async () => {
    const a = mk('a-1', 'alpha', 'acc-a');
    const b = mk('b-1', 'bravo', 'acc-b');
    vi.spyOn(api, 'listMachines').mockResolvedValue(snapFor('acc-a', [a, b]));
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const user = userEvent.setup();
    render(<MachinesPage t={t} language="en" activeAccountId="acc-a" />);

    await screen.findByTestId('machine-a-1');
    expect(screen.getByTestId('machine-b-1')).toBeInTheDocument();
    expect(screen.getByText(t.machines.countMany.replace('{count}', '2'))).toBeInTheDocument();

    // Account badges appear in the all-accounts view.
    expect(screen.getByText('Alpha')).toBeInTheDocument();
    expect(screen.getByText('Beta')).toBeInTheDocument();

    // The non-active account machine is read-only: no Stop button, read-only marker instead.
    const cardB = screen.getByTestId('machine-b-1');
    expect(within(cardB).queryByRole('button', { name: t.machines.stop })).toBeNull();
    expect(within(cardB).getByText(t.machines.readOnly)).toBeInTheDocument();
    const cardA = screen.getByTestId('machine-a-1');
    expect(within(cardA).getByRole('button', { name: t.machines.stop })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: t.machines.accountFilter }));
    const allOption = screen.getByRole('option', { name: new RegExp(t.machines.allAccounts) });
    expect(within(allOption).getByText('2')).toBeInTheDocument();
    const betaOption = screen.getByRole('option', { name: /Beta/ });
    expect(within(betaOption).getByText('1')).toBeInTheDocument();
    await user.click(betaOption);
    expect(screen.getByTestId('machine-b-1')).toBeInTheDocument();
    expect(screen.queryByTestId('machine-a-1')).not.toBeInTheDocument();
    expect(screen.getByText(t.machines.countOne.replace('{count}', '1'))).toBeInTheDocument();
  });

  it('refreshes machines, history and stop permissions when the active account switches', async () => {
    const a = mk('a-1', 'alpha', 'acc-a');
    const b = mk('b-1', 'bravo', 'acc-b');
    const listSpy = vi
      .spyOn(api, 'listMachines')
      .mockResolvedValueOnce(snapFor('acc-a', [a, b]))
      .mockResolvedValueOnce(snapFor('acc-b', [a, b]));
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const historySpy = vi.spyOn(api, 'getUsageHistory');
    const view = render(
      <MachinesPage t={t} language="en" activeAccountId="acc-a" />
    );
    await screen.findByTestId('machine-a-1');
    await waitFor(() => expect(listSpy).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(historySpy).toHaveBeenCalled());

    view.rerender(<MachinesPage t={t} language="en" activeAccountId="acc-b" />);
    await waitFor(() => expect(listSpy).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(historySpy.mock.calls.length).toBeGreaterThan(1));

    // Permissions follow the new active account: Beta can stop, Alpha is now read-only.
    await waitFor(() => {
      const cardB = screen.getByTestId('machine-b-1');
      expect(within(cardB).getByRole('button', { name: t.machines.stop })).toBeInTheDocument();
      const cardA = screen.getByTestId('machine-a-1');
      expect(within(cardA).queryByRole('button', { name: t.machines.stop })).toBeNull();
      expect(within(cardA).getByText(t.machines.readOnly)).toBeInTheDocument();
    });
  });

  it('passes the machine account id to stopMachine when stopping an active-account machine', async () => {
    const a = mk('a-1', 'alpha', 'acc-a');
    vi.spyOn(api, 'listMachines').mockResolvedValue(snapFor('acc-a', [a]));
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const stopSpy = vi.spyOn(api, 'stopMachine').mockResolvedValue(snapFor('acc-a', []));
    const user = userEvent.setup();
    render(<MachinesPage t={t} language="en" activeAccountId="acc-a" />);
    const card = await screen.findByTestId('machine-a-1');
    await user.click(within(card).getByRole('button', { name: t.machines.stop }));
    const dialog = screen.getByRole('dialog', { name: t.machines.confirmTitle });
    await user.click(within(dialog).getByRole('button', { name: t.machines.confirmYes }));
    await waitFor(() => expect(stopSpy).toHaveBeenCalledWith('a-1', 'acc-a'));
  });
});

describe('MachinesPage concurrency', () => {
  const machine = (id: string, name: string, accountId: string | null = 'acc-a'): MachineInfo => ({
    id,
    account_id: accountId,
    name,
    endpoint: id,
    hardware: 'T4',
    shape: 'Standard',
    variant: 'GPU',
    origin: 'cli',
    service: null,
    first_seen_at: '2026-12-10T10:00:00Z',
    can_stop: true,
    load: null,
  });
  const usage = (accountId: string, balance: number): UsageSnapshot => ({
    balance_cu: balance,
    usage_rate_per_hour: 1.5,
    active_assignments: 2,
    session_cu_spent: 0,
    daily_cu_spent: 0,
    daily_date: '2026-12-10',
    last_updated_at: '2026-12-10T12:00:00Z',
    last_refreshed_at: '2026-12-10T12:00:00Z',
    account_id: accountId,
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
  });
  const snapshot = (machines: MachineInfo[], accountId = 'acc-a', balance = 77.77): MachinesSnapshot => ({
    machines,
    fetched_at: new Date().toISOString(),
    error: null,
    usage: usage(accountId, balance),
    account_id: accountId,
    accounts: accountId
      ? [{ id: accountId, email: `${accountId}@example.com`, label: accountId, is_active: true }]
      : [],
  });
  function deferred<T>() {
    let resolve!: (v: T) => void;
    const promise = new Promise<T>((r) => {
      resolve = r;
    });
    return { promise, resolve };
  }

  const A = machine('vm-a', 'alpha');
  const B = machine('vm-b', 'bravo');

  beforeEach(() => {
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    vi.spyOn(api, 'listMachines').mockResolvedValue(snapshot([A, B]));
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  async function confirmStop(user: ReturnType<typeof userEvent.setup>, id: string) {
    const t = translations.en;
    const card = await screen.findByTestId(`machine-${id}`);
    await user.click(within(card).getByRole('button', { name: t.machines.stop }));
    const dialog = screen.getByRole('dialog', { name: t.machines.confirmTitle });
    await user.click(within(dialog).getByRole('button', { name: t.machines.confirmYes }));
  }

  it('keeps every in-flight stop marked busy so a second stop cannot be re-sent for the first machine', async () => {
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const stopA = deferred<MachinesSnapshot>();
    const stopB = deferred<MachinesSnapshot>();
    const stopSpy = vi
      .spyOn(api, 'stopMachine')
      .mockImplementation((id) => (id === 'vm-a' ? stopA.promise : stopB.promise));
    const user = userEvent.setup();
    render(<MachinesPage t={translations.en} language="en" />);

    await confirmStop(user, 'vm-a');
    await confirmStop(user, 'vm-b');

    const stopButton = (id: string) =>
      within(screen.getByTestId(`machine-${id}`)).getByRole('button', {
        name: new RegExp(`${translations.en.machines.stop}|${translations.en.machines.stopping}`),
      });
    // Both machines are being stopped: neither stop button may be clickable again.
    expect(stopButton('vm-a')).toBeDisabled();
    expect(stopButton('vm-b')).toBeDisabled();

    // First stop finishing must not clear the second machine's busy state.
    await act(async () => {
      stopA.resolve(snapshot([B]));
    });
    await waitFor(() => expect(screen.queryByTestId('machine-vm-a')).not.toBeInTheDocument());
    expect(stopButton('vm-b')).toBeDisabled();
    expect(stopSpy).toHaveBeenCalledTimes(2);
  });

  it('does not resurrect a stopped machine when an older load probe resolves afterwards', async () => {
    const probe = deferred<MachinesSnapshot>();
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => probe.promise);
    vi.spyOn(api, 'stopMachine').mockResolvedValue(snapshot([B]));
    const user = userEvent.setup();
    render(<MachinesPage t={translations.en} language="en" />);

    await confirmStop(user, 'vm-a');
    await waitFor(() => expect(screen.queryByTestId('machine-vm-a')).not.toBeInTheDocument());

    // Probe was started before the stop and still reports the old machine list.
    await act(async () => {
      probe.resolve(snapshot([{ ...A, load: null }, { ...B, load: null }]));
    });
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId('machine-vm-a')).not.toBeInTheDocument();
    expect(screen.getByTestId('machine-vm-b')).toBeInTheDocument();
  });

  it('ignores usage-updated events for a different account than the snapshot', async () => {
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    let handlers: Parameters<typeof api.subscribeToBackendEvents>[0] | null = null;
    vi.spyOn(api, 'subscribeToBackendEvents').mockImplementation(async (h) => {
      handlers = h;
      return () => {};
    });
    vi.spyOn(api, 'getUsageHistory').mockResolvedValue({
      account_key: 'acc-a',
      range: '24h',
      from: '2026-12-09T12:00:00Z',
      to: '2026-12-10T12:00:00Z',
      samples: [],
      buckets: [],
      total_spent_cu: 0,
      total_topup_cu: 0,
      current_balance_cu: 77.77,
      current_rate_per_hour: 1.5,
      peak_rate_per_hour: null,
      avg_spent_per_hour: null,
      hours_until_empty: null,
      tracking_since: null,
    });
    render(<MachinesPage t={translations.en} language="en" />);
    expect(await screen.findByText('77.77 CU')).toBeInTheDocument();
    await waitFor(() => expect(handlers?.onUsageUpdated).toBeTypeOf('function'));

    act(() => {
      handlers!.onUsageUpdated!(usage('acc-b', 12.34));
    });
    expect(screen.queryByText('12.34 CU')).not.toBeInTheDocument();
    expect(screen.getByText('77.77 CU')).toBeInTheDocument();

    // Same-account updates still apply.
    act(() => {
      handlers!.onUsageUpdated!(usage('acc-a', 70.01));
    });
    expect(screen.getByText('70.01 CU')).toBeInTheDocument();
  });
  it('renders the list when the backend pushes machines-updated before list_machines returns', async () => {
    // Mirrors src-tauri machines.rs: refreshing the list emits machines-updated, then replies.
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    let handlers: Parameters<typeof api.subscribeToBackendEvents>[0] | null = null;
    vi.spyOn(api, 'subscribeToBackendEvents').mockImplementation(async (h) => {
      handlers = h;
      return () => {};
    });
    vi.spyOn(api, 'listMachines').mockImplementation(async () => {
      await waitFor(() => expect(handlers).not.toBeNull());
      handlers!.onMachinesUpdated!([A, B]);
      return snapshot([A, B]);
    });
    render(<MachinesPage t={translations.en} language="en" />);
    expect(await screen.findByTestId('machine-vm-a')).toBeInTheDocument();
    expect(screen.getByTestId('machine-vm-b')).toBeInTheDocument();
  });
  it('shows load-probe errors sanitized, both inline and in tooltips', async () => {
    const leak = 'ssh probe failed: /' + 'home/alice/.ssh/id_ed25519 Bearer tok.en.secret';
    const errLoad = {
      gpus: [], cpu_pct: null, cpu_cores: null, load_avg_1m: null, ram_used_gb: null,
      ram_total_gb: null, disk_used_gb: null, disk_total_gb: null, uptime_secs: null,
      sampled_at: null, error: leak,
    };
    const withReading = { ...errLoad, cpu_pct: 12, cpu_cores: 4, ram_used_gb: 2, ram_total_gb: 16, sampled_at: new Date().toISOString() };
    const snap = snapshot([{ ...A, load: errLoad }, { ...B, load: withReading }]);
    vi.spyOn(api, 'listMachines').mockResolvedValue(snap);
    vi.spyOn(api, 'probeMachineLoad').mockResolvedValue(snap);
    const { container } = render(<MachinesPage t={translations.en} language="en" />);
    await screen.findByTestId('machine-vm-a');
    await waitFor(() => expect(container.querySelector('.machine-load-error-detail')).not.toBeNull());
    expect(container.querySelector('.machine-load-error-detail')).toHaveTextContent('ssh probe failed');
    expect(container.querySelector('.machine-load-warn')).not.toBeNull();
    expect(container.innerHTML).not.toMatch(/\/home\/alice|tok\.en\.secret/);
  });

  it('explains what is happening while the machine list loads', async () => {
    vi.spyOn(api, 'listMachines').mockImplementation(() => new Promise(() => {}));
    render(<MachinesPage t={translations.en} language="en" />);
    expect(await screen.findByText(translations.en.machines.loadingHint)).toBeInTheDocument();
  });

  it('tells the user what to check when the machine list fails', async () => {
    vi.spyOn(api, 'listMachines').mockRejectedValue(new Error('network unreachable'));
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    render(<MachinesPage t={translations.en} language="en" />);
    const box = await screen.findByTestId('machines-list-error');
    expect(box).toHaveTextContent('network unreachable');
    expect(box).toHaveTextContent(translations.en.machines.listErrorHint);
  });
  it('localizes a coded backend error from the machine list by its code', async () => {
    vi.spyOn(api, 'listMachines').mockRejectedValue(
      new api.BackendError('AUTH_REQUIRED', 'colab sessions: credentials rejected')
    );
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    render(<MachinesPage t={translations.tr} language="tr" />);
    const box = await screen.findByTestId('machines-list-error');
    expect(box).toHaveTextContent(translations.tr.errors.authExpired);
    expect(box).not.toHaveTextContent('credentials rejected');
  });
});
