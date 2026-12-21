import type {
  ActivityEntry,
  BackupSummary,
  HistoryEvent,
  Insights,
  JobInfo,
  LedgerJob,
  MetricSeries,
} from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay } from './mock';

/** Browser-preview stand-ins for the job/insights endpoints (Tauri calls the backend instead). */

const MOCK_NOW = Date.now();

const MOCK_TRAIN_LINES: string[] = (() => {
  const lines: string[] = ['$ colab run --gpu T4 -s train-gpu train.py'];
  for (let step = 1; step <= 120; step += 1) {
    const loss = Math.max(0.18, 3.1 * Math.exp(-step / 38) + (step % 7) * 0.004);
    lines.push(
      `epoch ${step <= 60 ? 1 : 2}/2 step ${step}/120 loss ${loss.toFixed(4)} lr 0.0002`
    );
    if (step % 10 === 0) {
      lines.push(
        `${step}/120 [00:${String((step * 3) % 60).padStart(2, '0')}<00:${String(
          Math.max(0, 60 - step / 2)
        ).padStart(2, '0')}] 1.5it/s`
      );
    }
  }
  return lines;
})();

const MOCK_EVAL_LINES: string[] = [
  '$ colab run --gpu L4 -s eval-sweep eval.py',
  'step 40/80 accuracy 0.871 f1 0.864 loss 0.41',
  'step 41/80 accuracy 0.873 f1 0.866 loss 0.4',
  'Traceback (most recent call last):',
  '  File "eval.py", line 88, in <module>',
  'ValueError: expected 4 columns, got 3',
];

function mockJobs(): JobInfo[] {
  const at = (secondsAgo: number) => new Date(MOCK_NOW - secondsAgo * 1000).toISOString();
  return [
    {
      name: 'train-gpu.log',
      path: '~/colab-runs/train-gpu.log',
      session: 'train-gpu',
      size: 48_120,
      mtime: at(12),
      silent_s: 12,
      stalled: false,
      state: 'running',
      progress: 0.62,
      eta_s: 1850,
      speed: '1.5 it/s',
      metrics: [
        { name: 'loss', value: 0.6498 },
        { name: 'lr', value: 0.0002 },
      ],
      last_error: null,
    },
    {
      name: 'eval-sweep.log',
      path: '~/colab-runs/eval-sweep.log',
      session: 'eval-sweep',
      size: 9_800,
      mtime: at(240),
      silent_s: 240,
      stalled: false,
      state: 'failed',
      progress: 0.51,
      eta_s: null,
      speed: null,
      metrics: [{ name: 'accuracy', value: 0.873 }],
      last_error: 'ValueError: expected 4 columns, got 3',
    },
    {
      name: 'data-prep.log',
      path: '~/colab-runs/data-prep.log',
      session: 'data-prep',
      size: 3_200,
      mtime: at(1_400),
      silent_s: 1_400,
      stalled: true,
      state: 'stalled',
      progress: 0.32,
      eta_s: null,
      speed: null,
      metrics: [],
      last_error: null,
    },
  ];
}

function mockJobLines(path: string): string[] {
  if (path.includes('eval-sweep')) return MOCK_EVAL_LINES;
  if (path.includes('data-prep')) return ['$ colab run -s data-prep prep.py', 'shard 4/12 done'];
  return MOCK_TRAIN_LINES;
}

function mockJobMetrics(path: string, points: number): MetricSeries[] {
  const lines = mockJobLines(path);
  const series: MetricSeries[] = [];
  for (let i = 0; i < lines.length; i += 1) {
    const match = /loss ([0-9.]+)/.exec(lines[i]);
    const step = /step (\d+)\/\d+/.exec(lines[i]);
    if (!match) continue;
    let entry = series.find((s) => s.name === 'loss');
    if (!entry) {
      entry = { name: 'loss', count: 0, points: [] };
      series.push(entry);
    }
    entry.count += 1;
    entry.points.push({ line: i + 1, step: step ? Number(step[1]) : null, value: Number(match[1]) });
  }
  for (const s of series) {
    if (s.points.length > points) {
      const stride = s.points.length / points;
      s.points = Array.from({ length: points }, (_, k) => s.points[Math.floor(k * stride)]);
    }
  }
  return series;
}

export async function listJobs(): Promise<JobInfo[]> {
  if (!isTauriEnv()) {
    await mockDelay(120);
    return mockJobs();
  }
  return invoke<JobInfo[]>('list_jobs');
}

export async function getJobLog(path: string, lines = 300): Promise<string[]> {
  if (!isTauriEnv()) {
    await mockDelay(80);
    const all = mockJobLines(path);
    return all.slice(-lines);
  }
  return invoke<string[]>('get_job_log', { path, lines });
}

