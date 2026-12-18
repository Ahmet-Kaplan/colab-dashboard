import { render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { MachineInfo, MachinesSnapshot } from '../types/api';
import { useMachinesList } from './useMachinesList';
import * as api from '../api/tauri';

const machine = (id: string, name: string, accountId: string): MachineInfo => ({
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
  load: {
    gpus: [],
    cpu_pct: null,
    cpu_cores: null,
    load_avg_1m: null,
    ram_used_gb: null,
    ram_total_gb: null,
    disk_used_gb: null,
    disk_total_gb: null,
    uptime_secs: null,
    sampled_at: '2026-12-10T10:00:00Z',
    error: null,
  },
});

const snapshot = (machines: MachineInfo[]): MachinesSnapshot => ({
  machines,
  fetched_at: '2026-12-10T10:00:00Z',
  error: null,
  usage: {
    balance_cu: 1,
    usage_rate_per_hour: 1,
    active_assignments: 1,
    session_cu_spent: 0,
    daily_cu_spent: 0,
    daily_date: '2026-12-10',
    last_updated_at: '2026-12-10T10:00:00Z',
    last_refreshed_at: '2026-12-10T10:00:00Z',
    account_id: 'acc-a',
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: null,
  },
  account_id: 'acc-a',
  accounts: [
    { id: 'acc-a', email: 'a@example.com', label: 'A', is_active: true },
    { id: 'acc-b', email: 'b@example.com', label: 'B', is_active: false },
  ],
});

function Harness({ activeAccountId }: { activeAccountId: string | null }) {
  const machines = useMachinesList(true, 'k', activeAccountId);
  return <div data-testid="names">{[...machines].sort((a, b) => a.id.localeCompare(b.id)).map((m) => m.name).join(',')}</div>;
}

describe('useMachinesList', () => {
  afterEach(() => vi.restoreAllMocks());

  it('filters cached machines to the active account and re-filters on switch', async () => {
    const a = machine('a-1', 'alpha', 'acc-a');
    const b = machine('b-1', 'bravo', 'acc-b');
    vi.spyOn(api, 'listMachines').mockResolvedValue(snapshot([a, b]));
    vi.spyOn(api, 'probeMachineLoad').mockResolvedValue(snapshot([a, b]));
    vi.spyOn(api, 'subscribeToBackendEvents').mockResolvedValue(() => {});

    const view = render(<Harness activeAccountId="acc-a" />);
    await waitFor(() => expect(screen.getByTestId('names')).toHaveTextContent('alpha'));
    expect(screen.getByTestId('names')).not.toHaveTextContent('bravo');

    view.rerender(<Harness activeAccountId="acc-b" />);
    await waitFor(() => expect(screen.getByTestId('names')).toHaveTextContent('bravo'));
    expect(screen.getByTestId('names')).not.toHaveTextContent('alpha');
  });
});
