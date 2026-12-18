import type {
  GpuType,
  MachineInfo,
  MachineRequestInfo,
  MachinesSnapshot,
  UsageHistoryRange,
  UsageHistoryReport,
} from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay, mockState } from './mock';

const MOCK_ACTIVE_ACCOUNT = 'acc-mock-1';
const MOCK_SECOND_ACCOUNT = 'acc-mock-2';

const MOCK_T0 = Date.now();
function initialMockMachines(): MachineInfo[] {
  return [
    {
      id: 'gpu-a100-s-mock-dashboard',
      account_id: MOCK_ACTIVE_ACCOUNT,
      name: 'colabdash-qwen_vl',
      endpoint: 'gpu-a100-s-mock-dashboard',
      hardware: 'A100',
      shape: 'High-RAM',
      variant: 'GPU',
      origin: 'dashboard',
      service: 'qwen_vl',
      first_seen_at: new Date(MOCK_T0 - 52 * 60_000).toISOString(),
      can_stop: true,
      load: null,
    },
    {
      id: 'gpu-l4-s-mock-cli',
      account_id: MOCK_SECOND_ACCOUNT,
      name: 'ball2',
      endpoint: 'gpu-l4-s-mock-cli',
      hardware: 'L4',
      shape: 'Standard',
      variant: 'GPU',
      origin: 'cli',
      service: null,
      first_seen_at: new Date(MOCK_T0 - 27 * 60_000).toISOString(),
      can_stop: true,
      load: null,
    },
    {
      id: 'gpu-t4-s-mock-browser',
      account_id: MOCK_ACTIVE_ACCOUNT,
      name: null,
      endpoint: 'gpu-t4-s-mock-browser',
      hardware: 'T4',
      shape: 'Standard',
      variant: 'GPU',
      origin: 'external',
      service: null,
      first_seen_at: new Date(MOCK_T0 - 3 * 3600_000).toISOString(),
      can_stop: true,
      load: null,
    },
  ];
}
let mockMachines: MachineInfo[] = initialMockMachines();
let mockMachinesGen = 0;
let mockRequest: MachineRequestInfo | null = null;
let mockRequestTimer: ReturnType<typeof setTimeout> | null = null;

/** Test helper: restores the browser-preview machine list. */
export function resetMockMachines(): void {
  mockMachines = initialMockMachines();
  mockMachinesGen += 1;
  mockRequest = null;
  if (mockRequestTimer) clearTimeout(mockRequestTimer);
  mockRequestTimer = null;
}

function mockLoadFor(m: MachineInfo): MachineInfo['load'] {
  const vram: Record<string, number> = { A100: 40960, L4: 23034, T4: 15360 };
  const total = vram[m.hardware ?? ''] ?? 16000;
  const util = Math.round(Math.random() * 100);
  return {
    gpus: [
      {
        name: `NVIDIA ${m.hardware ?? 'GPU'}`,
        util_pct: util,
        mem_used_mb: Math.round(total * (0.2 + Math.random() * 0.6)),
        mem_total_mb: total,
        temp_c: 40 + Math.round(util / 3),
        power_w: 20 + util,
      },
    ],
    cpu_pct: Math.round(Math.random() * 600) / 10,
    cpu_cores: m.hardware === 'A100' ? 12 : 8,
    load_avg_1m: Math.round(Math.random() * 400) / 100,
    ram_used_gb: Math.round(Math.random() * 300) / 10,
    ram_total_gb: m.shape === 'High-RAM' ? 83.5 : 53,
    disk_used_gb: 34.8,
    disk_total_gb: 253.1,
    uptime_secs: (Date.now() - Date.parse(m.first_seen_at)) / 1000,
    sampled_at: new Date().toISOString(),
    error: null,
  };
}

function buildMockMachinesSnapshot(): MachinesSnapshot {
  mockState.usage.active_assignments = mockMachines.filter(
    (m) => m.account_id === mockState.active_account_id
  ).length;
  return {
    machines: structuredClone(mockMachines),
    fetched_at: new Date().toISOString(),
    error: null,
    usage: structuredClone(mockState.usage),
    account_id: mockState.active_account_id,
    accounts: mockState.accounts.map((a) => ({
      id: a.id,
      email: a.email,
      label: a.label,
      is_active: a.id === mockState.active_account_id,
    })),
    request: mockRequest ? structuredClone(mockRequest) : null,
  };
}