export async function getJobMetrics(path: string, points = 200): Promise<MetricSeries[]> {
  if (!isTauriEnv()) {
    await mockDelay(80);
    return mockJobMetrics(path, points);
  }
  return invoke<MetricSeries[]>('get_job_metrics', { path, points });
}

function buildMockInsights(): Insights {
  const jobs = mockJobs();
  return {
    schema: 1,
    generated_at: new Date(MOCK_NOW).toISOString(),
    spend: { today: 6.82, '7d': 31.4, '30d': 96.2, measured_since: new Date(MOCK_NOW - 12 * 86_400_000).toISOString() },
    runway: { hours: 9.5, empty_at: new Date(MOCK_NOW + 9.5 * 3_600_000).toISOString() },
    machines: {
      'gpu-a100-s-mock-dashboard': {
        uptime_s: 3_120,
        idle_s: 0,
        rate_per_hour: 11.77,
        rate_estimated: true,
        cost_cu: 10.2,
        idle_cost_cu: null,
      },
      'gpu-t4-s-mock-browser': {
        uptime_s: 10_800,
        idle_s: null,
        rate_per_hour: 1.76,
        rate_estimated: true,
        cost_cu: 5.28,
        idle_cost_cu: null,
      },
    },
    idle_cost_cu: 0,
    machine_hours_7d: { A100: 3.0, CPU: 9.0, T4: 6.0 },
    runs: { '24h': { ok: 3, failed: 1 }, '7d': { ok: 12, failed: 2 } },
    jobs,
    attention: [
      {
        severity: 'critical',
        kind: 'runway',
        subject: 'compute units',
        message: 'Compute units run out in about 9 h 30 min.',
        command: null,
      },
      {
        severity: 'warning',
        kind: 'orphan',
        subject: 'gpu-t4-s-mock-browser',
        message:
          'gpu-t4-s-mock-browser is assigned on Colab without a colab CLI session; it keeps billing until you stop it.',
        command: null,
        machine_id: 'gpu-t4-s-mock-browser',
      },
      {
        severity: 'warning',
        kind: 'stalled',
        subject: 'data-prep.log',
        message: 'data-prep.log has printed nothing for 23 min while data-prep runs.',
        command: 'tail -n 50 ~/colab-runs/data-prep.log',
        path: '~/colab-runs/data-prep.log',
      },
      {
        severity: 'warning',
        kind: 'failed',
        subject: 'eval-sweep.log',
        message: 'eval-sweep.log ended with an error 4 min ago: ValueError: expected 4 columns, got 3',
        command: null,
        path: '~/colab-runs/eval-sweep.log',
      },
    ],
    thresholds: { idle_minutes: 30, stall_minutes: 15, runway_hours: 12 },
  };
}

export async function getInsights(): Promise<Insights> {
  if (!isTauriEnv()) {
    await mockDelay(120);
    return buildMockInsights();
  }
  return invoke<Insights>('get_insights');
}

function mockHistory(session: string): HistoryEvent[] {
  return [
    {
      timestamp: new Date(MOCK_NOW - 7_200_000).toISOString(),
      type: 'session_created',
      details: { endpoint: 'gpu-t4-s-mock-browser', accelerator: 'T4' },
    },
    {
      timestamp: new Date(MOCK_NOW - 7_000_000).toISOString(),
      type: 'execution',
      code: 'print("loading dataset")\nprint(len(rows))',
      output: 'loading dataset\n12,480 rows\n',
      images: 0,
    },
    {
      timestamp: new Date(MOCK_NOW - 6_600_000).toISOString(),
      type: 'execution',
      code: 'train(model, loader)',
      output: 'epoch 1/2 loss 0.42\n',
      images: 0,
    },
    {
      timestamp: new Date(MOCK_NOW - 6_200_000).toISOString(),
      type: 'execution',
      code: 'import evaluate; evaluate.run()',
      output: '',
      images: 0,
      error: 'ValueError: expected 4 columns, got 3',
    },
    {
      timestamp: new Date(MOCK_NOW - 3_600_000).toISOString(),
      type: 'session_terminated',
    },
  ].map((e) => ({ ...e, session }));
}

export async function listSessionHistory(session: string, limit = 50): Promise<HistoryEvent[]> {
  if (!isTauriEnv()) {
    await mockDelay(80);
    return mockHistory(session).slice(-limit);
  }
  return invoke<HistoryEvent[]>('list_session_history', { session, limit });
}

