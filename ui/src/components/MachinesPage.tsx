import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  Cpu,
  Gauge,
  HardDrive,
  Loader2,
  Lock,
  MemoryStick,
  RefreshCw,
  Server,
  Square,
  Table2,
  Thermometer,
  Zap,
} from 'lucide-react';
import type { Translations } from '../i18n/translations';
import { formatStatusMessage, formatUserError } from '../i18n/errorMessages';
import { getInsights } from '../api/tauri';
import { formatNumber } from '../lib/format';
import { parseEligibleGpus } from '../lib/gpu';
import { DarkSelect } from './DarkSelect';
import { MachineRequestPanel } from './MachineRequestPanel';
import type {
  LanguageCode,
  MachineInfo,
  MachineInsight,
  MachinesSnapshot,
  SpendBucket,
  UsageHistoryRange,
  UsageHistoryReport,
  UsageSample,
} from '../types/api';
import {
  getUsageHistory,
  cancelMachineRequest,
  listMachines,
  requestMachine,
  probeMachineLoad,
  stopMachine,
  subscribeToBackendEvents,
} from '../api/tauri';

const LIST_INTERVAL_MS = 30_000;
// Each probe is one HTTP read of the runtime's resource endpoint; no kernel is created.
const LOAD_INTERVAL_MS = 60_000;
// All machines with an endpoint are sampled read-only via `/api/colab/resources` (no kernel created).

const isSampled = (m: MachineInfo) => Boolean(m.endpoint);

/** Probing runs only while the page is visible and the window has focus. */
function pageActive(): boolean {
  return document.visibilityState !== 'hidden' && document.hasFocus();
}
const HISTORY_INTERVAL_MS = 60_000;
const SERIES_COLOR = '#818cf8';
const ALL_ACCOUNTS = '__all__';

interface MachinesPageProps {
  t: Translations;
  language: LanguageCode;
  onToast?: (msg: string, tone?: 'info' | 'error') => void;
  /** From the dashboard state; used to refresh the list/credits immediately on account switch. */
  activeAccountId?: string | null;
}

function sameAccount(a: string | null | undefined, b: string | null | undefined): boolean {
  return (a ?? null) === (b ?? null);
}

/** Internal key that keeps same-id machines on different accounts distinct. */
function machineKey(m: Pick<MachineInfo, 'id' | 'account_id'>): string {
  return `${m.account_id ?? ''}\u0000${m.id}`;
}

function accountDisplayName(account: { label: string; email: string }): string {
  const label = account.label.trim() || account.email;
  return label === account.email ? label : `${label} (${account.email})`;
}

// ---------- formatting helpers ----------
function fmtNum(v: number | null | undefined, digits: number, loc: string): string {
  if (v == null || !Number.isFinite(v)) return '—';
  return formatNumber(v, loc, digits);
}

function fmtVmCount(n: number, t: Translations): string {
  return (n === 1 ? t.machines.vmCountOne : t.machines.vmCountMany).replace('{count}', String(n));
}

function fmtDuration(secs: number | null | undefined, t: Translations): string {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return '—';
  const { unitDay: D, unitHour: H, unitMinute: M } = t.machines;
  const m = Math.floor(secs / 60);
  const h = Math.floor(m / 60);
  const d = Math.floor(h / 24);
  if (d > 0) return `${d}${D} ${h % 24}${H}`;
  if (h > 0) return `${h}${H} ${m % 60}${M}`;
  return `${Math.max(1, m)}${M}`;
}

function fmtHours(h: number | null | undefined, t: Translations): string {
  if (h == null || !Number.isFinite(h)) return '—';
  return fmtDuration(h * 3600, t);
}

function locale(lang: LanguageCode): string {
  return lang === 'tr' ? 'tr-TR' : 'en-US';
}

function fmtTime(iso: string | null | undefined, lang: LanguageCode, withDate = false): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleString(locale(lang), {
    hour: '2-digit',
    minute: '2-digit',
    ...(withDate ? { day: '2-digit', month: 'short' } : {}),
  });
}

function pct(used: number | null | undefined, total: number | null | undefined): number | null {
  if (used == null || total == null || !(total > 0)) return null;
  return Math.max(0, Math.min(100, (used / total) * 100));
}

function loadLevel(p: number | null): 'low' | 'mid' | 'high' {
  if (p == null) return 'low';
  if (p >= 90) return 'high';
  if (p >= 60) return 'mid';
  return 'low';
}

// ---------- meter ----------
const Meter: React.FC<{
  label: string;
  icon: React.ReactNode;
  value: number | null;
  text: string;
}> = ({ label, icon, value, text }) => (
  <div className="machine-meter" title={`${label}: ${text}`}>
    <div className="machine-meter-top">
      <span className="machine-meter-label">
        {icon}
        {label}
      </span>
      <span className="machine-meter-val">{text}</span>
    </div>
    <div
      className="vm-resource-track"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={value == null ? undefined : Math.round(value)}
    >
      <div
        className={`vm-resource-fill machine-fill-${loadLevel(value)}`}
        style={{ width: `${(value ?? 0).toFixed(1)}%` }}
      />
    </div>
  </div>
);

// ---------- loading placeholders ----------
const METER_KEYS = ['gpu', 'vram', 'cpu', 'ram', 'disk'] as const;

const MeterSkeletons: React.FC<{ t: Translations }> = ({ t }) => {
  const labels: Record<(typeof METER_KEYS)[number], string> = {
    gpu: t.machines.gpuUtil,
    vram: t.machines.vram,
    cpu: t.machines.cpu,
    ram: t.machines.ram,
    disk: t.machines.disk,
  };
  return (
    <div className="machine-meters" aria-hidden="true">
      {METER_KEYS.map((k) => (
        <div key={k} className="machine-meter">
          <div className="machine-meter-top">
            <span className="machine-meter-label">{labels[k]}</span>
            <span className="skeleton skeleton-text" style={{ width: 44 }} />
          </div>
          <div className="skeleton skeleton-bar" />
        </div>
      ))}
    </div>
  );
};