/** Browser preview: hands a machine to a service (it leaves the idle list). */
export function mockAttachMachine(machineId: string, service: MachineInfo['service']): void {
  mockMachines = mockMachines.map((m) =>
    m.id === machineId ? { ...m, name: `colabdash-${service}`, origin: 'dashboard', service } : m
  );
}

/** Requests a machine without a model; the search continues in the background. */
export async function requestMachine(
  gpu: GpuType,
  highMem: boolean,
  retryGpus: GpuType[]
): Promise<MachinesSnapshot> {
  if (!isTauriEnv()) {
    if (mockRequest?.status === 'searching') {
      throw new Error('A machine request is already running; cancel it first.');
    }
    const sessionName = `colabdash-machine-${Math.random().toString(16).slice(2, 8)}`;
    mockRequest = {
      status: 'searching',
      gpu,
      high_mem: highMem,
      retry_gpus: retryGpus.filter((g) => g !== gpu),
      session_name: sessionName,
      round: 1,
      message: `Round 1/∞: trying ${gpu}...`,
      provisioned_gpu: null,
      started_at: new Date().toISOString(),
      finished_at: null,
      release_at: null,
    };
    const gen = mockMachinesGen;
    mockRequestTimer = setTimeout(() => {
      if (gen !== mockMachinesGen || mockRequest?.session_name !== sessionName) return;
      const now = Date.now();
      mockRequest = {
        ...mockRequest,
        status: 'ready',
        provisioned_gpu: gpu,
        message: null,
        finished_at: new Date(now).toISOString(),
        release_at: new Date(now + 30 * 60_000).toISOString(),
      };
      mockMachines = [
        ...mockMachines,
        {
          id: `gpu-${gpu.toLowerCase()}-s-mock-${sessionName.slice(-6)}`,
          account_id: mockState.active_account_id,
          name: sessionName,
          endpoint: `gpu-${gpu.toLowerCase()}-s-mock-${sessionName.slice(-6)}`,
          hardware: gpu,
          shape: highMem ? 'High-RAM' : 'Standard',
          variant: 'GPU',
          origin: 'dashboard',
          service: null,
          first_seen_at: new Date(now).toISOString(),
          can_stop: true,
          load: null,
        },
      ];
    }, 2500);
    return buildMockMachinesSnapshot();
  }
  return invoke<MachinesSnapshot>('request_machine', { gpu, highMem, retryGpus });
}

/** Cancels a searching machine request, or dismisses a finished one. */
export async function cancelMachineRequest(): Promise<MachinesSnapshot> {
  if (!isTauriEnv()) {
    if (mockRequestTimer) clearTimeout(mockRequestTimer);
    mockRequestTimer = null;
    mockRequest =
      mockRequest?.status === 'searching'
        ? { ...mockRequest, status: 'cancelled', message: null, finished_at: new Date().toISOString() }
        : null;
    return buildMockMachinesSnapshot();
  }
  return invoke<MachinesSnapshot>('cancel_machine_request');
}

export async function listMachines(refresh = true): Promise<MachinesSnapshot> {
  if (!isTauriEnv()) {
    if (refresh) await mockDelay(300);
    return buildMockMachinesSnapshot();
  }
  return invoke<MachinesSnapshot>('list_machines', { refresh });
}

export async function stopMachine(
  machineId: string,
  accountId?: string | null
): Promise<MachinesSnapshot> {
  if (!isTauriEnv()) {
    const target = mockMachines.find((m) => m.id === machineId);
    if (
      (accountId != null && accountId !== mockState.active_account_id) ||
      (target && target.account_id !== mockState.active_account_id)
    ) {
      throw new Error('Machine belongs to another account and is read-only.');
    }
    const gen = mockMachinesGen;
    await new Promise((r) => setTimeout(r, 400));
    if (gen === mockMachinesGen) mockMachines = mockMachines.filter((m) => m.id !== machineId);
    return buildMockMachinesSnapshot();
  }
  return invoke<MachinesSnapshot>('stop_machine', { machineId, accountId: accountId ?? null });
}