export async function getRecentActivity(limit = 20): Promise<ActivityEntry[]> {
  if (!isTauriEnv()) {
    await mockDelay(80);
    const sessions = ['train-gpu', 'eval-sweep'];
    const entries: ActivityEntry[] = [];
    for (const session of sessions) {
      for (const event of mockHistory(session)) entries.push({ ...event, session });
    }
    entries.sort((a, b) => (b.timestamp ?? '').localeCompare(a.timestamp ?? ''));
    return entries.slice(0, limit);
  }
  return invoke<ActivityEntry[]>('get_recent_activity', { limit });
}

export async function listHistorySessions(): Promise<string[]> {
  if (!isTauriEnv()) {
    await mockDelay(60);
    return ['train-gpu', 'eval-sweep'];
  }
  const activity = await getRecentActivity(200);
  return Array.from(new Set(activity.map((a) => a.session)));
}

export async function exportBackup(): Promise<string> {
  if (!isTauriEnv()) {
    await mockDelay(150);
    return `~/.config/colab-dashboard/backups/colab-dashboard-backup-${new Date()
      .toISOString()
      .slice(0, 19)
      .replace(/[-:T]/g, '')}.json`;
  }
  return invoke<string>('export_backup');
}

export async function importBackup(path: string): Promise<BackupSummary> {
  if (!isTauriEnv()) {
    await mockDelay(200);
    if (!path.trim()) throw new Error('Backup file is invalid: path is empty');
    return {
      config_restored: true,
      usage_files: 1,
      chats_restored: true,
      previous_config_backup: '~/.config/colab-dashboard/config.json.backup-mock',
      restored_at: new Date().toISOString(),
    };
  }
  return invoke<BackupSummary>('import_backup', { path });
}

function mockLedger(): LedgerJob[] {
  const at = (secondsAgo: number) => new Date(MOCK_NOW - secondsAgo * 1000).toISOString();
  return [
    {
      id: 'mock-job-1',
      kind: 'service_start',
      status: 'failed',
      service: 'flux',
      request: { service: 'flux', model_id: 'krea-2-turbo-standard', gpu: 'A100' },
      effective_params: {},
      stage: 'failed',
      progress: null,
      error: 'A100 capacity unavailable',
      created_at: at(3600),
      updated_at: at(3480),
      retry_of: null,
      request_key: null,
      events: [
        { seq: 1, ts: at(3600), stage: 'started', message: 'Job started.' },
        { seq: 2, ts: at(3540), stage: 'running', message: 'Waiting for the Colab VM.' },
        { seq: 3, ts: at(3480), stage: 'failed', message: 'Job failed: A100 capacity unavailable' },
      ],
    },
    {
      id: 'mock-job-2',
      kind: 'image',
      status: 'succeeded',
      service: 'flux',
      request: { prompt: 'night street in Istanbul' },
      effective_params: {},
      stage: 'finished',
      progress: null,
      error: null,
      created_at: at(1800),
      updated_at: at(1750),
      retry_of: null,
      request_key: null,
      events: [
        { seq: 1, ts: at(1800), stage: 'started', message: 'Job started.' },
        { seq: 2, ts: at(1790), stage: 'generating', message: 'Sending the request to the image worker.' },
        { seq: 3, ts: at(1750), stage: 'finished', message: 'Job finished.' },
      ],
    },
  ];
}

export async function listJobsLedger(
  status?: string | null,
  search?: string | null,
  limit = 100
): Promise<LedgerJob[]> {
  if (!isTauriEnv()) {
    await mockDelay(80);
    let jobs = mockLedger();
    if (status) jobs = jobs.filter((j) => j.status === status);
    if (search) {
      const q = search.toLowerCase();
      jobs = jobs.filter(
        (j) =>
          j.kind.includes(q) ||
          (j.service ?? '').includes(q) ||
          (j.error ?? '').toLowerCase().includes(q)
      );
    }
    return jobs.slice(0, limit);
  }
  return invoke<LedgerJob[]>('list_jobs_ledger', {
    status: status ?? null,
    search: search ?? null,
    limit,
  });
}

export async function retryJob(id: string): Promise<LedgerJob> {
  if (!isTauriEnv()) {
    await mockDelay(200);
    const old = mockLedger().find((j) => j.id === id);
    if (!old) throw new Error('Job not found in the ledger');
    return {
      ...old,
      id: `${old.id}-retry`,
      status: 'succeeded',
      stage: 'finished',
      error: null,
      retry_of: id,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
      events: [{ seq: 1, ts: new Date().toISOString(), stage: 'started', message: 'Job started.' }],
    };
  }
  return invoke<LedgerJob>('retry_job', { id });
}