const MachineCardSkeleton: React.FC = () => (
  <div className="machine-card machine-card-skeleton" aria-hidden="true">
    <div className="machine-head">
      <div className="machine-identity" style={{ gap: 7 }}>
        <span className="skeleton skeleton-pill" />
        <span className="skeleton skeleton-text" style={{ width: 130, height: 12 }} />
        <span className="skeleton skeleton-text" style={{ width: 90 }} />
      </div>
      <span className="skeleton skeleton-btn" />
    </div>
    <span className="skeleton skeleton-text" style={{ width: '70%' }} />
    <div className="machine-meters">
      {METER_KEYS.map((k) => (
        <div key={k} className="machine-meter">
          <span className="skeleton skeleton-text" style={{ width: '60%' }} />
          <div className="skeleton skeleton-bar" />
        </div>
      ))}
    </div>
  </div>
);

const CreditSkeleton: React.FC = () => (
  <div aria-hidden="true">
    <div className="stat-tiles">
      {[0, 1, 2, 3].map((i) => (
        <div key={i} className="stat-tile">
          <span className="skeleton skeleton-text" style={{ width: 70 }} />
          <span className="skeleton skeleton-text" style={{ width: 110, height: 18, marginTop: 4 }} />
        </div>
      ))}
    </div>
    <div className="skeleton skeleton-chart" />
    <div className="skeleton skeleton-chart" />
  </div>
);

function useNow(active: boolean, everyMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(id);
  }, [active, everyMs]);
  return now;
}

