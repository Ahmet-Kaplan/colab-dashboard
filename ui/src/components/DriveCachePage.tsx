import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  File as FileIcon,
  HardDrive,
  HelpCircle,
  Loader2,
  Lock,
  RefreshCw,
  Search,
  Settings,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AppConfig,
  DriveCacheInventory,
  DriveCacheRepoEntry,
  DriveCacheRepoStatus,
  DriveConnectionState,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import { getDriveCacheInventory, trashDriveCacheRepo } from '../api/tauri';
import { formatUserError } from '../i18n/errorMessages';
import { formatDateTime } from '../lib/datetime';
import { formatNumber } from '../lib/format';
import { useModalFocus } from '../lib/useModalFocus';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';

type StatusFilter = 'all' | DriveCacheRepoStatus;
type SortKey = 'size_desc' | 'size_asc' | 'name_asc' | 'name_desc' | 'status' | 'modified_desc';

const STATUS_ORDER: readonly DriveCacheRepoStatus[] = [
  'verified',
  'partial',
  'unverified',
  'mismatch',
];

const STATUS_ISSUE_RANK: Record<DriveCacheRepoStatus, number> = {
  mismatch: 0,
  partial: 1,
  unverified: 2,
  verified: 3,
};

interface DriveCachePageProps {
  config: AppConfig;
  driveState?: DriveConnectionState;
  activeAccountId?: string | null;
  t: Translations;
  onOpenDriveSettings: () => void;
  onToast?: (text: string, tone?: 'info' | 'error') => void;
}

function formatBytes(bytes: number, locale: string): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes >= 1024 ** 3) return `${formatNumber(bytes / 1024 ** 3, locale, 2)} GB`;
  if (bytes >= 1024 ** 2) return `${formatNumber(bytes / 1024 ** 2, locale, 1)} MB`;
  if (bytes >= 1024) return `${formatNumber(bytes / 1024, locale, 0)} KB`;
  return `${Math.round(bytes)} B`;
}

function latestModifiedMs(repo: DriveCacheRepoEntry): number | null {
  let latest: number | null = null;
  for (const file of repo.files) {
    if (!file.modified) continue;
    const ms = Date.parse(file.modified);
    if (!Number.isNaN(ms) && (latest === null || ms > latest)) {
      latest = ms;
    }
  }
  return latest;
}

function latestModifiedIso(repo: DriveCacheRepoEntry): string | null {
  let latestMs: number | null = null;
  let latestIso: string | null = null;
  for (const file of repo.files) {
    if (!file.modified) continue;
    const ms = Date.parse(file.modified);
    if (!Number.isNaN(ms) && (latestMs === null || ms > latestMs)) {
      latestMs = ms;
      latestIso = file.modified;
    }
  }
  return latestIso;
}

function statusIcon(status: DriveCacheRepoStatus): React.ReactNode {
  switch (status) {
    case 'verified':
      return <CheckCircle2 size={13} aria-hidden="true" />;
    case 'partial':
      return <Clock size={13} aria-hidden="true" />;
    case 'mismatch':
      return <AlertTriangle size={13} aria-hidden="true" />;
    case 'unverified':
      return <HelpCircle size={13} aria-hidden="true" />;
  }
}

