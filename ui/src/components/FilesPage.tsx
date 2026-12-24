import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowRight,
  ArrowUp,
  CheckSquare,
  Cloud,
  File as FileIcon,
  Folder,
  HardDrive,
  RefreshCw,
  Server,
  Square,
  Upload,
} from 'lucide-react';
import type {
  AppConfig,
  FileEntryDto,
  LedgerJob,
  ServiceId,
  ServiceRuntimeState,
  TransferRequest,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import {
  cancelFileTransfer,
  listDriveFiles,
  listLocalFiles,
  listVmFiles,
  startFileTransfer,
} from '../api/files';
import { listJobsLedger, retryJob } from '../api/insights';
import {
  basename,
  buildTransferRequest,
  formatFileSize,
  splitVmTarget,
  supportsTarget,
  targetPresetDir,
  type SourceKind,
  type TargetKind,
  type TargetPreset,
} from '../lib/fileTransfer';

const SERVICES: ServiceId[] = ['qwen_vl', 'flux', 'tts_tr', 'blender'];

interface FilesPageProps {
  config: AppConfig;
  services: Record<ServiceId, ServiceRuntimeState>;
  t: Translations;
}

function sourceIcon(kind: SourceKind) {
  if (kind === 'drive') return <Cloud size={14} />;
  if (kind === 'vm') return <Server size={14} />;
  return <HardDrive size={14} />;
}

export const FilesPage: React.FC<FilesPageProps> = ({ config, services, t }) => {
  const copy = t.files;
  const [sourceKind, setSourceKind] = useState<SourceKind>('local');
  const [sourceService, setSourceService] = useState<ServiceId>('qwen_vl');
  const [sourceRoot, setSourceRoot] = useState('workspace');
  const [localPath, setLocalPath] = useState('');
  const [drivePath, setDrivePath] = useState('');
  const [vmPrefix, setVmPrefix] = useState('');
  const [entries, setEntries] = useState<FileEntryDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [dragged, setDragged] = useState<FileEntryDto | null>(null);

  const [targetKind, setTargetKind] = useState<TargetKind>('vm');
  const [targetService, setTargetService] = useState<ServiceId>('qwen_vl');
  const [targetPreset, setTargetPreset] = useState<TargetPreset>('inputs');
  const [targetDir, setTargetDir] = useState(() => targetPresetDir(config, 'inputs'));
  const [localDir, setLocalDir] = useState('');
  const [driveFolder, setDriveFolder] = useState(config.file_targets?.drive_folder ?? '');

  const [transfers, setTransfers] = useState<LedgerJob[]>([]);
  const [busy, setBusy] = useState(false);

  const refreshTransfers = useCallback(async () => {
    try {
      const all = await listJobsLedger(undefined, undefined, 100);
      setTransfers((all ?? []).filter((job) => job.kind === 'transfer'));
    } catch {
      // Queue refresh failures stay silent; the next poll retries.
    }
  }, []);

  useEffect(() => {
    void refreshTransfers();
    const timer = setInterval(() => void refreshTransfers(), 1500);
    return () => clearInterval(timer);
  }, [refreshTransfers]);

  const fetchEntries = async (override?: { local?: string; drive?: string; vm?: string }) => {
    setLoading(true);
    setError(null);
    setSelected(new Set());
    try {
      let listed;
      if (sourceKind === 'local') {
        listed = await listLocalFiles(override?.local ?? localPath);
      } else if (sourceKind === 'drive') {
        listed = await listDriveFiles(override?.drive ?? drivePath);
      } else {
        listed = await listVmFiles(sourceService, sourceRoot, override?.vm ?? vmPrefix);
      }
      setEntries(listed?.entries ?? []);
    } catch (err) {
      setEntries([]);
      setError(formatUserError(err, t));
    } finally {
      setLoading(false);
    }
  };

  const loadEntries = () => fetchEntries();

  const currentPath =
    sourceKind === 'local' ? localPath : sourceKind === 'drive' ? drivePath : vmPrefix;

  const parentPath = (value: string): string => {
    const trimmed = value.trim().replace(/\/+$/, '');
    if (!trimmed) return '';
    const idx = trimmed.lastIndexOf('/');
    if (idx < 0) return '';
    if (idx === 0) return '/';
    return trimmed.slice(0, idx);
  };

  const openFolder = (entry: FileEntryDto) => {
    if (entry.kind !== 'dir') return;
    if (sourceKind === 'local') {
      setLocalPath(entry.path);
      void fetchEntries({ local: entry.path });
    } else if (sourceKind === 'drive') {
      setDrivePath(entry.path);
      void fetchEntries({ drive: entry.path });
    } else {
      setVmPrefix(entry.path);
      void fetchEntries({ vm: entry.path });
    }
  };

  const goUp = () => {
    const parent = parentPath(currentPath);
    if (sourceKind === 'local') {
      setLocalPath(parent);
      void fetchEntries({ local: parent });
    } else if (sourceKind === 'drive') {
      setDrivePath(parent);
      void fetchEntries({ drive: parent });
    } else {
      setVmPrefix(parent);
      void fetchEntries({ vm: parent });
    }
  };

  const saveToDrive = async (entry: FileEntryDto) => {
    if (sourceKind !== 'vm' || entry.kind !== 'file') return;
    const request = buildTransferRequest(entry, 'vm', sourceService, sourceRoot, {
      targetKind: 'drive',
      targetService,
      targetDir,
      localDir,
      driveFolder,
    });
    if (typeof request === 'string') {
      setError(request);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await startFileTransfer(request);
      await refreshTransfers();
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(false);
    }
  };

  const visibleEntries = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((entry) => entry.name.toLowerCase().includes(q));
  }, [entries, search]);

  const toggleSelected = (path: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const runTransfers = async (batch: FileEntryDto[]) => {
    if (batch.length === 0) {
      setError(copy.errorSelectTarget);
      return;
    }
    if (sourceKind === 'vm' && targetKind === 'vm') {
      setError(copy.errorSelectTarget);
      return;
    }
    if (targetKind === 'vm' && services[targetService]?.status !== 'running') {
      setError(copy.serviceNotRunning);
      return;
    }
    setError(null);
    setBusy(true);
    try {
      for (const entry of batch) {
        const request = buildTransferRequest(entry, sourceKind, sourceService, sourceRoot, {
          targetKind,
          targetService,
          targetDir,
          localDir,
          driveFolder,
        });
        if (typeof request === 'string') {
          setError(request);
          continue;
        }
        await startFileTransfer(request as TransferRequest);
      }
      setSelected(new Set());
      await refreshTransfers();
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(false);
    }
  };

  const transferSelected = () => {
    const batch = visibleEntries.filter((entry) => selected.has(entry.path) && entry.kind === 'file');
    void runTransfers(batch);
  };

  const handleTargetPreset = (preset: TargetPreset) => {
    setTargetPreset(preset);
    setTargetDir(targetPresetDir(config, preset));
  };

  const handleDrop = (event: React.DragEvent) => {
    event.preventDefault();
    const entry = dragged;
    setDragged(null);
    if (entry) void runTransfers([entry]);
  };

  const handleCancel = async (jobId: string) => {
    try {
      await cancelFileTransfer(jobId);
      await refreshTransfers();
    } catch (err) {
      setError(formatUserError(err, t));
    }
  };

  const handleRetry = async (jobId: string) => {
    try {
      await retryJob(jobId);
      await refreshTransfers();
    } catch (err) {
      setError(formatUserError(err, t));
    }
  };

  const targetVmPreview = splitVmTarget(targetDir, 'file.ext');

  return (
    <div className="files-page" data-testid="files-page">
      <div className="section-header">
        <h2>{copy.title}</h2>
        <p style={{ color: 'var(--text-muted)', fontSize: 13 }}>{copy.hint}</p>
      </div>

      {error && (
        <div role="alert" className="files-error">
          {error}
        </div>
      )}

      <div className="files-panes">
        <div className="card files-pane" data-testid="files-source-pane">
          <div className="files-tabs" role="tablist" aria-label={copy.title}>
            {(['local', 'drive', 'vm'] as SourceKind[]).map((kind) => (
              <button
                key={kind}
                type="button"
                role="tab"
                aria-selected={sourceKind === kind}
                data-testid={`files-source-${kind}`}
                className={`files-tab ${sourceKind === kind ? 'active' : ''}`}
                onClick={() => {
                  setSourceKind(kind);
                  setEntries([]);
                  setSelected(new Set());
                  setError(null);
                }}
              >
                {sourceIcon(kind)}
                {copy.source[kind]}
              </button>
            ))}
          </div>

          {sourceKind === 'vm' && (
            <div className="files-inline-fields">
              <div className="field">
                <label>{copy.serviceLabel}</label>
                <select
                  className="input"
                  aria-label={copy.serviceLabel}
                  value={sourceService}
                  onChange={(e) => setSourceService(e.target.value as ServiceId)}
                >
                  {SERVICES.map((svc) => (
                    <option key={svc} value={svc}>
                      {t.services[svc].title}
                    </option>
                  ))}
                </select>
              </div>
              <div className="field">
                <label>{copy.rootLabel}</label>
                <select
                  className="input"
                  aria-label={copy.rootLabel}
                  value={sourceRoot}
                  onChange={(e) => setSourceRoot(e.target.value)}
                >
                  <option value="workspace">{copy.rootWorkspace}</option>
                  <option value="outputs">{copy.rootOutputs}</option>
                </select>
              </div>
            </div>
          )}

          <div className="field">
            <label>
              {sourceKind === 'local'
                ? copy.localPath
                : sourceKind === 'drive'
                  ? copy.drivePath
                  : copy.vmPath}
            </label>
            <div className="files-path-row">
              <input
                className="input"
                aria-label={
                  sourceKind === 'local'
                    ? copy.localPath
                    : sourceKind === 'drive'
                      ? copy.drivePath
                      : copy.vmPath
                }
                value={
                  sourceKind === 'local' ? localPath : sourceKind === 'drive' ? drivePath : vmPrefix
                }
                onChange={(e) => {
                  const value = e.target.value;
                  if (sourceKind === 'local') setLocalPath(value);
                  else if (sourceKind === 'drive') setDrivePath(value);
                  else setVmPrefix(value);
                }}
                placeholder={sourceKind === 'local' ? '/Users/me/data' : sourceKind === 'drive' ? 'colab-dashboard' : 'inputs'}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void loadEntries();
                }}
              />
              <button
                type="button"
                className="btn btn-sm"
                data-testid="files-up"
                aria-label={copy.up}
                title={copy.up}
                disabled={loading || !currentPath.trim()}
                onClick={goUp}
              >
                <ArrowUp size={13} />
              </button>
              <button
                type="button"
                className="btn btn-sm"
                data-testid="files-load"
                disabled={loading}
                onClick={() => void loadEntries()}
              >
                <RefreshCw size={13} />
                {copy.load}
              </button>
            </div>
          </div>

          <input
            className="input"
            aria-label={copy.searchPlaceholder}
            placeholder={copy.searchPlaceholder}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            data-search-input
          />

          <div className="files-entry-list" data-testid="files-entry-list">
            {!loading && visibleEntries.length === 0 ? (
              <div className="files-empty">{copy.empty}</div>
            ) : (
              visibleEntries.map((entry) => {
                const isFile = entry.kind === 'file';
                const isSelected = selected.has(entry.path);
                return (
                  <div
                    key={entry.path}
                    className={`files-entry ${isSelected ? 'selected' : ''}`}
                    data-testid={`files-entry-${entry.name}`}
                    draggable={isFile}
                    onDragStart={(e) => {
                      if (!isFile) return;
                      e.dataTransfer.setData('text/plain', entry.path);
                      setDragged(entry);
                    }}
                    onDragEnd={() => setDragged(null)}
                  >
                    <button
                      type="button"
                      className="files-check"
                      aria-label={entry.name}
                      disabled={!isFile}
                      onClick={() => toggleSelected(entry.path)}
                    >
                      {isSelected ? <CheckSquare size={14} /> : <Square size={14} />}
                    </button>
                    {entry.kind === 'dir' ? <Folder size={14} /> : <FileIcon size={14} />}
                    <span className="files-entry-name">{entry.name}</span>
                    {entry.kind === 'dir' && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        data-testid={`files-open-${entry.name}`}
                        aria-label={`${copy.openFolder}: ${entry.name}`}
                        title={copy.openFolder}
                        onClick={() => openFolder(entry)}
                      >
                        <ArrowRight size={12} />
                      </button>
                    )}
                    {sourceKind === 'vm' && isFile && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        data-testid={`files-save-drive-${entry.name}`}
                        aria-label={`${copy.saveToDrive}: ${entry.name}`}
                        title={copy.saveToDrive}
                        disabled={busy}
                        onClick={() => void saveToDrive(entry)}
                      >
                        <Cloud size={13} />
                      </button>
                    )}
                    <span className="files-entry-meta">{formatFileSize(entry.size)}</span>
                  </div>
                );
              })
            )}
          </div>
        </div>

        <div className="card files-pane" data-testid="files-target-pane">
          <div className="files-tabs" role="tablist" aria-label={copy.destination}>
            {(['vm', 'local', 'drive'] as TargetKind[]).map((kind) => (
              <button
                key={kind}
                type="button"
                role="tab"
                aria-selected={targetKind === kind}
                data-testid={`files-target-${kind}`}
                className={`files-tab ${targetKind === kind ? 'active' : ''}`}
                disabled={!supportsTarget(sourceKind, kind)}
                onClick={() => setTargetKind(kind)}
              >
                {copy.target[kind]}
              </button>
            ))}
          </div>

          {targetKind === 'vm' && (
            <>
              <div className="files-inline-fields">
                <div className="field">
                  <label>{copy.serviceLabel}</label>
                  <select
                    className="input"
                    aria-label={`${copy.serviceLabel} ${copy.destination}`}
                    value={targetService}
                    onChange={(e) => setTargetService(e.target.value as ServiceId)}
                  >
                    {SERVICES.map((svc) => (
                      <option key={svc} value={svc}>
                        {t.services[svc].title}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="field">
                  <label>{copy.destination}</label>
                  <select
                    className="input"
                    aria-label={copy.destination}
                    value={targetPreset}
                    onChange={(e) => handleTargetPreset(e.target.value as TargetPreset)}
                  >
                    <option value="inputs">{copy.presetInputs}</option>
                    <option value="models">{copy.presetModels}</option>
                    <option value="outputs">{copy.presetOutputs}</option>
                    <option value="custom">{copy.presetCustom}</option>
                  </select>
                </div>
              </div>
              <div className="field">
                <label>{copy.vmPath}</label>
                <input
                  className="input"
                  aria-label={`${copy.destination} ${copy.vmPath}`}
                  value={targetDir}
                  onChange={(e) => {
                    setTargetPreset('custom');
                    setTargetDir(e.target.value);
                  }}
                />
                <span className="files-hint">
                  {copy.rootLabel}: {targetVmPreview.root} · {entryPathPreview(targetDir)}
                </span>
              </div>
              {services[targetService]?.status !== 'running' && (
                <div className="files-hint files-warning">{copy.serviceNotRunning}</div>
              )}
            </>
          )}

          {targetKind === 'local' && (
            <div className="field">
              <label>{copy.localPath}</label>
              <input
                className="input"
                aria-label={`${copy.destination} ${copy.localPath}`}
                value={localDir}
                onChange={(e) => setLocalDir(e.target.value)}
                placeholder="/Users/me/downloads"
              />
              <span className="files-hint">{copy.localTargetHint}</span>
            </div>
          )}

          {targetKind === 'drive' && (
            <div className="field">
              <label>{copy.driveFolderLabel}</label>
              <input
                className="input"
                aria-label={copy.driveFolderLabel}
                value={driveFolder}
                onChange={(e) => setDriveFolder(e.target.value)}
                placeholder={config.file_targets?.drive_folder ?? ''}
              />
              <span className="files-hint">{copy.driveTargetHint}</span>
            </div>
          )}

          <div
            className={`files-dropzone ${dragged ? 'active' : ''}`}
            data-testid="files-dropzone"
            onDragOver={(e) => e.preventDefault()}
            onDrop={handleDrop}
          >
            <Upload size={16} />
            <span>{copy.dropHint}</span>
          </div>

          <div className="files-actions">
            <span className="files-hint">
              {copy.selectedCount.replace('{count}', String(selected.size))}
            </span>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              data-testid="files-transfer-selected"
              disabled={busy || selected.size === 0}
              onClick={transferSelected}
            >
              <ArrowRight size={13} />
              {copy.transferSelected}
            </button>
          </div>
        </div>
      </div>

      <div className="card files-queue" data-testid="files-queue" aria-live="polite">
        <div className="files-queue-header">
          <h3 style={{ fontSize: 15 }}>{copy.transferQueue}</h3>
          <button
            type="button"
            className="btn btn-sm"
            data-testid="files-queue-refresh"
            onClick={() => void refreshTransfers()}
          >
            <RefreshCw size={13} />
            {copy.refresh}
          </button>
        </div>
        {transfers.length === 0 ? (
          <div className="files-empty">{copy.queueEmpty}</div>
        ) : (
          transfers.map((job) => {
            const req = (job.request ?? {}) as Partial<TransferRequest>;
            const label = req.source_path ? basename(req.source_path) : job.id;
            const running = job.status === 'running' || job.status === 'queued';
            const retryable = ['failed', 'cancelled', 'interrupted', 'needs_attention'].includes(
              job.status
            );
            return (
              <div
                key={job.id}
                className="files-queue-row"
                data-testid={`files-queue-row-${job.id}`}
              >
                <div className="files-queue-main">
                  <strong>{label}</strong>
                  <span className="files-hint">
                    {req.source_kind} → {req.target_kind}
                    {req.service ? ` (${req.service})` : ''}
                  </span>
                  {job.error && <span className="files-error-inline">{job.error}</span>}
                  {typeof job.progress === 'number' && running && (
                    <div className="files-progress">
                      <div
                        className="files-progress-bar"
                        style={{ width: `${Math.round(job.progress * 100)}%` }}
                      />
                    </div>
                  )}
                </div>
                <span className={`files-status files-status-${job.status}`}>
                  {t.jobs.ledgerStatus[job.status] ?? job.status}
                </span>
                {running && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid={`files-cancel-${job.id}`}
                    onClick={() => void handleCancel(job.id)}
                  >
                    {copy.cancel}
                  </button>
                )}
                {retryable && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid={`files-retry-${job.id}`}
                    onClick={() => void handleRetry(job.id)}
                  >
                    {t.jobs.ledgerRetry}
                  </button>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};

function entryPathPreview(dir: string): string {
  return splitVmTarget(dir, 'file.ext').path;
}