// ---------- machine card ----------
const MachineCard: React.FC<{
  m: MachineInfo;
  t: Translations;
  language: LanguageCode;
  liveLoad: boolean;
  stopping: boolean;
  /** Whether this machine belongs to the currently active account (only those are stoppable). */
  isOwnAccount: boolean;
  showAccountBadge: boolean;
  accountLabel: string | null;
  /** When a load probe is in flight, ms timestamp it started. */
  probeStartedAt: number | null;
  insight?: MachineInsight | null;
  onStop: (m: MachineInfo) => void;
  onRetryLoad: () => void;
}> = ({
  m,
  t,
  language,
  liveLoad,
  stopping,
  isOwnAccount,
  showAccountBadge,
  accountLabel,
  probeStartedAt,
  insight = null,
  onStop,
  onRetryLoad,
}) => {
  const tm = t.machines;
  const sampled = isSampled(m);
  const load = sampled ? m.load : null;
  const probing = sampled && probeStartedAt != null;
  const now = useNow(probing);
  const elapsed = probing ? Math.max(0, Math.round((now - probeStartedAt) / 1000)) : 0;
  const hasReading =
    !!load &&
    !(
      load.error &&
      !load.gpus?.length &&
      load.cpu_pct == null &&
      load.ram_total_gb == null &&
      load.disk_total_gb == null
    );
  const sampledMs = load?.sampled_at ? Date.parse(load.sampled_at) : NaN;
  const stale =
    hasReading && Number.isFinite(sampledMs) && Date.now() - sampledMs > LOAD_INTERVAL_MS * 3;
  const title =
    m.origin === 'dashboard' && m.service
      ? t.services[m.service].title
      : m.name ?? tm.unnamed;
  const parsedFirstSeen = Date.parse(m.first_seen_at);
  const rawUptime =
    load?.uptime_secs ??
    (Number.isFinite(parsedFirstSeen) ? (Date.now() - parsedFirstSeen) / 1000 : 0);
  const uptimeSecs = Number.isFinite(rawUptime) ? Math.max(0, rawUptime) : 0;
  const uptimeIsLowerBound = load?.uptime_secs == null;
  const gpu = load?.gpus?.[0];
  const vramPct = pct(gpu?.mem_used_mb, gpu?.mem_total_mb);
  const ramPct = pct(load?.ram_used_gb, load?.ram_total_gb);
  const diskPct = pct(load?.disk_used_gb, load?.disk_total_gb);

  return (
    <div
      className={`machine-card origin-${m.origin}${stopping ? ' is-stopping' : ''}`}
      data-testid={`machine-${m.id}`}
      aria-busy={stopping || (sampled && liveLoad && !hasReading && !(load?.error && !probing))}
    >
      <div className="machine-head">
        <div className="machine-identity">
          <div className="machine-badge-row">
            <span className={`machine-origin origin-${m.origin}`} title={tm.originHint[m.origin]}>
              {tm.origin[m.origin]}
            </span>
            {showAccountBadge && accountLabel && (
              <span className="machine-account" title={accountLabel}>
                {accountLabel}
              </span>
            )}
          </div>
          <strong className="machine-title" title={m.endpoint ?? undefined}>
            {title}
          </strong>
          <span className="machine-hw">
            {[m.hardware, m.shape].filter(Boolean).join(' · ') || '—'}
          </span>
        </div>
        <div className="machine-actions">
          <span
            className="machine-uptime"
            title={uptimeIsLowerBound ? `${tm.uptime}: ${tm.uptimeSeen}` : tm.uptime}
          >
            {tm.uptime}: {uptimeIsLowerBound ? '≥ ' : ''}
            {fmtDuration(uptimeSecs, t)}
          </span>
          {m.can_stop && isOwnAccount && (
            <button
              type="button"
              className="btn btn-sm btn-danger-soft"
              disabled={stopping}
              onClick={() => onStop(m)}
            >
              {stopping ? <Loader2 size={13} className="spin" /> : <Square size={12} />}
              <span>{stopping ? tm.stopping : tm.stop}</span>
            </button>
          )}
          {m.can_stop && !isOwnAccount && (
            <span className="machine-readonly" title={tm.readOnlyHint}>
              <Lock size={11} aria-hidden="true" />
              {tm.readOnly}
            </span>
          )}
        </div>
      </div>

      {m.endpoint && <code className="machine-endpoint">{m.endpoint}</code>}

      {insight && (insight.rate_per_hour != null || insight.cost_cu != null) && (
        <div className="machine-cost" data-testid={`machine-cost-${m.id}`}>
          {insight.rate_per_hour != null && (
            <span>
              {insight.rate_estimated ? '≈' : ''}
              {fmtNum(insight.rate_per_hour, 2, t.locale)} CU{t.machines.perHour}
              {insight.rate_estimated ? ` (${tm.estimatedRate})` : ''}
            </span>
          )}
          {insight.cost_cu != null && <span>{fmtNum(insight.cost_cu, 2, t.locale)} CU</span>}
          {insight.idle_cost_cu != null && insight.idle_cost_cu > 0 && (
            <span>
              {tm.idleCost}: {fmtNum(insight.idle_cost_cu, 2, t.locale)} CU
            </span>
          )}
        </div>
      )}

      {hasReading && load ? (
        <>
          <div className={`machine-meters${stale ? ' is-stale' : ''}`}>
            <Meter
              label={tm.gpuUtil}
              icon={<Activity size={11} />}
              value={gpu?.util_pct ?? null}
              text={gpu?.util_pct != null ? `${Math.round(gpu.util_pct)}%` : '—'}
            />
            <Meter
              label={tm.vram}
              icon={<Gauge size={11} />}
              value={vramPct}
              text={
                gpu?.mem_total_mb
                  ? `${fmtNum((gpu.mem_used_mb ?? 0) / 1024, 1, t.locale)} / ${fmtNum(gpu.mem_total_mb / 1024, 1, t.locale)} GB`
                  : '—'
              }
            />
            <Meter
              label={tm.cpu}
              icon={<Cpu size={11} />}
              value={load.cpu_pct}
              text={
                load.cpu_pct != null
                  ? `${Math.round(load.cpu_pct)}%${load.cpu_cores ? ` · ${load.cpu_cores}c` : ''}`
                  : '—'
              }
            />
            <Meter
              label={tm.ram}
              icon={<MemoryStick size={11} />}
              value={ramPct}
              text={
                load.ram_total_gb
                  ? `${fmtNum(load.ram_used_gb, 1, t.locale)} / ${fmtNum(load.ram_total_gb, 1, t.locale)} GB`
                  : '—'
              }
            />
            <Meter
              label={tm.disk}
              icon={<HardDrive size={11} />}
              value={diskPct}
              text={
                load.disk_total_gb
                  ? `${fmtNum(load.disk_used_gb, 0, t.locale)} / ${fmtNum(load.disk_total_gb, 0, t.locale)} GB`
                  : '—'
              }
            />
          </div>
          <div className="machine-foot">
            {gpu?.name && <span>{gpu.name}</span>}
            {gpu?.temp_c != null && (
              <span>
                <Thermometer size={11} /> {Math.round(gpu.temp_c)}°C
              </span>
            )}
            {gpu?.power_w != null && (
              <span>
                <Zap size={11} /> {Math.round(gpu.power_w)} W
              </span>
            )}
            {load.load_avg_1m != null && (
              <span>
                {tm.loadAvg}: {fmtNum(load.load_avg_1m, 2, t.locale)}
              </span>
            )}
            <span className="machine-foot-time">
              {load.error && !probing ? (
                <span className="machine-load-warn" title={formatStatusMessage(load.error, t)}>
                  <AlertTriangle size={11} /> {tm.loadError}
                </span>
              ) : null}
              {probing && liveLoad ? (
                <span className="machine-updating">
                  <span className="pulse-dot" /> {tm.loadUpdating}
                </span>
              ) : (
                <span className={stale ? 'machine-stale' : undefined}>
                  {stale ? `${tm.loadStale} · ` : ''}
                  {tm.sampled} {fmtTime(load.sampled_at, language)}
                </span>
              )}
            </span>
          </div>
        </>
      ) : !sampled ? (
        <div className="machine-load-note">{tm.notSampled}</div>
      ) : !liveLoad ? (
        <div className="machine-load-note">{tm.loadOff}</div>
      ) : load?.error && !probing ? (
        <div className="machine-load-error" role="alert">
          <div className="machine-load-error-text">
            <AlertTriangle size={13} />
            <span>
              <strong>{tm.loadError}</strong>
              <span className="machine-load-error-detail" title={formatStatusMessage(load.error, t)}>
                {formatStatusMessage(load.error, t)}
              </span>
            </span>
          </div>
          <button type="button" className="btn btn-sm" onClick={onRetryLoad}>
            <RefreshCw size={12} />
            <span>{tm.retry}</span>
          </button>
        </div>
      ) : (
        <div className="machine-load-loading" role="status" aria-live="polite">
          <MeterSkeletons t={t} />
          <div className="machine-load-caption">
            <Loader2 size={12} className="spin" />
            <span>
              {tm.loadPending}
              {probing && elapsed > 0 ? ` · ${elapsed} ${tm.secondsShort}` : ''}
            </span>
          </div>
        </div>
      )}
      {stopping && (
        <div className="machine-stopping-overlay" role="status">
          <Loader2 size={16} className="spin" />
          <span>{tm.stopping}</span>
        </div>
      )}
    </div>
  );
};

// ---------- charts ----------
const CHART_H = 190;
const PAD = { l: 44, r: 12, t: 10, b: 24 };

function niceStep(raw: number): number {
  if (!(raw > 0)) return 1;
  const pow = Math.pow(10, Math.floor(Math.log10(raw)));
  const n = raw / pow;
  return (n <= 1 ? 1 : n <= 2 ? 2 : n <= 2.5 ? 2.5 : n <= 5 ? 5 : 10) * pow;
}