export const DriveCachePage: React.FC<DriveCachePageProps> = ({
  config,
  driveState,
  activeAccountId = null,
  t,
  onOpenDriveSettings,
  onToast,
}) => {
  const dc = t.driveCache;

  const [inventory, setInventory] = useState<DriveCacheInventory | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [sortBy, setSortBy] = useState<SortKey>('size_desc');
  const [expandedSlugs, setExpandedSlugs] = useState<Set<string>>(() => new Set());

  const [trashTarget, setTrashTarget] = useState<DriveCacheRepoEntry | null>(null);
  const [trashing, setTrashing] = useState(false);
  const [trashError, setTrashError] = useState<string | null>(null);

  const requestIdRef = useRef(0);
  const mountedRef = useRef(true);
  const modalRef = useRef<HTMLDivElement | null>(null);

  useModalFocus(modalRef, trashTarget !== null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadInventory = useCallback(async () => {
    const reqId = ++requestIdRef.current;
    setLoading(true);
    setError(null);
    try {
      const next = await getDriveCacheInventory();
      if (!mountedRef.current || reqId !== requestIdRef.current) return;
      setInventory(next);
    } catch (err) {
      if (!mountedRef.current || reqId !== requestIdRef.current) return;
      setInventory(null);
      setError(formatUserError(err, t));
    } finally {
      if (mountedRef.current && reqId === requestIdRef.current) {
        setLoading(false);
      }
    }
  }, [t]);

  useEffect(() => {
    setTrashTarget(null);
    setTrashError(null);
    if (!config.use_drive_cache) {
      requestIdRef.current += 1;
      setInventory(null);
      setError(null);
      setLoading(false);
      return;
    }
    void loadInventory();
  }, [
    config.use_drive_cache,
    config.drive_cache_path,
    activeAccountId,
    driveState?.drive_persistent_configured,
    loadInventory,
  ]);

  useEffect(() => {
    if (!trashTarget) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !trashing) {
        setTrashTarget(null);
        setTrashError(null);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [trashTarget, trashing]);

  const statusCounts = useMemo(() => {
    const counts: Record<DriveCacheRepoStatus, number> = {
      verified: 0,
      partial: 0,
      unverified: 0,
      mismatch: 0,
    };
    if (!inventory) return counts;
    for (const repo of inventory.repos) {
      counts[repo.status] += 1;
    }
    return counts;
  }, [inventory]);

  const filteredRepos = useMemo(() => {
    if (!inventory) return [];
    const q = query.trim().toLowerCase();
    const list = inventory.repos.filter((repo) => {
      if (statusFilter !== 'all' && repo.status !== statusFilter) return false;
      if (!q) return true;
      if (repo.repo_id.toLowerCase().includes(q)) return true;
      if (repo.slug.toLowerCase().includes(q)) return true;
      return repo.files.some((f) => f.path.toLowerCase().includes(q));
    });

    const sorted = [...list];
    sorted.sort((a, b) => {
      switch (sortBy) {
        case 'size_desc':
          return b.bytes - a.bytes || a.repo_id.localeCompare(b.repo_id);
        case 'size_asc':
          return a.bytes - b.bytes || a.repo_id.localeCompare(b.repo_id);
        case 'name_asc':
          return a.repo_id.localeCompare(b.repo_id);
        case 'name_desc':
          return b.repo_id.localeCompare(a.repo_id);
        case 'status':
          return (
            STATUS_ISSUE_RANK[a.status] - STATUS_ISSUE_RANK[b.status] ||
            b.bytes - a.bytes ||
            a.repo_id.localeCompare(b.repo_id)
          );
        case 'modified_desc': {
          const am = latestModifiedMs(a);
          const bm = latestModifiedMs(b);
          if (am === null && bm === null) return b.bytes - a.bytes;
          if (am === null) return 1;
          if (bm === null) return -1;
          return bm - am || b.bytes - a.bytes;
        }
      }
    });
    return sorted;
  }, [inventory, query, statusFilter, sortBy]);

  const sortOptions: DarkSelectOption[] = useMemo(
    () => [
      { value: 'size_desc', label: dc.sortOptions.size_desc },
      { value: 'size_asc', label: dc.sortOptions.size_asc },
      { value: 'name_asc', label: dc.sortOptions.name_asc },
      { value: 'name_desc', label: dc.sortOptions.name_desc },
      { value: 'status', label: dc.sortOptions.status },
      { value: 'modified_desc', label: dc.sortOptions.modified_desc },
    ],
    [dc.sortOptions]
  );

  const toggleExpand = (slug: string) => {
    setExpandedSlugs((prev) => {
      const next = new Set(prev);
      if (next.has(slug)) next.delete(slug);
      else next.add(slug);
      return next;
    });
  };

  const openTrashConfirm = (repo: DriveCacheRepoEntry) => {
    if (!repo.removable || trashing) return;
    setTrashError(null);
    setTrashTarget(repo);
  };

  const handleConfirmTrash = async () => {
    if (!trashTarget || !trashTarget.removable || !inventory || trashing) return;
    const target = trashTarget;
    const scope = inventory.scope;
    setTrashing(true);
    setTrashError(null);
    try {
      await trashDriveCacheRepo(target.slug, scope);
      if (!mountedRef.current) return;
      setTrashTarget(null);
      setExpandedSlugs((prev) => {
        if (!prev.has(target.slug)) return prev;
        const next = new Set(prev);
        next.delete(target.slug);
        return next;
      });
      onToast?.(dc.trashedToast.replace('{repo}', target.repo_id));
      await loadInventory();
    } catch (err) {
      if (!mountedRef.current) return;
      const msg = formatUserError(err, t);
      setTrashError(msg);
      onToast?.(msg, 'error');
    } finally {
      if (mountedRef.current) {
        setTrashing(false);
      }
    }
  };

  const summary = inventory?.summary ?? null;
  const isReady = Boolean(config.use_drive_cache && summary?.desktop_auth_configured);
  const busy = loading || trashing;

  const usedGb = summary?.drive_used_gb;
  const totalGb = summary?.drive_total_gb;
  const hasQuota = usedGb != null && totalGb != null && Number.isFinite(usedGb) && totalGb > 0;
  const quotaPct = hasQuota ? Math.max(0, Math.min(100, (usedGb! / totalGb!) * 100)) : null;
  const freeGb = hasQuota ? Math.max(0, totalGb! - usedGb!) : null;
  const quotaTone =
    quotaPct != null && quotaPct >= 95
      ? 'danger'
      : quotaPct != null && quotaPct >= 85
        ? 'warn'
        : 'normal';

  return (
    <div className="drive-cache-page">
      <div className="section-header">
        <h2>{dc.title}</h2>
        <div className="drive-cache-header-actions">
          {config.use_drive_cache && (
            <button
              type="button"
              className="btn btn-sm"
              data-testid="drive-cache-refresh-btn"
              disabled={busy}
              onClick={() => void loadInventory()}
            >
              <RefreshCw size={14} className={loading ? 'spin' : undefined} aria-hidden="true" />
              <span>{loading ? dc.refreshing : dc.refresh}</span>
            </button>
          )}
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            data-testid="drive-cache-settings-btn"
            onClick={onOpenDriveSettings}
          >
            <Settings size={14} aria-hidden="true" />
            <span>{dc.openDriveSettings}</span>
          </button>
        </div>
      </div>

      {!config.use_drive_cache && (
        <div className="card drive-cache-state-card" data-testid="drive-cache-disabled-state">
          <HardDrive size={28} strokeWidth={1.5} aria-hidden="true" />
          <h3>{dc.disabledTitle}</h3>
          <p>{dc.disabledBody}</p>
          <button
            type="button"
            className="btn btn-primary"
            data-testid="drive-cache-disabled-settings-btn"
            onClick={onOpenDriveSettings}
          >
            <Settings size={14} aria-hidden="true" />
            <span>{dc.openDriveSettings}</span>
          </button>
        </div>
      )}

      {config.use_drive_cache && error && (
        <div className="service-error-box drive-cache-error" role="alert" data-testid="drive-cache-error">
          <div className="drive-cache-error-text">
            <AlertCircle size={15} aria-hidden="true" />
            <span>{error}</span>
          </div>
          <button
            type="button"
            className="btn btn-sm"
            disabled={busy}
            data-testid="drive-cache-retry-btn"
            onClick={() => void loadInventory()}
          >
            <RefreshCw size={13} aria-hidden="true" />
            <span>{dc.retry}</span>
          </button>
        </div>
      )}

      {config.use_drive_cache && loading && !inventory && (
        <div className="card drive-cache-loading" role="status" aria-live="polite" data-testid="drive-cache-loading">
          <Loader2 size={18} className="spin" aria-hidden="true" />
          <span>{dc.loading}</span>
        </div>
      )}

      {config.use_drive_cache && summary && !summary.desktop_auth_configured && (
          <div className="card drive-cache-state-card" data-testid="drive-cache-setup-state">
            <HardDrive size={28} strokeWidth={1.5} aria-hidden="true" />
            <h3>{dc.setupRequiredTitle}</h3>
            <p>{dc.setupRequiredBody}</p>
            <button
              type="button"
              className="btn btn-primary"
              data-testid="drive-cache-setup-settings-btn"
              onClick={onOpenDriveSettings}
            >
              <Settings size={14} aria-hidden="true" />
              <span>{dc.openDriveSettings}</span>
            </button>
          </div>
        )}

      {isReady && summary && inventory && (
        <>
          <div className="drive-cache-metrics">
            <div className="card drive-cache-metric" data-testid="drive-cache-usage-card">
              <div className="drive-cache-metric-head">
                <span>{dc.cacheUsageLabel}</span>
                <span className="drive-cache-metric-meta">
                  {dc.repoCount.replace('{count}', String(inventory.repos.length))} ·{' '}
                  {dc.fileCount.replace('{count}', String(summary.file_count))}
                </span>
              </div>
              <strong className="drive-cache-metric-value">
                {formatBytes(summary.total_bytes, t.locale)}
              </strong>
              <span className="drive-cache-path mono" title={summary.drive_cache_path}>
                {summary.drive_cache_path}
              </span>
            </div>

            <div className="card drive-cache-metric" data-testid="drive-cache-quota-card">
              <div className="drive-cache-metric-head">
                <span>{dc.driveQuotaLabel}</span>
                {quotaPct != null && (
                  <span className={`drive-cache-quota-pct ${quotaTone}`}>
                    {formatNumber(quotaPct, t.locale, 0)}%
                  </span>
                )}
              </div>
              {hasQuota ? (
                <>
                  <strong className="drive-cache-metric-value">
                    {formatNumber(usedGb!, t.locale, 1)} / {formatNumber(totalGb!, t.locale, 0)} GB
                  </strong>
                  <div className="drive-cache-quota-track" aria-hidden="true">
                    <div
                      className={`drive-cache-quota-fill ${quotaTone}`}
                      style={{ width: `${quotaPct!.toFixed(1)}%` }}
                    />
                  </div>
                  <span className="drive-cache-metric-meta">
                    {dc.quotaFree.replace('{free}', formatNumber(freeGb!, t.locale, 1))}
                  </span>
                </>
              ) : (
                <span className="drive-cache-quota-unavailable">{dc.quotaUnavailable}</span>
              )}
            </div>
          </div>

          {!summary.exists || inventory.repos.length === 0 ? (
            <div className="card drive-cache-state-card" data-testid="drive-cache-empty-state">
              <HardDrive size={26} strokeWidth={1.5} aria-hidden="true" />
              <h3>{dc.emptyTitle}</h3>
              <p className="mono">
                {dc.emptyPath.replace('{path}', summary.drive_cache_path)}
              </p>
            </div>
          ) : (
            <>
              <div className="drive-cache-toolbar">
                <div className="catalog-sources drive-cache-filters" role="group" aria-label={dc.title}>
                  <button
                    type="button"
                    aria-pressed={statusFilter === 'all'}
                    data-testid="drive-cache-filter-all"
                    onClick={() => setStatusFilter('all')}
                  >
                    <span>{dc.filterAll}</span>
                    <span className="drive-cache-filter-count">{inventory.repos.length}</span>
                  </button>
                  {STATUS_ORDER.map((status) => (
                    <button
                      key={status}
                      type="button"
                      aria-pressed={statusFilter === status}
                      data-testid={`drive-cache-filter-${status}`}
                      onClick={() => setStatusFilter(status)}
                    >
                      <span>{dc.status[status]}</span>
                      <span className="drive-cache-filter-count">{statusCounts[status]}</span>
                    </button>
                  ))}
                </div>

                <div className="drive-cache-controls">
                  <DarkSelect
                    value={sortBy}
                    options={sortOptions}
                    onChange={(v) => setSortBy(v as SortKey)}
                    ariaLabel={dc.sortLabel}
                    disabled={busy}
                  />
                  <div className="catalog-search drive-cache-search">
                    <Search size={14} aria-hidden="true" />
                    <input
                      type="text"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      placeholder={dc.searchPlaceholder}
                      aria-label={dc.searchPlaceholder}
                      data-testid="drive-cache-search"
                    />
                    {query && (
                      <button
                        type="button"
                        className="drive-cache-search-clear"
                        aria-label={dc.clearSearch}
                        onClick={() => setQuery('')}
                      >
                        <X size={13} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                </div>
              </div>

              {filteredRepos.length === 0 ? (
                <div className="card drive-cache-no-matches" data-testid="drive-cache-no-matches">
                  <span>{dc.noMatchesTitle}</span>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      setQuery('');
                      setStatusFilter('all');
                    }}
                  >
                    {dc.clearFilters}
                  </button>
                </div>
              ) : (
                <div
                  className={`drive-cache-list ${loading ? 'refreshing' : ''}`}
                  data-testid="drive-cache-repo-list"
                >
                  {filteredRepos.map((repo) => {
                    const expanded = expandedSlugs.has(repo.slug);
                    const lastMod = formatDateTime(latestModifiedIso(repo), t.locale);
                    const filesPanelId = `drive-cache-files-${repo.slug}`;
                    return (
                      <div
                        key={repo.slug}
                        className={`drive-cache-repo ${expanded ? 'expanded' : ''}`}
                        data-testid={`drive-cache-repo-${repo.slug}`}
                      >
                        <div className="drive-cache-repo-row">
                          <button
                            type="button"
                            className="drive-cache-expand-btn"
                            aria-expanded={expanded}
                            aria-controls={filesPanelId}
                            aria-label={`${expanded ? dc.collapseFiles : dc.expandFiles}: ${repo.repo_id}`}
                            data-testid={`drive-cache-expand-${repo.slug}`}
                            onClick={() => toggleExpand(repo.slug)}
                          >
                            {expanded ? (
                              <ChevronDown size={15} aria-hidden="true" />
                            ) : (
                              <ChevronRight size={15} aria-hidden="true" />
                            )}
                            <span className="drive-cache-repo-identity">
                              <strong className="drive-cache-repo-name">{repo.repo_id}</strong>
                            </span>
                          </button>

                          <span
                            className={`drive-cache-status ${repo.status}`}
                            title={dc.statusNotes[repo.status]}
                            data-testid={`drive-cache-status-${repo.slug}`}
                          >
                            {statusIcon(repo.status)}
                            <span>{dc.status[repo.status]}</span>
                          </span>

                          <div className="drive-cache-repo-meta">
                            <span className="drive-cache-repo-size mono">
                              {formatBytes(repo.bytes, t.locale)}
                            </span>
                            <span className="drive-cache-repo-files">
                              {dc.fileCount.replace('{count}', String(repo.files.length))}
                            </span>
                            {lastMod && <span className="drive-cache-repo-time">{lastMod}</span>}
                          </div>

                          <div className="drive-cache-repo-actions">
                            {repo.removable ? (
                              <button
                                type="button"
                                className="btn btn-sm btn-ghost drive-cache-trash-btn"
                                disabled={busy}
                                aria-label={`${dc.trashAction}: ${repo.repo_id}`}
                                title={dc.trashAction}
                                data-testid={`drive-cache-trash-btn-${repo.slug}`}
                                onClick={() => openTrashConfirm(repo)}
                              >
                                <Trash2 size={14} aria-hidden="true" />
                              </button>
                            ) : (
                              <span
                                className="drive-cache-locked"
                                title={repo.status === 'verified' ? dc.inUse : dc.statusNotes[repo.status]}
                                data-testid={`drive-cache-locked-${repo.slug}`}
                              >
                                <Lock size={13} aria-hidden="true" />
                                <span>{repo.status === 'verified' ? dc.inUse : dc.notRemovable}</span>
                              </span>
                            )}
                          </div>
                        </div>

                        {expanded && (
                          <div
                            id={filesPanelId}
                            className="drive-cache-drilldown"
                            data-testid={`drive-cache-files-${repo.slug}`}
                          >
                            <code className="drive-cache-repo-slug">hub/{repo.slug}/</code>
                            <div className="drive-cache-status-note">
                              {dc.statusNotes[repo.status]}
                            </div>
                            {repo.files.length === 0 ? (
                              <div className="drive-cache-files-empty">{dc.noFiles}</div>
                            ) : (
                              <div className="drive-cache-files-wrap">
                                <table className="drive-cache-files-table">
                                  <thead>
                                    <tr>
                                      <th>{dc.colPath}</th>
                                      <th className="num">{dc.colSize}</th>
                                      <th className="num">{dc.colModified}</th>
                                    </tr>
                                  </thead>
                                  <tbody>
                                    {repo.files.map((file) => (
                                      <tr key={file.path}>
                                        <td className="drive-cache-file-path mono">
                                          <FileIcon size={12} aria-hidden="true" />
                                          <span>{file.path}</span>
                                        </td>
                                        <td className="num mono">
                                          {formatBytes(file.bytes, t.locale)}
                                        </td>
                                        <td className="num">
                                          {formatDateTime(file.modified, t.locale) ?? '—'}
                                        </td>
                                      </tr>
                                    ))}
                                  </tbody>
                                </table>
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </>
          )}
        </>
      )}

      {trashTarget && (
        <div
          className="modal-backdrop"
          onClick={() => {
            if (!trashing) {
              setTrashTarget(null);
              setTrashError(null);
            }
          }}
        >
          <div
            ref={modalRef}
            tabIndex={-1}
            role="dialog"
            aria-modal="true"
            aria-labelledby="drive-cache-trash-title"
            className="modal-card machines-confirm drive-cache-confirm"
            data-testid="drive-cache-trash-modal"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-header">
              <h3 id="drive-cache-trash-title" className="machines-confirm-title">
                <AlertTriangle size={16} aria-hidden="true" />
                <span>{dc.trashModalTitle}</span>
              </h3>
            </div>
            <div className="modal-body">
              <p>
                {dc.trashModalBody
                  .replace('{repo}', trashTarget.repo_id)
                  .replace('{size}', formatBytes(trashTarget.bytes, t.locale))
                  .replace('{files}', dc.fileCount.replace('{count}', String(trashTarget.files.length)))}
              </p>
              {trashTarget.slug !== trashTarget.repo_id && (
                <p className="drive-cache-confirm-slug mono">{trashTarget.slug}</p>
              )}
              <p className="modal-warn" data-testid="drive-cache-redownload-warning">
                {dc.trashRedownloadWarning}
              </p>
              {trashError && (
                <div
                  className="service-error-box"
                  role="alert"
                  data-testid="drive-cache-trash-error"
                >
                  {trashError}
                </div>
              )}
            </div>
            <div className="modal-footer machines-confirm-actions">
              <button
                type="button"
                className="btn btn-sm"
                disabled={trashing}
                data-testid="drive-cache-trash-cancel"
                onClick={() => {
                  setTrashTarget(null);
                  setTrashError(null);
                }}
              >
                {dc.trashCancel}
              </button>
              <button
                type="button"
                className="btn btn-sm btn-danger"
                disabled={trashing}
                data-testid="drive-cache-trash-confirm"
                onClick={() => void handleConfirmTrash()}
              >
                {trashing ? (
                  <Loader2 size={13} className="spin" aria-hidden="true" />
                ) : (
                  <Trash2 size={13} aria-hidden="true" />
                )}
                <span>{trashing ? dc.trashing : dc.trashConfirm}</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
