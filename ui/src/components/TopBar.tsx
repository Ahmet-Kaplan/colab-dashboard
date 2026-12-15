import React, { useEffect, useRef, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  BellOff,
  Check,
  ChevronDown,
  Code2,
  Cpu,
  Download,
  Flame,
  HelpCircle,
  ListChecks,
  PowerOff,
  RefreshCw,
  RotateCcw,
  User,
  UserPlus,
} from 'lucide-react';
import type {
  ColabAccountSummary,
  ServiceId,
  ServiceRuntimeState,
  TourSectionId,
  UpdateCheckResult,
  UsageSnapshot,
} from '../types/api';
import { SERVICE_IDS } from '../types/api';
import type { TrayConfirmRequest } from '../api/tauri';
import type { Translations } from '../i18n/translations';
import { TOUR_SECTION_ORDER } from '../tour/tourSteps';
import { useModalFocus } from '../lib/useModalFocus';
import { formatClockTime } from '../lib/datetime';
import { formatGuardrailReason, formatUserError } from '../i18n/errorMessages';
import { useCopyFeedback } from '../lib/useCopyFeedback';
import { CopyIcon } from './CopyIcon';
import { formatNumber } from '../lib/format';

const SERVICE_ORDER: readonly ServiceId[] = SERVICE_IDS;

interface TopBarProps {
  usage: UsageSnapshot;
  usageLoading: boolean;
  activeVms: number;
  services: Record<ServiceId, ServiceRuntimeState>;
  apiBaseUrl: string;
  openaiBaseUrl?: string;
  anthropicBaseUrl?: string;
  completedTourSections: string[];
  accounts?: ColabAccountSummary[];
  activeAccountId?: string | null;
  updateInfo?: UpdateCheckResult | null;
  t: Translations;
  onStopServices: (services: ServiceId[], stopAll: boolean) => Promise<void>;
  onRefreshUsage: () => Promise<void>;
  onSwitchAccount?: (accountId: string) => Promise<void>;
  onSwitchAccountWithStop?: (accountId: string) => Promise<void>;
  onAddAccountShortcut?: () => void;
  onRefreshAllAccountsUsage?: () => Promise<ColabAccountSummary[]>;
  onOpenAccountSettings?: () => void;
  onOpenUpdateSettings?: () => void;
  onOpenSnippets?: () => void;
  onStartTourSection: (section: TourSectionId) => void;
  onResetAllTours: () => Promise<void>;
  /** Turn off every page tour at once (remembered); replay stays available in this menu. */
  onSkipAllTips?: () => void;
  /** Reopen the first-run setup checklist on the dashboard. */
  onOpenOnboarding?: () => void;
  /** Pending destructive tray action routed here for mandatory explicit confirmation. */
  trayConfirmRequest?: TrayConfirmRequest | null;
  onClearTrayConfirm?: () => void;
  onConfirmTrayQuit?: () => Promise<void>;
}

type PendingConfirmState =
  | {
      mode: 'selected' | 'all';
      source: 'topbar';
      ids: ServiceId[];
    }
  | {
      mode: 'quit' | 'all';
      source: 'tray';
      ids: ServiceId[];
    };