export async function probeMachineLoad(): Promise<MachinesSnapshot> {
  if (!isTauriEnv()) {
    const gen = mockMachinesGen;
    await mockDelay(900);
    if (gen === mockMachinesGen) {
      mockMachines = mockMachines.map((m) => ({ ...m, load: mockLoadFor(m) }));
    }
    return buildMockMachinesSnapshot();
  }
  return invoke<MachinesSnapshot>('probe_machine_load');
}

function buildMockUsageHistory(range: UsageHistoryRange): UsageHistoryReport {
  const hours = range === '24h' ? 24 : range === '7d' ? 168 : 720;
  const bucketH = range === '24h' ? 1 : range === '7d' ? 6 : 24;
  const now = Date.now();
  const from = now - hours * 3600_000;
  const samples: UsageHistoryReport['samples'] = [];
  let bal = 240 + hours * 0.4;
  const step = Math.max(1, Math.floor(hours / 120));
  for (let h = 0; h <= hours; h += step) {
    const busy = Math.sin(h / 5) > 0.2;
    const rate = busy ? 1.96 + (h % 3) * 1.2 : 0;
    bal = Math.max(0, bal - rate * step);
    if (h === Math.floor(hours * 0.6)) bal += 100;
    samples.push({
      ts: new Date(from + h * 3600_000).toISOString(),
      balance_cu: Math.round(bal * 100) / 100,
      rate_per_hour: rate,
      active_assignments: busy ? 1 + (h % 2) : 0,
    });
  }
  const target = mockState.usage.balance_cu ?? bal;
  const shift = target - (samples[samples.length - 1].balance_cu ?? 0);
  for (const smp of samples) smp.balance_cu = Math.round(((smp.balance_cu ?? 0) + shift) * 100) / 100;
  const buckets: UsageHistoryReport['buckets'] = [];
  const n = hours / bucketH;
  const alignedEnd = Math.ceil(now / (bucketH * 3600_000)) * bucketH * 3600_000;
  for (let i = 0; i < n; i++) {
    const start = alignedEnd - (n - i) * bucketH * 3600_000;
    const end = start + bucketH * 3600_000;
    let spent = 0;
    let topup = 0;
    let peak: number | null = null;
    let maxA = 0;
    for (let k = 1; k < samples.length; k++) {
      const t = Date.parse(samples[k].ts);
      if (t < start || t >= end) continue;
      const d = (samples[k - 1].balance_cu ?? 0) - (samples[k].balance_cu ?? 0);
      if (d > 0) spent += d;
      else topup -= d;
      peak = Math.max(peak ?? 0, samples[k].rate_per_hour ?? 0);
      maxA = Math.max(maxA, samples[k].active_assignments);
    }
    buckets.push({
      start: new Date(start).toISOString(),
      end: new Date(end).toISOString(),
      spent_cu: Math.round(spent * 1000) / 1000,
      topup_cu: Math.round(topup * 1000) / 1000,
      peak_rate_per_hour: peak,
      max_assignments: maxA,
    });
  }
  const total = buckets.reduce((a, b) => a + b.spent_cu, 0);
  const last = samples[samples.length - 1];
  return {
    account_key: 'mock',
    range,
    from: new Date(from).toISOString(),
    to: new Date(now).toISOString(),
    samples,
    buckets,
    total_spent_cu: Math.round(total * 1000) / 1000,
    total_topup_cu: 100,
    current_balance_cu: last.balance_cu,
    current_rate_per_hour: last.rate_per_hour,
    peak_rate_per_hour: Math.max(...samples.map((s) => s.rate_per_hour ?? 0)),
    avg_spent_per_hour: Math.round((total / hours) * 1000) / 1000,
    hours_until_empty:
      last.rate_per_hour && last.balance_cu ? Math.round((last.balance_cu / last.rate_per_hour) * 10) / 10 : null,
    tracking_since: samples[0].ts,
  };
}

export async function getUsageHistory(range: UsageHistoryRange): Promise<UsageHistoryReport> {
  if (!isTauriEnv()) {
    await mockDelay(250);
    return buildMockUsageHistory(range);
  }
  return invoke<UsageHistoryReport>('get_usage_history', { range });
}