/** Round axis domain + ticks covering [min, max] with ~4 intervals. */
function niceScale(min: number, max: number, floorAtZero = false): { lo: number; hi: number; ticks: number[] } {
  const span = max - min || Math.max(1, Math.abs(max) * 0.1);
  const step = niceStep(span / 4);
  let lo = Math.floor(min / step) * step;
  if (floorAtZero) lo = Math.max(0, lo);
  const hi = Math.max(lo + step, Math.ceil(max / step) * step);
  const out: number[] = [];
  for (let v = lo; v <= hi + step / 2; v += step) out.push(Number(v.toFixed(6)));
  return { lo, hi, ticks: out };
}

function evenTimeTicks(x0: number, x1: number, count = 4): number[] {
  return Array.from({ length: count + 1 }, (_, i) => x0 + ((x1 - x0) * i) / count);
}

function fmtTick(v: number, loc: string): string {
  return Math.abs(v) >= 100 || Number.isInteger(v) ? String(Math.round(v)) : formatNumber(v, loc, 1);
}

/** Tracks the rendered width so SVG units equal CSS pixels (text never scales). */
function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T | null>(null);
  const [w, setW] = useState(640);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => setW(Math.max(280, Math.round(el.clientWidth || 640)));
    update();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

const BalanceChart: React.FC<{
  samples: UsageSample[];
  from: string;
  to: string;
  language: LanguageCode;
  t: Translations;
}> = ({ samples, from, to, language, t }) => {
  const [hover, setHover] = useState<number | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [wrapRef, CHART_W] = useWidth<HTMLDivElement>();
  const pts = samples.filter((s) => s.balance_cu != null);
  const x0 = Date.parse(from);
  const x1 = Date.parse(to);
  const vals = pts.map((p) => p.balance_cu as number);
  const yScale = niceScale(Math.min(...vals), Math.max(...vals), true);
  const yMin = yScale.lo;
  const yMax = yScale.hi;
  const iw = CHART_W - PAD.l - PAD.r;
  const ih = CHART_H - PAD.t - PAD.b;
  const sx = (ts: number) => PAD.l + ((ts - x0) / Math.max(1, x1 - x0)) * iw;
  const sy = (v: number) => PAD.t + ih - ((v - yMin) / Math.max(1e-9, yMax - yMin)) * ih;
  const coords = pts.map((p) => [sx(Date.parse(p.ts)), sy(p.balance_cu as number)] as const);
  const line = coords.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)},${y.toFixed(1)}`).join('');
  const area =
    coords.length > 1
      ? `${line}L${coords[coords.length - 1][0].toFixed(1)},${PAD.t + ih}L${coords[0][0].toFixed(1)},${PAD.t + ih}Z`
      : '';

  const onMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const svg = svgRef.current;
    if (!svg || coords.length === 0) return;
    const rect = svg.getBoundingClientRect();
    const x = ((e.clientX - rect.left) / rect.width) * CHART_W;
    let best = 0;
    for (let i = 1; i < coords.length; i++) {
      if (Math.abs(coords[i][0] - x) < Math.abs(coords[best][0] - x)) best = i;
    }
    setHover(best);
  };

  const hp = hover != null ? pts[hover] : null;
  const hc = hover != null ? coords[hover] : null;
  const xTicks = evenTimeTicks(x0, x1, CHART_W < 480 ? 2 : 4);

  return (
    <div className="chart-wrap" ref={wrapRef}>
      <svg
        ref={svgRef}
        viewBox={`0 0 ${CHART_W} ${CHART_H}`}
        className="chart-svg"
        role="img"
        aria-label={t.machines.balanceChart}
        onPointerMove={onMove}
        onPointerLeave={() => setHover(null)}
      >
        {yScale.ticks.map((v) => (
          <g key={v}>
            <line x1={PAD.l} x2={CHART_W - PAD.r} y1={sy(v)} y2={sy(v)} className="chart-grid" />
            <text x={PAD.l - 6} y={sy(v) + 3} className="chart-axis" textAnchor="end">
              {fmtTick(v, t.locale)}
            </text>
          </g>
        ))}
        {xTicks.map((ts) => (
          <text
            key={ts}
            x={sx(ts)}
            y={CHART_H - 6}
            className="chart-axis"
            textAnchor={ts === x0 ? 'start' : ts === x1 ? 'end' : 'middle'}
          >
            {fmtTime(new Date(ts).toISOString(), language, x1 - x0 > 26 * 3600_000)}
          </text>
        ))}
        {area && <path d={area} fill={SERIES_COLOR} opacity={0.12} />}
        <path d={line} fill="none" stroke={SERIES_COLOR} strokeWidth={2} strokeLinejoin="round" />
        {coords.length === 1 && <circle cx={coords[0][0]} cy={coords[0][1]} r={4} fill={SERIES_COLOR} />}
        {hc && (
          <>
            <line x1={hc[0]} x2={hc[0]} y1={PAD.t} y2={PAD.t + ih} className="chart-crosshair" />
            <circle cx={hc[0]} cy={hc[1]} r={4.5} fill={SERIES_COLOR} stroke="var(--bg-surface)" strokeWidth={2} />
          </>
        )}
      </svg>
      {hp && hc && (
        <div
          className="chart-tooltip"
          style={{ left: `${(hc[0] / CHART_W) * 100}%` }}
          role="status"
        >
          <strong>{fmtNum(hp.balance_cu, 2, t.locale)} CU</strong>
          <span>{fmtTime(hp.ts, language, true)}</span>
          <span>
            {t.machines.rateNow}: {fmtNum(hp.rate_per_hour, 2, t.locale)}
            {t.machines.perHour} · {fmtVmCount(hp.active_assignments, t)}
          </span>
        </div>
      )}
    </div>
  );
};

const SpendChart: React.FC<{
  buckets: SpendBucket[];
  range: UsageHistoryRange;
  language: LanguageCode;
  t: Translations;
}> = ({ buckets, range, language, t }) => {
  const [hover, setHover] = useState<number | null>(null);
  const [wrapRef, CHART_W] = useWidth<HTMLDivElement>();
  const yScale = niceScale(0, Math.max(0.1, ...buckets.map((b) => b.spent_cu)), true);
  const yMax = yScale.hi;
  const iw = CHART_W - PAD.l - PAD.r;
  const ih = CHART_H - PAD.t - PAD.b;
  const slot = iw / Math.max(1, buckets.length);
  const bw = Math.max(2, slot - 2);
  const sy = (v: number) => PAD.t + ih - (v / yMax) * ih;
  const withDate = range !== '24h';
  const labelEvery = Math.ceil(buckets.length / Math.max(2, Math.floor(CHART_W / 110)));
  const hb = hover != null ? buckets[hover] : null;

  return (
    <div className="chart-wrap" ref={wrapRef}>
      <svg
        viewBox={`0 0 ${CHART_W} ${CHART_H}`}
        className="chart-svg"
        role="img"
        aria-label={t.machines.spendChart}
        onPointerLeave={() => setHover(null)}
      >
        {yScale.ticks.map((v) => (
          <g key={v}>
            <line x1={PAD.l} x2={CHART_W - PAD.r} y1={sy(v)} y2={sy(v)} className="chart-grid" />
            <text x={PAD.l - 6} y={sy(v) + 3} className="chart-axis" textAnchor="end">
              {fmtTick(v, t.locale)}
            </text>
          </g>
        ))}
        {buckets.map((b, i) => {
          const x = PAD.l + i * slot + 1;
          const h = Math.max(0, ih - (sy(b.spent_cu) - PAD.t));
          const r = Math.min(4, bw / 2, h);
          const y = PAD.t + ih - h;
          return (
            <g key={b.start}>
              {/* hit target: the full column, larger than the bar */}
              <rect
                x={PAD.l + i * slot}
                y={PAD.t}
                width={slot}
                height={ih}
                fill="transparent"
                tabIndex={0}
                onPointerEnter={() => setHover(i)}
                onFocus={() => setHover(i)}
                onBlur={() => setHover(null)}
              />
              {h > 0 && (
                <path
                  pointerEvents="none"
                  d={`M${x},${y + h}V${y + r}Q${x},${y} ${x + r},${y}H${x + bw - r}Q${x + bw},${y} ${x + bw},${y + r}V${y + h}Z`}
                  fill={SERIES_COLOR}
                  opacity={hover == null || hover === i ? 1 : 0.55}
                />
              )}
              {i % labelEvery === 0 && (
                <text x={x + bw / 2} y={CHART_H - 6} className="chart-axis" textAnchor="middle">
                  {fmtTime(b.start, language, withDate)}
                </text>
              )}
            </g>
          );
        })}
        <line x1={PAD.l} x2={CHART_W - PAD.r} y1={PAD.t + ih} y2={PAD.t + ih} className="chart-baseline" />
      </svg>
      {hb && hover != null && (
        <div
          className="chart-tooltip"
          style={{ left: `${((PAD.l + (hover + 0.5) * slot) / CHART_W) * 100}%` }}
          role="status"
        >
          <strong>{fmtNum(hb.spent_cu, 2, t.locale)} CU</strong>
          <span>
            {fmtTime(hb.start, language, withDate)} – {fmtTime(hb.end, language, false)}
          </span>
          {hb.peak_rate_per_hour != null && (
            <span>
              {t.machines.peakRate}: {fmtNum(hb.peak_rate_per_hour, 2, t.locale)}
              {t.machines.perHour} · {fmtVmCount(hb.max_assignments, t)}
            </span>
          )}
          {hb.topup_cu > 0 && (
            <span>
              {t.machines.topups}: +{fmtNum(hb.topup_cu, 2, t.locale)} CU
            </span>
          )}
        </div>
      )}
    </div>
  );
};

const StatTile: React.FC<{ label: string; value: string; sub?: string }> = ({ label, value, sub }) => (
  <div className="stat-tile">
    <span className="stat-tile-label">{label}</span>
    <span className="stat-tile-value">{value}</span>
    {sub && <span className="stat-tile-sub">{sub}</span>}
  </div>
);

// ---------- page ----------
export const MachinesPage: React.FC<MachinesPageProps> = ({
  t,
  language,
  onToast,
  activeAccountId,
}) => {
  const tm = t.machines;
  const [snap, setSnap] = useState<MachinesSnapshot | null>(null);
  const [loadingList, setLoadingList] = useState(false);
  // Kept as the original Error so a backend error code survives until it is formatted.
  const [listError, setListError] = useState<string | Error | null>(null);
  const [liveLoad, setLiveLoad] = useState(true);
  const [stoppingKeys, setStoppingKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [accountFilter, setAccountFilter] = useState<string>(ALL_ACCOUNTS);
  const [confirm, setConfirm] = useState<MachineInfo | null>(null);
  const [requestBusy, setRequestBusy] = useState(false);
  const [range, setRange] = useState<UsageHistoryRange>('24h');
  const [history, setHistory] = useState<UsageHistoryReport | null>(null);
  const [machineInsights, setMachineInsights] = useState<Record<string, MachineInsight>>({});
  const [showTable, setShowTable] = useState(false);
  const probingRef = useRef(false);
  const lastProbeAtRef = useRef(0);
  const historyEpochRef = useRef(0);
  const listEpochRef = useRef(0);
  // Bumped when a stop completes (its reply is the authoritative post-stop list), so
  // list/probe responses that were requested before it cannot resurrect stopped machines.
  const snapEpochRef = useRef(0);
  const [probeStartedAt, setProbeStartedAt] = useState<number | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);
  const activeAccountIdRef = useRef(activeAccountId);
  const effectiveActiveAccountId =
    activeAccountId !== undefined ? activeAccountId : snap?.account_id ?? null;

  const refreshList = useCallback(async () => {
    const epoch = ++listEpochRef.current;
    const snapEpoch = snapEpochRef.current;
    setLoadingList(true);
    try {
      const s = await listMachines(true);
      if (epoch !== listEpochRef.current || snapEpoch !== snapEpochRef.current) return;
      setSnap(s);
      setListError(s.error);
    } catch (e) {
      if (epoch !== listEpochRef.current) return;
      setListError(e instanceof Error ? e : String(e));
    } finally {
      if (epoch === listEpochRef.current) {
        setLoadingList(false);
      }
    }
  }, []);

  const refreshLoad = useCallback(async () => {
    if (probingRef.current || !pageActive()) return;
    probingRef.current = true;
    lastProbeAtRef.current = Date.now();
    setProbeStartedAt(Date.now());
    const snapEpoch = snapEpochRef.current;
    try {
      const s = await probeMachineLoad();
      if (snapEpoch === snapEpochRef.current) {
        setSnap(s);
      } else {
        // The machine list changed while probing: keep the newer list, only take the readings.
        const loads = new Map(s.machines.map((m) => [machineKey(m), m.load] as const));
        setSnap((prev) =>
          prev
            ? {
                ...prev,
                machines: prev.machines.map((m) => {
                  const key = machineKey(m);
                  return loads.has(key) ? { ...m, load: loads.get(key) ?? m.load } : m;
                }),
              }
            : prev
        );
      }
    } catch (e) {
      setListError(e instanceof Error ? e : String(e));
    } finally {
      probingRef.current = false;
      setProbeStartedAt(null);
    }
  }, []);

  const refreshHistory = useCallback(async () => {
    const epoch = ++historyEpochRef.current;
    setHistoryLoading(true);
    try {
      const next = await getUsageHistory(range);
      if (epoch !== historyEpochRef.current) return;
      setHistory(next);
    } catch {
      /* history is best-effort */
    } finally {
      if (epoch === historyEpochRef.current) {
        setHistoryLoading(false);
      }
    }
  }, [range]);

  useEffect(() => {
    void refreshList();
    const id = setInterval(() => void refreshList(), LIST_INTERVAL_MS);
    return () => clearInterval(id);
  }, [refreshList]);

  // Account switch: the prop is the immediate source of truth; re-read the snapshot and
  // account-scoped history right away instead of waiting for the polling interval.
  useEffect(() => {
    if (activeAccountId === undefined) return;
    if (activeAccountIdRef.current === activeAccountId) return;
    activeAccountIdRef.current = activeAccountId;
    setConfirm(null);
    void refreshList();
  }, [activeAccountId, refreshList]);

  const accounts = useMemo(() => snap?.accounts ?? [], [snap?.accounts]);
  const hasAccountFilter = accounts.length > 1;
  const effectiveFilter =
    accountFilter !== ALL_ACCOUNTS && accounts.some((a) => a.id === accountFilter)
      ? accountFilter
      : ALL_ACCOUNTS;
  const visibleMachines = useMemo(
    () =>
      effectiveFilter === ALL_ACCOUNTS
        ? snap?.machines ?? []
        : (snap?.machines ?? []).filter((m) => m.account_id === effectiveFilter),
    [snap?.machines, effectiveFilter]
  );
  const machineCount = visibleMachines.length;
  const sampledCount = visibleMachines.filter(isSampled).length;
  useEffect(() => {
    if (!liveLoad || sampledCount === 0) return;
    void refreshLoad();
    const id = setInterval(() => void refreshLoad(), LOAD_INTERVAL_MS);
    // Catch up when the user returns, but never faster than the interval.
    const onReturn = () => {
      if (Date.now() - lastProbeAtRef.current >= LOAD_INTERVAL_MS) void refreshLoad();
    };
    window.addEventListener('focus', onReturn);
    document.addEventListener('visibilitychange', onReturn);
    return () => {
      clearInterval(id);
      window.removeEventListener('focus', onReturn);
      document.removeEventListener('visibilitychange', onReturn);
    };
  }, [liveLoad, sampledCount, refreshLoad]);

  useEffect(() => {
    void refreshHistory();
    const id = setInterval(() => void refreshHistory(), HISTORY_INTERVAL_MS);
    return () => clearInterval(id);
  }, [refreshHistory, effectiveActiveAccountId]);

  // Per-machine cost estimates (MON-2) follow the list and a 30 s refresh.
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      getInsights()
        .then((data) => {
          if (!cancelled) setMachineInsights(data.machines ?? {});
        })
        .catch(() => {
          /* cost figures are optional; the list still works without them */
        });
    };
    load();
    const id = setInterval(load, 30_000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, [snap?.fetched_at]);

  // Live updates pushed by the backend (watchdog, probes).
  useEffect(() => {
    let dispose: (() => void) | undefined;
    let cancelled = false;
    void subscribeToBackendEvents({
      // Not an epoch bump: the backend emits this from inside list/probe before replying, so
      // treating it as "newer than in-flight requests" would drop every list response.
      onMachinesUpdated: (machines) =>
        setSnap((prev) => (prev ? { ...prev, machines, fetched_at: new Date().toISOString() } : prev)),
      onUsageUpdated: (usage) =>
        setSnap((prev) => {
          if (!prev) return prev;
          // Usage pushes cover every account (background refresh); only show the listed account's.
          if (usage.account_id && prev.account_id && usage.account_id !== prev.account_id) {
            return prev;
          }
          return { ...prev, usage };
        }),
    }).then((fn) => {
      if (cancelled) fn();
      else dispose = fn;
    });
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, []);

  const doStop = async (m: MachineInfo) => {
    setConfirm(null);
    const key = machineKey(m);
    if (stoppingKeys.has(key)) return;
    setStoppingKeys((prev) => new Set(prev).add(key));
    try {
      const s = await stopMachine(m.id, m.account_id);
      snapEpochRef.current += 1;
      setSnap(s);
      onToast?.(`${m.name ?? m.endpoint ?? m.id}: ${tm.stop} ✓`);
      void refreshHistory();
    } catch (e) {
      onToast?.(formatUserError(e, t), 'error');
    } finally {
      setStoppingKeys((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  // While a machine request is searching, follow its progress from the backend's cached
  // snapshot (no `colab` call); a finished search also brings the new machine into the list.
  const requestStatus = snap?.request?.status ?? null;
  useEffect(() => {
    if (requestStatus !== 'searching') return;
    const id = setInterval(() => {
      const snapEpoch = snapEpochRef.current;
      listMachines(false)
        .then((s) => {
          if (snapEpoch !== snapEpochRef.current) return;
          setSnap((prev) => (prev ? { ...prev, request: s.request, machines: s.machines } : s));
          if (s.request?.status !== 'searching') void refreshList();
        })
        .catch(() => {
          /* the next tick retries */
        });
    }, 2000);
    return () => clearInterval(id);
  }, [requestStatus, refreshList]);

  const runRequestAction = async (action: () => Promise<MachinesSnapshot>) => {
    setRequestBusy(true);
    try {
      const s = await action();
      snapEpochRef.current += 1;
      setSnap(s);
    } catch (e) {
      onToast?.(formatUserError(e, t), 'error');
    } finally {
      setRequestBusy(false);
    }
  };

  const usage = snap?.usage;
  const hasChart = (history?.samples.filter((s) => s.balance_cu != null).length ?? 0) >= 2;
  const balance = usage?.balance_cu ?? history?.current_balance_cu ?? null;
  const rate = usage?.usage_rate_per_hour ?? history?.current_rate_per_hour ?? null;
  const hoursLeft = balance != null && rate && rate > 0 ? balance / rate : null;

  const tableRows = useMemo(
    () => (history ? [...history.buckets].reverse().filter((b) => b.spent_cu > 0 || b.topup_cu > 0) : []),
    [history]
  );

  const filterOptions = useMemo(() => {
    const options = [
      {
        value: ALL_ACCOUNTS,
        label: tm.allAccounts,
        badge: String(snap?.machines.length ?? 0),
      },
      ...accounts.map((a) => {
        const isActive = a.is_active || a.id === effectiveActiveAccountId;
        const name = accountDisplayName(a);
        return {
          value: a.id,
          label: isActive ? `${name} · ${tm.activeAccountTag}` : name,
          badge: String(
            (snap?.machines ?? []).filter((m) => m.account_id === a.id).length
          ),
        };
      }),
    ];
    return options;
  }, [accounts, snap?.machines, tm.activeAccountTag, tm.allAccounts, effectiveActiveAccountId]);
  const accountLabelFor = (accountId: string | null): string | null => {
    if (!accountId) return null;
    const account = accounts.find((a) => a.id === accountId);
    return account ? account.label.trim() || account.email : accountId;
  };

  return (
    <div className="machines-page" data-testid="machines-page">
      <div className="section-header machines-header">
        <div>
          <h2>{tm.title}</h2>
          <p className="section-sub">{tm.subtitle}</p>
        </div>
        <div className="machines-toolbar">
          {hasAccountFilter && (
            <DarkSelect
              value={effectiveFilter}
              options={filterOptions}
              onChange={setAccountFilter}
              ariaLabel={tm.accountFilter}
              style={{ width: 210 }}
            />
          )}
          <label className="machines-toggle" title={tm.liveLoadHint}>
            <input
              type="checkbox"
              checked={liveLoad}
              onChange={(e) => setLiveLoad(e.target.checked)}
            />
            <Activity size={13} />
            <span>{tm.liveLoad}</span>
          </label>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              void refreshList();
              if (liveLoad) void refreshLoad();
            }}
            disabled={loadingList}
          >
            <RefreshCw size={13} className={loadingList ? 'spin' : ''} />
            <span>{tm.refresh}</span>
          </button>
        </div>
      </div>

      <section className="card machines-list-card">
        <div className="machines-list-head">
          <span className="router-card-title">
            <Server size={15} />
            {snap ? (
              <span>
                {(machineCount === 1 ? tm.countOne : tm.countMany).replace(
                  '{count}',
                  String(machineCount)
                )}
              </span>
            ) : (
              <span className="skeleton skeleton-text" style={{ width: 46, height: 11 }} />
            )}
          </span>
          <span className="machines-updated" aria-live="polite">
            {loadingList ? (
              <span className="machine-updating">
                <span className="pulse-dot" /> {tm.updating}
              </span>
            ) : (
              <>
                {tm.lastUpdated}: {fmtTime(snap?.fetched_at, language)}
              </>
            )}
          </span>
        </div>
        <MachineRequestPanel
          request={snap?.request ?? null}
          eligibleGpus={parseEligibleGpus(snap?.usage.raw_output)}
          t={t}
          language={language}
          busy={requestBusy || !snap}
          onRequest={(gpu, highMem, retryGpus) =>
            void runRequestAction(() => requestMachine(gpu, highMem, retryGpus))
          }
          onCancel={() => void runRequestAction(cancelMachineRequest)}
        />
        {listError && (
          <div className="machines-error" role="alert" data-testid="machines-list-error">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>
              {tm.listError}: {formatUserError(listError, t)}
              <span className="machines-error-hint">{tm.listErrorHint}</span>
            </span>
          </div>
        )}
        {snap && machineCount === 0 && !listError && (
          <div className="machines-empty">
            {effectiveFilter === ALL_ACCOUNTS ? tm.empty : tm.noMachinesInAccount}
          </div>
        )}
        {!snap && !listError && (
          <>
            <p className="machines-loading-hint">{tm.loadingHint}</p>
            <div className="machines-grid" role="status" aria-label={tm.updating}>
              <MachineCardSkeleton />
              <MachineCardSkeleton />
            </div>
          </>
        )}
        <div className="machines-grid">
          {visibleMachines.map((m) => (
            <MachineCard
              key={machineKey(m)}
              m={m}
              t={t}
              language={language}
              liveLoad={liveLoad}
              stopping={stoppingKeys.has(machineKey(m))}
              isOwnAccount={sameAccount(m.account_id, effectiveActiveAccountId)}
              showAccountBadge={effectiveFilter === ALL_ACCOUNTS && accounts.length > 1}
              accountLabel={accountLabelFor(m.account_id)}
              probeStartedAt={liveLoad ? probeStartedAt : null}
              insight={machineInsights[m.id] ?? null}
              onStop={setConfirm}
              onRetryLoad={() => void refreshLoad()}
            />
          ))}
        </div>
      </section>

      <section className="card credit-card">
        <div className="credit-head">
          <span className="router-card-title">
            <Gauge size={15} />
            <span>{tm.creditTitle}</span>
          </span>
          <div className="credit-head-right">
          {historyLoading && history && (
            <span className="machine-updating" aria-live="polite">
              <span className="pulse-dot" /> {tm.updating}
            </span>
          )}
          <div className="range-picker" role="tablist" aria-label="range">
            {(['24h', '7d', '30d'] as UsageHistoryRange[]).map((r) => (
              <button
                key={r}
                type="button"
                role="tab"
                aria-selected={range === r}
                className={`range-btn ${range === r ? 'active' : ''}`}
                onClick={() => setRange(r)}
              >
                {tm.range[r]}
              </button>
            ))}
          </div>
          </div>
        </div>

        {!history ? (
          historyLoading || !snap ? (
            <CreditSkeleton />
          ) : (
            <div className="machines-empty">{tm.noHistory}</div>
          )
        ) : (
        <div className={`credit-body${historyLoading && history.range !== range ? ' is-switching' : ''}`} aria-busy={historyLoading}>
        <div className="stat-tiles">
          <StatTile label={tm.balance} value={`${fmtNum(balance, 2, t.locale)} CU`} />
          <StatTile
            label={tm.rateNow}
            value={`${fmtNum(rate, 2, t.locale)}${tm.perHour}`}
            sub={fmtVmCount(usage?.active_assignments ?? 0, t)}
          />
          <StatTile
            label={tm.spentInRange}
            value={`${fmtNum(history?.total_spent_cu, 2, t.locale)} CU`}
            sub={
              history?.avg_spent_per_hour != null
                ? `${tm.avgRate}: ${fmtNum(history.avg_spent_per_hour, 2, t.locale)}${tm.perHour}`
                : undefined
            }
          />
          <StatTile
            label={tm.timeLeft}
            value={hoursLeft != null ? fmtHours(hoursLeft, t) : '—'}
            sub={
              history?.peak_rate_per_hour != null
                ? `${tm.peakRate}: ${fmtNum(history.peak_rate_per_hour, 2, t.locale)}${tm.perHour}`
                : undefined
            }
          />
        </div>

        {history && hasChart ? (
          <>
            <div className="chart-block">
              <div className="chart-title">{tm.balanceChart}</div>
              <BalanceChart
                samples={history.samples}
                from={history.from}
                to={history.to}
                language={language}
                t={t}
              />
            </div>
            <div className="chart-block">
              <div className="chart-title">{tm.spendChart}</div>
              <SpendChart buckets={history.buckets} range={range} language={language} t={t} />
            </div>
          </>
        ) : (
          <div className="machines-empty">{tm.noHistory}</div>
        )}
        </div>
        )}

        <div className="credit-foot">
          <span>
            {tm.trackingSince}: {fmtTime(history?.tracking_since, language, true)}
            {history && history.total_topup_cu > 0
              ? ` · ${tm.topups}: +${fmtNum(history.total_topup_cu, 2, t.locale)} CU`
              : ''}
          </span>
          {history && hasChart && (
            <button type="button" className="btn btn-sm btn-ghost" onClick={() => setShowTable((v) => !v)}>
              <Table2 size={13} />
              <span>{showTable ? tm.hideTable : tm.showTable}</span>
            </button>
          )}
        </div>

        {showTable && history && (
          <div className="credit-table-wrap">
            <table className="credit-table">
              <thead>
                <tr>
                  <th>{tm.colTime}</th>
                  <th>{tm.colSpent}</th>
                  <th>{tm.colTopup}</th>
                  <th>{tm.colPeak}</th>
                  <th>{tm.colMachines}</th>
                </tr>
              </thead>
              <tbody>
                {tableRows.map((b) => (
                  <tr key={b.start}>
                    <td>
                      {fmtTime(b.start, language, true)} – {fmtTime(b.end, language)}
                    </td>
                    <td>{fmtNum(b.spent_cu, 2, t.locale)}</td>
                    <td>{b.topup_cu > 0 ? `+${fmtNum(b.topup_cu, 2, t.locale)}` : '—'}</td>
                    <td>{b.peak_rate_per_hour != null ? `${fmtNum(b.peak_rate_per_hour, 2, t.locale)}${tm.perHour}` : '—'}</td>
                    <td>{b.max_assignments}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {confirm && (
        <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label={tm.confirmTitle}>
          <div className="modal-card machines-confirm">
            <div className="modal-header">
              <h3 className="machines-confirm-title">
                <AlertTriangle size={16} /> {tm.confirmTitle}
              </h3>
            </div>
            <div className="modal-body">
              <p>
                <strong>
                  {confirm.name ?? tm.unnamed} ({confirm.hardware ?? '?'})
                </strong>{' '}
                {tm.confirmBody}
              </p>
              {confirm.origin !== 'dashboard' && <p className="modal-warn">{tm.confirmExternal}</p>}
            </div>
            <div className="modal-footer machines-confirm-actions">
              <button type="button" className="btn btn-sm" onClick={() => setConfirm(null)}>
                {tm.cancel}
              </button>
              <button type="button" className="btn btn-sm btn-danger" onClick={() => void doStop(confirm)}>
                {tm.confirmYes}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