export const TopBar: React.FC<TopBarProps> = ({
  usage,
  usageLoading,
  activeVms,
  services,
  apiBaseUrl,
  openaiBaseUrl,
  anthropicBaseUrl,
  completedTourSections,
  accounts = [],
  activeAccountId = null,
  updateInfo = null,
  t,
  onStopServices,
  onRefreshUsage,
  onSwitchAccount,
  onSwitchAccountWithStop,
  onAddAccountShortcut,
  onRefreshAllAccountsUsage,
  onOpenAccountSettings,
  onOpenUpdateSettings,
  onOpenSnippets,
  onStartTourSection,
  onResetAllTours,
  onSkipAllTips,
  onOpenOnboarding,
  trayConfirmRequest = null,
  onClearTrayConfirm,
  onConfirmTrayQuit,
}) => {
  const { copy, statusFor } = useCopyFeedback(1800);
  const guardrailText = usage.guardrail_reason
    ? formatGuardrailReason(usage.guardrail_reason, t)
    : t.topbar.guardrailTriggered;
  const [apiMenuOpen, setApiMenuOpen] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [shutdownMenuOpen, setShutdownMenuOpen] = useState(false);
  const [selectedIds, setSelectedIds] = useState<ServiceId[]>([]);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirmState | null>(null);
  const confirmDialogRef = useRef<HTMLDivElement | null>(null);
  useModalFocus(confirmDialogRef, pendingConfirm !== null);
  const [killing, setKilling] = useState(false);
  const killingRef = useRef(false);
  const [tourMenuOpen, setTourMenuOpen] = useState(false);
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [switchError, setSwitchError] = useState<string | null>(null);
  const [pendingStopSwitchId, setPendingStopSwitchId] = useState<string | null>(null);
  const [refreshingAccounts, setRefreshingAccounts] = useState(false);

  const apiMenuRef = useRef<HTMLDivElement | null>(null);
  const tourMenuRef = useRef<HTMLDivElement | null>(null);
  const accountMenuRef = useRef<HTMLDivElement | null>(null);
  const shutdownMenuRef = useRef<HTMLDivElement | null>(null);

  const activeServiceEntries = SERVICE_ORDER.map((id) => services[id]).filter(
    (s): s is ServiceRuntimeState =>
      Boolean(s) && (s.status === 'running' || s.status === 'starting')
  );
  const activeIds = activeServiceEntries.map((s) => s.service);
  const activeIdsKey = activeIds.join(',');
  const activeIdsRef = useRef<ServiceId[]>(activeIds);
  activeIdsRef.current = activeIds;

  const handledTrayRequest = useRef<TrayConfirmRequest | null>(null);
  useEffect(() => {
    if (!trayConfirmRequest) {
      handledTrayRequest.current = null;
      return;
    }
    if (handledTrayRequest.current === trayConfirmRequest) return;
    if (pendingConfirm?.source !== 'tray' && (killing || pendingConfirm)) return;
    handledTrayRequest.current = trayConfirmRequest;
    if (pendingConfirm) return;
    setShutdownMenuOpen(false);
    setSelectedIds([]);
    setPendingConfirm({
      mode: trayConfirmRequest.action === 'kill_all' ? 'all' : 'quit',
      source: 'tray',
      ids: activeIdsRef.current,
    });
  }, [trayConfirmRequest, killing, pendingConfirm]);

  useEffect(() => {
    const nextActiveIds = activeIdsKey ? (activeIdsKey.split(',') as ServiceId[]) : [];
    const activeSet = new Set(nextActiveIds);
    setSelectedIds((prev) => {
      const next = prev.filter((id) => activeSet.has(id));
      return next.length === prev.length ? prev : next;
    });
    setPendingConfirm((prev) => {
      if (!prev) return null;
      if (prev.mode === 'quit' || prev.mode === 'all') {
        if (nextActiveIds.length === 0 && prev.source === 'topbar') return null;
        const same =
          prev.ids.length === nextActiveIds.length &&
          prev.ids.every((id, idx) => id === nextActiveIds[idx]);
        return same ? prev : { ...prev, ids: nextActiveIds };
      }
      const nextIds = prev.ids.filter((id) => activeSet.has(id));
      if (nextIds.length === 0) return null;
      return nextIds.length === prev.ids.length ? prev : { ...prev, ids: nextIds };
    });
    if (activeSet.size === 0) {
      setShutdownMenuOpen(false);
    }
  }, [activeIdsKey]);

  useEffect(() => {
    if (!apiMenuOpen && !tourMenuOpen && !accountMenuOpen && !shutdownMenuOpen && !pendingConfirm) {
      return;
    }
    const onOutside = (e: MouseEvent) => {
      if (apiMenuOpen && apiMenuRef.current && !apiMenuRef.current.contains(e.target as Node)) {
        setApiMenuOpen(false);
      }
      if (tourMenuOpen && tourMenuRef.current && !tourMenuRef.current.contains(e.target as Node)) {
        setTourMenuOpen(false);
      }
      if (
        accountMenuOpen &&
        accountMenuRef.current &&
        !accountMenuRef.current.contains(e.target as Node)
      ) {
        setAccountMenuOpen(false);
      }
      if (
        shutdownMenuOpen &&
        shutdownMenuRef.current &&
        !shutdownMenuRef.current.contains(e.target as Node)
      ) {
        setShutdownMenuOpen(false);
        setSelectedIds([]);
      }
    };
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setApiMenuOpen(false);
        setTourMenuOpen(false);
        setAccountMenuOpen(false);
        if (shutdownMenuOpen) {
          setShutdownMenuOpen(false);
          setSelectedIds([]);
        }
        if (pendingConfirm && !killingRef.current) {
          const wasTray = pendingConfirm.source === 'tray';
          setPendingConfirm(null);
          setSelectedIds([]);
          if (wasTray) onClearTrayConfirm?.();
        }
      }
    };
    document.addEventListener('mousedown', onOutside);
    document.addEventListener('keydown', onEsc);
    return () => {
      document.removeEventListener('mousedown', onOutside);
      document.removeEventListener('keydown', onEsc);
    };
  }, [apiMenuOpen, tourMenuOpen, accountMenuOpen, shutdownMenuOpen, pendingConfirm, killing, onClearTrayConfirm]);

  const origin = apiBaseUrl.replace(/\/(openai\/v1|v1|anthropic)\/?$/, '');
  const resolvedOpenaiUrl = openaiBaseUrl || `${origin}/openai/v1`;
  const resolvedAnthropicUrl = anthropicBaseUrl || `${origin}/anthropic`;
  const resolvedCompatUrl = `${origin}/v1`;
  const hostPort = origin.replace(/^https?:\/\//, '');

  const handleCopyUrl = (id: 'openai' | 'anthropic' | 'v1', url: string) => copy(url, id);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshUsage();
    } finally {
      setRefreshing(false);
    }
  };

  const toggleShutdownSelection = (sid: ServiceId) => {
    setSelectedIds((prev) =>
      prev.includes(sid) ? prev.filter((id) => id !== sid) : [...prev, sid]
    );
  };

  const dismissConfirm = () => {
    if (killingRef.current) return;
    const wasTray = pendingConfirm?.source === 'tray';
    setPendingConfirm(null);
    setSelectedIds([]);
    if (wasTray) onClearTrayConfirm?.();
  };

  const handleConfirmShutdown = async () => {
    if (killingRef.current || !pendingConfirm) return;
    if (
      pendingConfirm.mode !== 'quit' &&
      pendingConfirm.ids.length === 0 &&
      pendingConfirm.source !== 'tray'
    ) {
      return;
    }
    killingRef.current = true;
    setKilling(true);
    try {
      if (pendingConfirm.mode === 'quit') {
        await onConfirmTrayQuit?.();
      } else {
        await onStopServices(pendingConfirm.ids, pendingConfirm.mode === 'all');
      }
      setPendingConfirm(null);
      setSelectedIds([]);
      if (pendingConfirm.source === 'tray') onClearTrayConfirm?.();
    } finally {
      killingRef.current = false;
      setKilling(false);
    }
  };

  const isCuLoading = usageLoading && usage.balance_cu == null;
  const refreshedIso = usage.last_refreshed_at ?? usage.last_updated_at;
  const refreshedTime = formatClockTime(refreshedIso, t.locale);
  const activeAccount =
    accounts.find((a) => a.id === activeAccountId) ??
    accounts.find((a) => a.is_active) ??
    null;

  const handleSelectAccount = async (accountId: string) => {
    if (accountId === activeAccount?.id) {
      setAccountMenuOpen(false);
      return;
    }
    if (activeVms > 0 && onSwitchAccountWithStop) {
      setPendingStopSwitchId(accountId);
      setSwitchError(null);
      return;
    }
    if (!onSwitchAccount) return;
    setSwitchingId(accountId);
    setSwitchError(null);
    setPendingStopSwitchId(null);
    try {
      await onSwitchAccount(accountId);
      setAccountMenuOpen(false);
    } catch (err) {
      setSwitchError(formatUserError(err, t));
    } finally {
      setSwitchingId(null);
    }
  };

  const handleConfirmStopAndSwitch = async (accountId: string) => {
    if (!onSwitchAccountWithStop) return;
    setSwitchingId(accountId);
    setSwitchError(null);
    try {
      await onSwitchAccountWithStop(accountId);
      setPendingStopSwitchId(null);
      setAccountMenuOpen(false);
    } catch (err) {
      setSwitchError(formatUserError(err, t));
    } finally {
      setSwitchingId(null);
    }
  };

  const handleRefreshAllAccounts = async () => {
    if (!onRefreshAllAccountsUsage || refreshingAccounts) return;
    setRefreshingAccounts(true);
    try {
      await onRefreshAllAccountsUsage();
    } catch (err) {
      setSwitchError(formatUserError(err, t));
    } finally {
      setRefreshingAccounts(false);
    }
  };

  const activeVmResourceSummary = activeServiceEntries
    .map((s) => {
      const r = s.resources ?? s.system_resources ?? s.vm_resources ?? null;
      if (!r) {
        return {
          service: s.service,
          label: t.services[s.service].title,
          gpu: s.status === 'starting' ? t.status.starting : '—',
          vram: null as string | null,
          ram: null as string | null,
          disk: null as string | null,
          cpu: null as string | null,
        };
      }
      const gpu = (r.gpu_model || r.gpu_name || '').trim() || 'GPU';
      const vUsed = r.vram_used_gb ?? (r.vram_used_mb != null ? r.vram_used_mb / 1024 : null);
      const vTot = r.vram_total_gb ?? (r.vram_total_mb != null ? r.vram_total_mb / 1024 : null);
      const rUsed = r.ram_used_gb ?? (r.ram_used_mb != null ? r.ram_used_mb / 1024 : null);
      const rTot = r.ram_total_gb ?? (r.ram_total_mb != null ? r.ram_total_mb / 1024 : null);
      return {
        service: s.service,
        label: t.services[s.service].title,
        gpu: gpu.replace(/^NVIDIA\s+/i, ''),
        vram: vUsed != null && vTot != null ? `${formatNumber(vUsed, t.locale, 1)}/${formatNumber(vTot, t.locale, 0)}G` : null,
        ram: rUsed != null && rTot != null ? `${formatNumber(rUsed, t.locale, 1)}/${formatNumber(rTot, t.locale, 0)}G` : null,
        disk:
          r.disk_used_gb != null && r.disk_total_gb != null
            ? `${formatNumber(r.disk_used_gb, t.locale, 0)}/${formatNumber(r.disk_total_gb, t.locale, 0)}G`
            : null,
        cpu: r.cpu_cores != null ? `${Math.round(r.cpu_cores)}c` : null,
      };
    });

  // The account-wide count (same number as the Machines page and its sidebar badge) includes
  // runtimes started by the CLI or a browser notebook; `activeVms` only covers this app's own
  // services. Show the total and explain the split in the tooltip.
  const totalVms = Math.max(activeVms, usage.active_assignments ?? 0);
  const vmCountTitle =
    totalVms > activeVms
      ? t.topbar.activeVmsBreakdown
          .replace('{total}', String(totalVms))
          .replace('{own}', String(activeVms))
          .replace('{other}', String(totalVms - activeVms))
      : t.topbar.activeVms;

  return (
    <>
      <header className="topbar">
        <div className="topbar-metrics">
          <div
            className={`topbar-stat ${isCuLoading ? 'pulse-subtle' : ''}`}
            data-tour="topbar-cu"
            title={
              `${t.topbar.cuBalance} · ${t.topbar.dailyShort}: ${formatNumber(usage.daily_cu_spent, t.locale, 1)} · ${t.topbar.sessionShort}: ${formatNumber(usage.session_cu_spent, t.locale, 1)}` +
              (refreshedIso ? ` · ${t.topbar.lastRefreshed}: ${refreshedIso}` : '')
            }
          >
            <Cpu size={13} color="#818cf8" />
            <strong>
              {usage.balance_cu != null ? formatNumber(usage.balance_cu, t.locale, 1) : '—'}
            </strong>
            <span className="topbar-unit">CU</span>
            <span className="topbar-sep">·</span>
            <Flame size={12} color="#f59e0b" />
            <span className="topbar-rate">
              {usage.usage_rate_per_hour != null
                ? `${formatNumber(usage.usage_rate_per_hour, t.locale, 2)} ${t.common.cuPerHour}`
                : `${formatNumber(0, t.locale, 2)} ${t.common.cuPerHour}`}
            </span>
            <span className="sr-only" data-testid="topbar-cu-meta">
              {t.topbar.dailyShort}: {formatNumber(usage.daily_cu_spent, t.locale, 1)} · {t.topbar.sessionShort}:{' '}
              {formatNumber(usage.session_cu_spent, t.locale, 1)}
              {refreshedTime ? ` · ${refreshedTime}` : ''}
            </span>
            <button
              type="button"
              className="btn btn-ghost btn-icon"
              style={{ width: 20, height: 20 }}
              onClick={handleRefresh}
              title={t.topbar.refreshUsage}
              aria-label={t.topbar.refreshUsage}
            >
              <RefreshCw size={11} className={refreshing || isCuLoading ? 'spin' : ''} />
            </button>
          </div>

          {usage.guardrail_triggered && (
            <div
              className="topbar-stat guardrail-warn"
              role="alert"
              data-testid="topbar-guardrail-warn"
              title={guardrailText}
            >
              <AlertTriangle size={13} color="#f87171" />
              <span>{guardrailText}</span>
            </div>
          )}

          <div
            className="topbar-vm-bar"
            data-testid="topbar-vm-resources"
            title={vmCountTitle}
            aria-label={vmCountTitle}
          >
            <Activity size={13} color={totalVms > 0 ? '#10b981' : '#64748b'} />
            <strong className="topbar-vm-count">{totalVms}</strong>
            {/* The unit never shrinks: on a narrow window the resource chips give way first. */}
            <span className="topbar-vm-unit">{t.topbar.activeVms}</span>
            {activeVmResourceSummary.map((vm) => {
                const full = [
                  vm.gpu,
                  vm.vram && `VRAM ${vm.vram}`,
                  vm.ram && `RAM ${vm.ram}`,
                  vm.disk && `Disk ${vm.disk}`,
                  vm.cpu,
                ]
                  .filter(Boolean)
                  .join(' ');
                return (
                <span
                  key={vm.service}
                  className="topbar-vm-chip"
                  data-testid="topbar-vm-chip"
                  title={`${vm.label}: ${full}`}
                  aria-label={`${vm.label}: ${full}`}
                >
                  <strong>{vm.gpu}</strong>
                  {vm.vram && <span>VRAM {vm.vram}</span>}
                  {vm.ram && <span>RAM {vm.ram}</span>}
                  {vm.disk && <span>Disk {vm.disk}</span>}
                  {vm.cpu && <span>{vm.cpu}</span>}
                </span>
                );
              })}
          </div>

          <div className="api-menu-wrap" ref={apiMenuRef} style={{ display: 'none' }}>
            <button
              type="button"
              className="metric-pill clickable api-pill"
              data-testid="topbar-api-pill"
              onClick={() => setApiMenuOpen((v) => !v)}
              title={`${resolvedOpenaiUrl} · ${resolvedAnthropicUrl}`}
              aria-expanded={apiMenuOpen}
            >
              <strong className="api-pill-url">{hostPort}</strong>
              <span className="api-pill-prefixes">/openai/v1 · /anthropic</span>
              <ChevronDown size={12} color="#94a3b8" />
            </button>

            {apiMenuOpen && (
              <div className="api-dropdown" role="menu" data-testid="topbar-api-dropdown">
                <div className="tour-dropdown-header">{t.topbar.routerEndpoints}</div>
                <button
                  type="button"
                  className="api-dropdown-item"
                  onClick={() => void handleCopyUrl('openai', resolvedOpenaiUrl)}
                >
                  <div className="api-dropdown-meta">
                    <span className="api-dropdown-label">{t.topbar.openaiRouter}</span>
                    <span className="api-dropdown-url">{resolvedOpenaiUrl}</span>
                  </div>
                  <CopyIcon status={statusFor('openai')} t={t} idleColor="#94a3b8" />
                </button>
                <button
                  type="button"
                  className="api-dropdown-item"
                  onClick={() => void handleCopyUrl('anthropic', resolvedAnthropicUrl)}
                >
                  <div className="api-dropdown-meta">
                    <span className="api-dropdown-label">{t.topbar.anthropicRouter}</span>
                    <span className="api-dropdown-url">{resolvedAnthropicUrl}</span>
                  </div>
                  <CopyIcon status={statusFor('anthropic')} t={t} idleColor="#94a3b8" />
                </button>
                <button
                  type="button"
                  className="api-dropdown-item"
                  onClick={() => void handleCopyUrl('v1', resolvedCompatUrl)}
                >
                  <div className="api-dropdown-meta">
                    <span className="api-dropdown-label">{t.topbar.compatRouter}</span>
                    <span className="api-dropdown-url">{resolvedCompatUrl}</span>
                  </div>
                  <CopyIcon status={statusFor('v1')} t={t} idleColor="#94a3b8" />
                </button>
                {onOpenSnippets && (
                  <>
                    <div className="tour-dropdown-sep" />
                    <button
                      type="button"
                      className="tour-dropdown-item reset"
                      onClick={() => {
                        setApiMenuOpen(false);
                        onOpenSnippets();
                      }}
                    >
                      <Code2 size={13} />
                      <span>{t.dashboard.apiSnippets}</span>
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>

        <div className="topbar-actions">
          {onOpenSnippets && (
            <button
              type="button"
              className="btn btn-sm"
              data-testid="topbar-snippets-btn"
              onClick={onOpenSnippets}
              title={t.dashboard.apiSnippets}
            >
              <Code2 size={13} aria-hidden="true" />
              <span className="topbar-snippets-label">{t.topbar.snippetsBtn}</span>
            </button>
          )}
          <div className="account-menu-wrap" ref={accountMenuRef}>
            <button
              type="button"
              className="account-pill-btn"
              data-testid="topbar-account-switcher"
              onClick={() => {
                setAccountMenuOpen((v) => !v);
                setSwitchError(null);
                setPendingStopSwitchId(null);
              }}
              title={activeAccount ? activeAccount.email : t.topbar.noAccount}
              aria-expanded={accountMenuOpen}
            >
              <User size={13} color="#a5b4fc" />
              <span className="account-pill-email">
                {activeAccount ? activeAccount.email : t.topbar.noAccount}
              </span>
              {activeAccount?.usage?.balance_cu != null && (
                <span className="account-pill-cu">
                  {formatNumber(activeAccount.usage.balance_cu, t.locale, 1)} CU
                </span>
              )}
              <ChevronDown size={12} color="#94a3b8" />
            </button>

            {accountMenuOpen && (
              <div className="account-dropdown" role="menu">
                <div className="tour-dropdown-header">{t.topbar.switchAccount}</div>

                {activeVms > 0 && (
                  <div className="account-dropdown-warn" role="status">
                    <AlertTriangle size={12} />
                    <span>{t.topbar.switchVmWarning}</span>
                  </div>
                )}

                {switchError && (
                  <div className="account-dropdown-error" role="alert">
                    {switchError}
                  </div>
                )}

                {pendingStopSwitchId && (
                  <div
                    className="account-dropdown-warn"
                    data-testid="topbar-stop-switch-confirm"
                    style={{ flexDirection: 'column', alignItems: 'stretch', gap: 6 }}
                  >
                    <span>{t.topbar.switchVmWarning}</span>
                    <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end' }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setPendingStopSwitchId(null)}
                      >
                        {t.topbar.cancel}
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm btn-danger"
                        data-testid="topbar-stop-and-switch-btn"
                        disabled={switchingId === pendingStopSwitchId}
                        onClick={() => void handleConfirmStopAndSwitch(pendingStopSwitchId)}
                      >
                        {t.topbar.stopAndSwitch}
                      </button>
                    </div>
                  </div>
                )}

                {accounts.length === 0 ? (
                  <div className="account-dropdown-empty">{t.topbar.noAccount}</div>
                ) : (
                  accounts.map((acc) => {
                    const isAct = acc.id === activeAccount?.id;
                    return (
                      <button
                        key={acc.id}
                        type="button"
                        className={`account-dropdown-item ${isAct ? 'active' : ''}`}
                        disabled={switchingId === acc.id}
                        onClick={() => void handleSelectAccount(acc.id)}
                      >
                        <div className="account-dropdown-info">
                          <span className="account-dropdown-email">{acc.email}</span>
                          {acc.label && acc.label !== acc.email && (
                            <span className="account-dropdown-label">{acc.label}</span>
                          )}
                        </div>
                        <div className="account-dropdown-right">
                          <span className="account-dropdown-cu">
                            {acc.usage?.balance_cu != null
                              ? `${formatNumber(acc.usage.balance_cu, t.locale, 1)} CU`
                              : '—'}
                          </span>
                          {acc.reauth_required && (
                            <span
                              style={{
                                fontSize: 10,
                                padding: '1px 5px',
                                borderRadius: 999,
                                background: 'var(--amber-soft)',
                                color: 'var(--amber)',
                              }}
                            >
                              {t.topbar.reauthNeeded}
                            </span>
                          )}
                          {isAct && (
                            <span className="account-active-badge">{t.accounts.activeBadge}</span>
                          )}
                        </div>
                      </button>
                    );
                  })
                )}

                {(onAddAccountShortcut || onRefreshAllAccountsUsage || onOpenAccountSettings) && (
                  <>
                    <div className="tour-dropdown-sep" />
                    {onAddAccountShortcut && (
                      <button
                        type="button"
                        className="tour-dropdown-item menu-action"
                        data-testid="topbar-add-account-btn"
                        onClick={() => {
                          setAccountMenuOpen(false);
                          onAddAccountShortcut();
                        }}
                      >
                        <UserPlus size={13} />
                        <span>{t.topbar.addAccount}</span>
                      </button>
                    )}
                    {onRefreshAllAccountsUsage && (
                      <button
                        type="button"
                        className="tour-dropdown-item menu-action"
                        data-testid="topbar-refresh-accounts-btn"
                        disabled={refreshingAccounts}
                        onClick={() => void handleRefreshAllAccounts()}
                      >
                        <RefreshCw size={13} className={refreshingAccounts ? 'spin' : ''} />
                        <span>{t.topbar.refreshAccountsUsage}</span>
                      </button>
                    )}
                    {onOpenAccountSettings && (
                      <button
                        type="button"
                        className="tour-dropdown-item reset"
                        onClick={() => {
                          setAccountMenuOpen(false);
                          onOpenAccountSettings();
                        }}
                      >
                        <span>{t.topbar.manageAccounts}</span>
                      </button>
                    )}
                  </>
                )}
              </div>
            )}
          </div>

          {updateInfo?.update_available && updateInfo.latest_version && (
            <button
              type="button"
              className="btn btn-sm btn-primary topbar-update-pill"
              data-testid="topbar-update-pill"
              title={t.updates.topbarPillTitle}
              onClick={() => (onOpenUpdateSettings ?? onOpenAccountSettings)?.()}
              style={{ gap: 5, padding: '4px 10px' }}
            >
              <Download size={13} />
              <span className="topbar-update-version">v{updateInfo.latest_version}</span>
            </button>
          )}

          <div className="tour-menu-wrap" ref={tourMenuRef}>
            <button
              type="button"
              className="btn btn-icon"
              onClick={() => setTourMenuOpen((v) => !v)}
              title={t.topbar.tutorialTooltip}
              aria-label={t.topbar.tutorialTooltip}
              aria-expanded={tourMenuOpen}
            >
              <HelpCircle size={15} />
            </button>

            {tourMenuOpen && (
              <div className="tour-dropdown">
                <div className="tour-dropdown-header">{t.topbar.tourMenuTitle}</div>
                {TOUR_SECTION_ORDER.map((sec) => {
                  const done = completedTourSections.includes(sec);
                  return (
                    <button
                      key={sec}
                      type="button"
                      className="tour-dropdown-item"
                      onClick={() => {
                        setTourMenuOpen(false);
                        onStartTourSection(sec);
                      }}
                    >
                      <span>{t.tour.sections[sec]}</span>
                      {done && <Check size={13} color="#10b981" />}
                    </button>
                  );
                })}
                <div className="tour-dropdown-sep" />
                {onOpenOnboarding && (
                  <button
                    type="button"
                    className="tour-dropdown-item menu-action"
                    data-testid="help-setup-checklist"
                    onClick={() => {
                      setTourMenuOpen(false);
                      onOpenOnboarding();
                    }}
                  >
                    <ListChecks size={13} />
                    <span>{t.topbar.setupChecklist}</span>
                  </button>
                )}
                <button
                  type="button"
                  className="tour-dropdown-item reset"
                  onClick={async () => {
                    setTourMenuOpen(false);
                    await onResetAllTours();
                  }}
                >
                  <RotateCcw size={13} />
                  <span>{t.topbar.tourResetAll}</span>
                </button>
                {onSkipAllTips &&
                  TOUR_SECTION_ORDER.some((sec) => !completedTourSections.includes(sec)) && (
                    <button
                      type="button"
                      className="tour-dropdown-item menu-action"
                      data-testid="help-tips-off"
                      onClick={() => {
                        setTourMenuOpen(false);
                        onSkipAllTips();
                      }}
                    >
                      <BellOff size={13} />
                      <span>{t.topbar.tipsOff}</span>
                    </button>
                  )}
              </div>
            )}
          </div>

          <div className="shutdown-menu-wrap" ref={shutdownMenuRef}>
            <button
              type="button"
              className="btn btn-danger btn-sm"
              data-testid="topbar-vm-shutdown"
              data-tour="topbar-vm-shutdown"
              disabled={activeServiceEntries.length === 0}
              aria-haspopup="menu"
              aria-expanded={shutdownMenuOpen}
              onClick={() => {
                if (activeServiceEntries.length === 0) return;
                if (shutdownMenuOpen) {
                  setShutdownMenuOpen(false);
                  setSelectedIds([]);
                } else {
                  setShutdownMenuOpen(true);
                }
              }}
            >
              <PowerOff size={13} />
              <span>{t.topbar.shutdownTrigger}</span>
            </button>

            {shutdownMenuOpen && activeServiceEntries.length > 0 && (
              <div className="shutdown-dropdown" role="menu" data-testid="topbar-shutdown-menu">
                <div className="tour-dropdown-header">{t.topbar.shutdownMenuTitle}</div>
                {activeServiceEntries.map((svc) => {
                  const sid = svc.service;
                  const checked = selectedIds.includes(sid);
                  const res = svc.resources ?? svc.system_resources ?? svc.vm_resources ?? null;
                  const gpuLabel = (res?.gpu_model || res?.gpu_name || '').trim();
                  return (
                    <button
                      key={sid}
                      type="button"
                      role="menuitemcheckbox"
                      aria-checked={checked}
                      className={`shutdown-option-row ${checked ? 'selected' : ''}`}
                      data-testid={`shutdown-option-${sid}`}
                      onClick={() => toggleShutdownSelection(sid)}
                    >
                      <span
                        className={`shutdown-checkbox ${checked ? 'checked' : ''}`}
                        aria-hidden="true"
                      >
                        {checked && <Check size={11} />}
                      </span>
                      <span className="shutdown-option-label">{t.services[sid].title}</span>
                      {gpuLabel && <span className="shutdown-option-gpu">{gpuLabel}</span>}
                    </button>
                  );
                })}
                <div className="tour-dropdown-sep" />
                <button
                  type="button"
                  role="menuitem"
                  className="shutdown-option-row shutdown-all-row"
                  data-testid="topbar-shutdown-all-option"
                  onClick={() => {
                    setSelectedIds([]);
                    setShutdownMenuOpen(false);
                    setPendingConfirm({ mode: 'all', source: 'topbar', ids: activeIds });
                  }}
                >
                  <PowerOff size={13} />
                  <span className="shutdown-option-label">{t.topbar.shutdownAllOption}</span>
                  <span className="shutdown-option-count">{activeIds.length}</span>
                </button>
                <div className="shutdown-dropdown-footer">
                  <button
                    type="button"
                    className="btn btn-danger btn-sm"
                    style={{ width: '100%' }}
                    data-testid="topbar-shutdown-selected-btn"
                    disabled={selectedIds.length === 0}
                    onClick={() => {
                      if (selectedIds.length === 0) return;
                      setShutdownMenuOpen(false);
                      setPendingConfirm({ mode: 'selected', source: 'topbar', ids: selectedIds });
                    }}
                  >
                    <PowerOff size={13} />
                    <span>
                      {selectedIds.length > 0
                        ? `${t.topbar.shutdownSelectedBtn} (${selectedIds.length})`
                        : t.topbar.shutdownSelectedBtn}
                    </span>
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </header>

      {pendingConfirm &&
        (pendingConfirm.ids.length > 0 || pendingConfirm.source === 'tray') && (() => {
          const isQuitMode = pendingConfirm.mode === 'quit';
          const isTrayKillAll =
            pendingConfirm.source === 'tray' && pendingConfirm.mode === 'all';
          const bodyText = isQuitMode
            ? t.topbar.trayQuitConfirmBody
            : isTrayKillAll
              ? t.topbar.trayKillAllBody
              : t.topbar.shutdownConfirmBody;
          const warningText = isQuitMode
            ? t.topbar.trayQuitConfirmWarning
            : isTrayKillAll
              ? t.topbar.trayKillAllWarning
              : null;

          return (
            <div className="modal-backdrop" onClick={dismissConfirm}>
              <div
                className="modal-card"
                ref={confirmDialogRef}
                tabIndex={-1}
                role="dialog"
                aria-modal="true"
                aria-labelledby="shutdown-confirm-title"
                data-testid={isQuitMode ? 'tray-quit-confirm-dialog' : 'shutdown-confirm-dialog'}
                style={{ maxWidth: 460 }}
                onClick={(e) => e.stopPropagation()}
              >
                <div className="modal-header">
                  <h3
                    id="shutdown-confirm-title"
                    style={{ display: 'flex', alignItems: 'center', gap: 8, color: '#f87171' }}
                  >
                    {isQuitMode ? (
                      <AlertTriangle size={17} aria-hidden="true" />
                    ) : (
                      <PowerOff size={17} aria-hidden="true" />
                    )}
                    {isQuitMode ? t.topbar.trayQuitConfirmTitle : t.topbar.shutdownConfirmTitle}
                  </h3>
                </div>
                <div className="modal-body">
                  {warningText && (
                    <div className="tray-confirm-warning" data-testid="tray-confirm-warning">
                      <AlertTriangle size={16} aria-hidden="true" />
                      <span>{warningText}</span>
                    </div>
                  )}
                  <p style={{ color: 'var(--text-secondary)', fontSize: 13.5 }}>{bodyText}</p>
                  {pendingConfirm.ids.length > 0 && (
                    <ul className="shutdown-confirm-list" data-testid="shutdown-confirm-list">
                      {pendingConfirm.ids.map((sid) => {
                        const svc = services[sid];
                        const res =
                          svc?.resources ?? svc?.system_resources ?? svc?.vm_resources ?? null;
                        const gpuLabel = (res?.gpu_model || res?.gpu_name || '').trim();
                        return (
                          <li key={sid} className="shutdown-confirm-item">
                            <span className="shutdown-confirm-title">
                              {t.services[sid].title}
                            </span>
                            {(gpuLabel || svc?.session_name) && (
                              <span className="shutdown-confirm-meta">
                                {[gpuLabel, svc?.session_name].filter(Boolean).join(' · ')}
                              </span>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </div>
                <div className="modal-footer">
                  <button
                    type="button"
                    className="btn"
                    data-testid={isQuitMode ? 'cancel-tray-quit' : 'cancel-shutdown'}
                    disabled={killing}
                    onClick={dismissConfirm}
                  >
                    {t.topbar.cancel}
                  </button>
                  <button
                    type="button"
                    className="btn btn-danger"
                    data-testid={isQuitMode ? 'confirm-tray-quit' : 'confirm-shutdown'}
                    disabled={killing}
                    onClick={handleConfirmShutdown}
                  >
                    {isQuitMode ? (
                      <AlertTriangle size={14} aria-hidden="true" />
                    ) : (
                      <PowerOff size={14} aria-hidden="true" />
                    )}
                    {isQuitMode ? t.topbar.trayQuitConfirmBtn : t.topbar.shutdownConfirmBtn}
                  </button>
                </div>
              </div>
            </div>
          );
        })()}
    </>
  );
};
