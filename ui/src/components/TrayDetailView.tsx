import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  Cpu,
  ExternalLink,
  Gauge,
  HardDrive,
  Loader2,
  MemoryStick,
  RefreshCw,
  Server,
  Square,
  Thermometer,
  Zap,
} from 'lucide-react';
import type {
  DashboardState,
  LanguageCode,
  MachineInfo,
  MachinesSnapshot,
  ServiceId,
  ServiceRuntimeState,
  VmResources,
} from '../types/api';
import { SERVICE_IDS } from '../types/api';
import {
  getDashboardState,
  listMachines,
  openMainDashboard,
  probeMachineLoad,
  stopMachine,
  stopService,
  subscribeToBackendEvents,
} from '../api/tauri';
import { translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import { formatNumber } from '../lib/format';

const REFRESH_INTERVAL_MS = 15_000;
const SERVICE_ORDER: readonly ServiceId[] = SERVICE_IDS;

interface MergedMachineRow {
  key: string;
  machineId: string | null;
  serviceId: ServiceId | null;
  title: string;
  hardware: string | null;
  origin: 'dashboard' | 'cli' | 'external';
  status: string;
  canStop: boolean;
  gpuPct: number | null;
  gpuTempC: number | null;
  vramUsedGb: number | null;
  vramTotalGb: number | null;
  cpuPct: number | null;
  cpuCores: number | null;
  ramUsedGb: number | null;
  ramTotalGb: number | null;
  diskUsedGb: number | null;
  diskTotalGb: number | null;
  hasLiveLoad: boolean;
}

function toGb(gb?: number | null, mb?: number | null): number | null {
  if (gb != null && Number.isFinite(gb) && gb >= 0) return gb;
  if (mb != null && Number.isFinite(mb) && mb >= 0) return mb / 1024;
  return null;
}

function pct(used: number | null, total: number | null): number | null {
  if (used == null || total == null || !(total > 0)) return null;
  return Math.max(0, Math.min(100, (used / total) * 100));
}

function loadLevel(p: number | null): 'low' | 'mid' | 'high' {
  if (p == null) return 'low';
  if (p >= 90) return 'high';
  if (p >= 60) return 'mid';
  return 'low';
}

function fmtGbPair(used: number | null, total: number | null, loc: string): string {
  if (total == null || total <= 0) return '—';
  if (used == null) return `— / ${formatNumber(total, loc, 1)} GB`;
  return `${formatNumber(used, loc, 1)} / ${formatNumber(total, loc, 1)} GB`;
}

function pickServiceResources(rt?: ServiceRuntimeState | null): VmResources | null {
  if (!rt) return null;
  return rt.resources ?? rt.system_resources ?? rt.vm_resources ?? null;
}

const ResourceBar: React.FC<{
  label: string;
  icon: React.ReactNode;
  valuePct: number | null;
  text: string;
}> = ({ label, icon, valuePct, text }) => (
  <div className="tray-meter" title={`${label}: ${text}`}>
    <div className="tray-meter-top">
      <span className="tray-meter-label">
        {icon}
        {label}
      </span>
      <span className="tray-meter-val">{text}</span>
    </div>
    <div className="vm-resource-track">
      <div
        className={`vm-resource-fill machine-fill-${loadLevel(valuePct)}`}
        style={{ width: `${(valuePct ?? 0).toFixed(1)}%` }}
      />
    </div>
  </div>
);

export const TrayDetailView: React.FC = () => {
  const [dashboard, setDashboard] = useState<DashboardState | null>(null);
  const [machinesSnap, setMachinesSnap] = useState<MachinesSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [probing, setProbing] = useState(false);
  const [stoppingKeys, setStoppingKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [stopError, setStopError] = useState<string | null>(null);
  // Row awaiting an inline stop confirmation (at most one at a time).
  const [confirmKey, setConfirmKey] = useState<string | null>(null);
  const stopBtnRefs = useRef(new Map<string, HTMLButtonElement>());
  const probedOnceRef = useRef(false);

  const lang: LanguageCode = dashboard?.config?.language === 'tr' ? 'tr' : 'en';
  const t = translations[lang];

  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);

  const loadAll = useCallback(async (forceRefresh = false) => {
    if (forceRefresh) setRefreshing(true);
    try {
      const [dash, mach] = await Promise.all([
        getDashboardState().catch(() => null),
        listMachines(forceRefresh).catch(() => null),
      ]);
      if (dash) setDashboard(dash);
      if (mach) setMachinesSnap(mach);
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void loadAll(false);
    const timer = window.setInterval(() => {
      void loadAll(false);
    }, REFRESH_INTERVAL_MS);

    let unsub: (() => void) | undefined;
    void subscribeToBackendEvents({
      onServiceStateChanged: () => {
        void loadAll(false);
      },
      onUsageUpdated: () => {
        void loadAll(false);
      },
      onMachinesUpdated: () => {
        void loadAll(false);
      },
      onAccountsUpdated: () => {
        void loadAll(false);
      },
    }).then((fn) => {
      unsub = fn;
    });

    return () => {
      window.clearInterval(timer);
      unsub?.();
    };
  }, [loadAll]);

  // Auto-probe live resource load once machines are loaded without metrics
  useEffect(() => {
    const list = machinesSnap?.machines ?? [];
    if (probedOnceRef.current || list.length === 0) return;
    if (list.every((m) => m.load != null)) return;
    probedOnceRef.current = true;
    setProbing(true);
    void probeMachineLoad()
      .then((snap) => {
        setMachinesSnap(snap);
      })
      .catch(() => {
        // Ignore transient probe errors
      })
      .finally(() => {
        setProbing(false);
      });
  }, [machinesSnap]);

  const rows: MergedMachineRow[] = useMemo(() => {
    const services = dashboard?.services;
    const result: MergedMachineRow[] = [];
    const coveredServices = new Set<ServiceId>();

    const rowsAccountId =
      dashboard?.active_account_id ?? machinesSnap?.account_id ?? null;
    const machines: MachineInfo[] = (machinesSnap?.machines ?? []).filter(
      (m) => (m.account_id ?? null) === (rowsAccountId ?? null)
    );
    for (const m of machines) {
      let rt: ServiceRuntimeState | undefined;
      if (m.service && services) {
        coveredServices.add(m.service);
        rt = services[m.service];
      }
      const svcRes = pickServiceResources(rt);
      const gpu = m.load?.gpus?.[0];
      const title = m.service
        ? t.services[m.service].title
        : m.name?.trim() || t.machines.externalNotebook;
      const hardware =
        gpu?.name ||
        m.hardware ||
        svcRes?.gpu_model ||
        svcRes?.gpu_name ||
        null;

      const vramUsedGb =
        toGb(null, gpu?.mem_used_mb) ?? toGb(svcRes?.vram_used_gb, svcRes?.vram_used_mb);
      const vramTotalGb =
        toGb(null, gpu?.mem_total_mb) ?? toGb(svcRes?.vram_total_gb, svcRes?.vram_total_mb);
      const ramUsedGb =
        m.load?.ram_used_gb ?? toGb(svcRes?.ram_used_gb, svcRes?.ram_used_mb);
      const ramTotalGb =
        m.load?.ram_total_gb ?? toGb(svcRes?.ram_total_gb, svcRes?.ram_total_mb);
      const diskUsedGb = m.load?.disk_used_gb ?? toGb(svcRes?.disk_used_gb, null);
      const diskTotalGb = m.load?.disk_total_gb ?? toGb(svcRes?.disk_total_gb, null);
      const cpuCores = m.load?.cpu_cores ?? svcRes?.cpu_cores ?? null;

      result.push({
        key: m.id,
        machineId: m.id,
        serviceId: m.service ?? null,
        title,
        hardware,
        origin: m.origin,
        status: rt?.status ?? 'running',
        canStop: m.can_stop,
        gpuPct: gpu?.util_pct ?? null,
        gpuTempC: gpu?.temp_c ?? null,
        vramUsedGb,
        vramTotalGb,
        cpuPct: m.load?.cpu_pct ?? null,
        cpuCores,
        ramUsedGb,
        ramTotalGb,
        diskUsedGb,
        diskTotalGb,
        hasLiveLoad: Boolean(m.load || svcRes),
      });
    }

    if (services) {
      for (const sid of SERVICE_ORDER) {
        if (coveredServices.has(sid)) continue;
        const rt = services[sid];
        if (!rt || (rt.status !== 'running' && rt.status !== 'starting' && rt.status !== 'stopping')) {
          continue;
        }
        const svcRes = pickServiceResources(rt);
        result.push({
          key: `svc-${sid}`,
          machineId: null,
          serviceId: sid,
          title: t.services[sid].title,
          hardware: svcRes?.gpu_model || svcRes?.gpu_name || null,
          origin: 'dashboard',
          status: rt.status,
          canStop: true,
          gpuPct: null,
          gpuTempC: null,
          vramUsedGb: toGb(svcRes?.vram_used_gb, svcRes?.vram_used_mb),
          vramTotalGb: toGb(svcRes?.vram_total_gb, svcRes?.vram_total_mb),
          cpuPct: null,
          cpuCores: svcRes?.cpu_cores ?? null,
          ramUsedGb: toGb(svcRes?.ram_used_gb, svcRes?.ram_used_mb),
          ramTotalGb: toGb(svcRes?.ram_total_gb, svcRes?.ram_total_mb),
          diskUsedGb: toGb(svcRes?.disk_used_gb, null),
          diskTotalGb: toGb(svcRes?.disk_total_gb, null),
          hasLiveLoad: Boolean(svcRes),
        });
      }
    }

    return result;
  }, [dashboard, machinesSnap, t]);

  const usage = machinesSnap?.usage ?? dashboard?.usage;
  const activeCount = Math.max(rows.length, usage?.active_assignments ?? 0);
  const activeAccount = dashboard?.accounts?.find((a) => a.is_active) ?? null;

  const handleProbe = async () => {
    setProbing(true);
    try {
      const snap = await probeMachineLoad();
      setMachinesSnap(snap);
    } finally {
      setProbing(false);
    }
  };

  const cancelConfirm = (key: string) => {
    setConfirmKey(null);
    // Return focus to the control that opened the confirmation.
    stopBtnRefs.current.get(key)?.focus();
  };

  const handleStop = async (row: MergedMachineRow) => {
    if (stoppingKeys.has(row.key)) return;
    setConfirmKey(null);
    setStoppingKeys((prev) => new Set(prev).add(row.key));
    setStopError(null);
    try {
      if (row.machineId) {
        await stopMachine(row.machineId);
      } else if (row.serviceId) {
        await stopService(row.serviceId);
      }
      await loadAll(true);
    } catch (err) {
      setStopError(formatUserError(err, t));
    } finally {
      setStoppingKeys((prev) => {
        const next = new Set(prev);
        next.delete(row.key);
        return next;
      });
    }
  };

  const balanceText =
    usage?.balance_cu != null && Number.isFinite(usage.balance_cu)
      ? `${formatNumber(usage.balance_cu, t.locale, 1)} CU`
      : '—';
  const burnText =
    usage?.usage_rate_per_hour != null && usage.usage_rate_per_hour > 0
      ? `-${formatNumber(usage.usage_rate_per_hour, t.locale, 1)} ${t.common.cuPerHour}`
      : t.tray.idle;

  return (
    <div className="tray-detail-shell" data-testid="tray-detail-view">
      <header className="tray-detail-header">
        <div className="tray-detail-brand">
          <img
            src="./app-icon.png"
            alt=""
            className="tray-detail-logo"
            width={24}
            height={24}
          />
          <div className="tray-detail-heading">
            <h1 className="tray-detail-title" title={t.tray.title}>
              {t.tray.title}
            </h1>
            {activeAccount?.email && (
              <div className="tray-detail-sub">{activeAccount.email}</div>
            )}
          </div>
        </div>
        <div className="tray-detail-actions">
          <span
            className={`tray-count-pill ${activeCount > 0 ? 'active' : 'idle'}`}
            data-testid="tray-detail-count"
          >
            <Server size={12} />
            {activeCount}
          </span>
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={() => void loadAll(true)}
            disabled={refreshing}
            title={t.tray.refresh}
            aria-label={t.tray.refresh}
          >
            <RefreshCw size={13} className={refreshing ? 'spin' : ''} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="btn btn-sm btn-primary tray-open-btn"
            onClick={() => void openMainDashboard('machines')}
            aria-label={t.tray.openApp}
            title={t.tray.openApp}
          >
            <ExternalLink size={12} aria-hidden="true" />
            <span className="tray-open-label">{t.tray.openApp}</span>
          </button>
        </div>
      </header>

      <div className="tray-detail-summary">
        <div className="tray-kpi">
          <span className="tray-kpi-label">
            <Zap size={12} />
            {t.tray.balance}
          </span>
          <strong className="tray-kpi-val">{balanceText}</strong>
        </div>
        <div className="tray-kpi">
          <span className="tray-kpi-label">
            <Activity size={12} />
            {t.tray.burnRate}
          </span>
          <strong className="tray-kpi-val">{burnText}</strong>
        </div>
      </div>

      <main className="tray-detail-body">
        {stopError && (
          <div className="service-error-box" role="alert">
            {stopError}
          </div>
        )}
        {loading ? (
          <div className="tray-detail-empty">
            <Loader2 size={18} className="spin" />
            <span>{t.tray.loading}</span>
          </div>
        ) : rows.length === 0 ? (
          <div className="tray-detail-empty">
            <Server size={22} />
            <div>
              <strong>{t.tray.emptyTitle}</strong>
              <p>{t.tray.emptyBody}</p>
            </div>
          </div>
        ) : (
          <div className="tray-machine-list">
            {rows.map((row) => {
              const vramPct = pct(row.vramUsedGb, row.vramTotalGb);
              const ramPct = pct(row.ramUsedGb, row.ramTotalGb);
              const diskPct = pct(row.diskUsedGb, row.diskTotalGb);
              const cpuText =
                row.cpuPct != null
                  ? `${formatNumber(row.cpuPct, t.locale, 0)}%${row.cpuCores ? ` (${row.cpuCores}c)` : ''}`
                  : row.cpuCores != null
                    ? `${row.cpuCores} ${t.services.resources.coresUnit}`
                    : '—';

              return (
                <article key={row.key} className="tray-machine-card">
                  <div className="tray-machine-head">
                    <div className="tray-machine-meta">
                      <span className={`status-badge ${row.status}`}>
                        <span className="status-dot" />
                        {row.title}
                      </span>
                      {row.hardware && (
                        <span className="tray-hw-pill">{row.hardware}</span>
                      )}
                      {row.gpuTempC != null && (
                        <span className="tray-temp-pill">
                          <Thermometer size={11} />
                          {formatNumber(row.gpuTempC, t.locale, 0)}°C
                        </span>
                      )}
                    </div>
                    <div className="tray-machine-btns">
                      {row.machineId && (
                        <button
                          type="button"
                          className="btn btn-xs btn-ghost"
                          disabled={probing}
                          onClick={() => void handleProbe()}
                          aria-label={t.machines.refresh}
                          title={t.machines.refresh}
                        >
                          <RefreshCw
                            size={11}
                            className={probing ? 'spin' : ''}
                          />
                        </button>
                      )}
                      {row.canStop && (
                        <button
                          type="button"
                          className="btn btn-xs btn-danger-soft"
                          disabled={stoppingKeys.has(row.key)}
                          ref={(el) => {
                            if (el) stopBtnRefs.current.set(row.key, el);
                            else stopBtnRefs.current.delete(row.key);
                          }}
                          onClick={() => setConfirmKey(row.key)}
                          aria-label={t.services.stop}
                          title={t.services.stop}
                          aria-expanded={confirmKey === row.key}
                        >
                          <Square size={10} />
                        </button>
                      )}
                    </div>
                  </div>

                  {confirmKey === row.key && (
                    <div
                      className="tray-stop-confirm"
                      role="group"
                      aria-label={t.machines.confirmTitle}
                      data-testid="tray-stop-confirm"
                      onKeyDown={(e) => {
                        if (e.key === 'Escape') {
                          e.stopPropagation();
                          cancelConfirm(row.key);
                        }
                      }}
                    >
                      <span className="tray-stop-confirm-text">
                        <strong>{t.machines.confirmTitle}</strong>
                        {row.origin === 'external' && <> {t.machines.confirmExternal}</>}
                      </span>
                      <span className="tray-stop-confirm-btns">
                        <button
                          type="button"
                          className="btn btn-xs btn-danger"
                          autoFocus
                          onClick={() => void handleStop(row)}
                        >
                          {t.machines.confirmYes}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs btn-ghost"
                          onClick={() => cancelConfirm(row.key)}
                        >
                          {t.machines.cancel}
                        </button>
                      </span>
                    </div>
                  )}

                  {row.hasLiveLoad ? (
                    <div className="tray-meters-grid">
                      <ResourceBar
                        label={t.machines.gpuUtil}
                        icon={<Gauge size={11} />}
                        valuePct={row.gpuPct}
                        text={row.gpuPct != null ? `${formatNumber(row.gpuPct, t.locale, 0)}%` : '—'}
                      />
                      <ResourceBar
                        label={t.machines.vram}
                        icon={<Activity size={11} />}
                        valuePct={vramPct}
                        text={fmtGbPair(row.vramUsedGb, row.vramTotalGb, t.locale)}
                      />
                      <ResourceBar
                        label={t.machines.cpu}
                        icon={<Cpu size={11} />}
                        valuePct={row.cpuPct}
                        text={cpuText}
                      />
                      <ResourceBar
                        label={t.machines.ram}
                        icon={<MemoryStick size={11} />}
                        valuePct={ramPct}
                        text={fmtGbPair(row.ramUsedGb, row.ramTotalGb, t.locale)}
                      />
                      <ResourceBar
                        label={t.machines.disk}
                        icon={<HardDrive size={11} />}
                        valuePct={diskPct}
                        text={fmtGbPair(row.diskUsedGb, row.diskTotalGb, t.locale)}
                      />
                    </div>
                  ) : (
                    <div className="tray-machine-collecting">
                      <Loader2 size={12} className="spin" />
                      <span>{t.services.resources.collecting}</span>
                    </div>
                  )}
                </article>
              );
            })}
          </div>
        )}
      </main>
    </div>
  );
};
