import { errorText } from '../../api/backendError';
import React, { useEffect, useState } from 'react';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  ChevronDown,
  ExternalLink,
  Eye,
  EyeOff,
  Folder,
  HardDrive,
  KeyRound,
  Link2,
  ListChecks,
  Pencil,
  RefreshCw,
  Save,
} from 'lucide-react';
import type {
  AppConfig,
  ColabAccountSummary,
  DriveCacheSummary,
  DriveConnectionState,
  DriveStatus,
} from '../../types/api';
import type { Translations } from '../../i18n/translations';
import {
  cancelDesktopDriveAuth,
  clearPersistentDrive,
  inspectDriveCache,
  openExternalUrl,
  setupPersistentDrive,
} from '../../api/tauri';
import { formatStatusMessage, formatUserError } from '../../i18n/errorMessages';
import { useCopyFeedback } from '../../lib/useCopyFeedback';
import { CopyIcon, copyLabel } from '../CopyIcon';
import { formatNumber } from '../../lib/format';

const tabs = ['drive', 'hf', 'review'] as const;
type Tab = (typeof tabs)[number];
const tokenUrl = 'https://huggingface.co/settings/tokens';

interface DriveCacheSectionProps {
  draft: AppConfig;
  setDraft: React.Dispatch<React.SetStateAction<AppConfig>>;
  config: AppConfig;
  driveState?: DriveConnectionState;
  accounts: ColabAccountSummary[];
  activeAccountId: string | null;
  activeVms: number;
  t: Translations;
  visible: boolean;
  request: { focusToken?: boolean } | null;
  onSave: () => Promise<void>;
  saving: boolean;
  saved: boolean;
  onConnectDrive?: () => Promise<DriveConnectionState | void>;
  onConfirmDriveAuth?: () => Promise<DriveConnectionState | void>;
  onOpenDriveCachePage?: () => void;
}

export const DriveCacheSection: React.FC<DriveCacheSectionProps> = ({
  draft,
  setDraft,
  config,
  driveState,
  accounts,
  activeAccountId,
  activeVms,
  t,
  visible,
  request,
  onSave,
  saving,
  saved,
  onConnectDrive,
  onConfirmDriveAuth,
  onOpenDriveCachePage,
}) => {
  const [showHfToken, setShowHfToken] = useState(false);
  const [showClientSecret, setShowClientSecret] = useState(false);
  const [activeTab, setActiveTab] = useState<Tab>(() => (request?.focusToken ? 'hf' : 'drive'));
  const [advanced, setAdvanced] = useState(false);
  const w = t.settings.wizard;
  const tabLabels = { drive: 'Google Drive', hf: 'Hugging Face', review: w.review };
  const step = tabs.indexOf(activeTab);
  const selectTab = (tab: Tab) => {
    setShowClientSecret(false);
    setShowHfToken(false);
    setActiveTab(tab);
    setAdvanced(false);
  };

  useEffect(() => {
    if (!visible || saved) {
      setShowClientSecret(false);
      setShowHfToken(false);
    }
  }, [visible, saved]);

  useEffect(() => {
    if (!request?.focusToken) return;
    selectTab('hf');
    const frame = requestAnimationFrame(() => document.getElementById('drive-hf-token')?.focus());
    return () => cancelAnimationFrame(frame);
  }, [request]);

  const moveTo = (target: Tab) => {
    selectTab(target);
    document.getElementById('drive-tab-' + target)?.focus();
  };
  const navigateTabs = (event: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
    let next: number;
    switch (event.key) {
      case 'ArrowLeft':
        next = (index + tabs.length - 1) % tabs.length;
        break;
      case 'ArrowRight':
        next = (index + 1) % tabs.length;
        break;
      case 'Home':
        next = 0;
        break;
      case 'End':
        next = tabs.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    moveTo(tabs[next]);
  };
  const [driveBusy, setDriveBusy] = useState(false);
  const [driveActionError, setDriveActionError] = useState<string | null>(null);
  const [cacheSummary, setCacheSummary] = useState<DriveCacheSummary | null>(null);
  const [cacheBusy, setCacheBusy] = useState(false);
  const [authPhase, setAuthPhase] = useState<'waiting' | 'finishing' | null>(null);
  const [desktopError, setDesktopError] = useState<string | null>(null);
  const desktopBusy = cacheBusy || authPhase !== null;

  const { copy, statusFor } = useCopyFeedback();
  const authUrl = driveState?.drive_status === 'auth_required' ? driveState.drive_auth_url : null;
  const effectiveDriveStatus: DriveStatus = driveState?.drive_status ?? 'disabled';

  useEffect(() => {
    if (
      driveState?.drive_status === 'mounted' ||
      driveState?.drive_status === 'configured' ||
      driveState?.drive_status === 'disabled'
    ) {
      setDriveActionError(null);
    }
  }, [driveState?.drive_status]);

  useEffect(() => {
    setDriveActionError(null);
  }, [driveState?.drive_error]);

  useEffect(() => {
    if (!config.use_drive_cache || !draft.use_drive_cache) {
      setDriveActionError(null);
    }
    if (!draft.use_drive_cache) {
      setCacheSummary(null);
    }
  }, [config.use_drive_cache, draft.use_drive_cache]);

  const handleConnectDrive = async () => {
    if (!onConnectDrive) return;
    setDriveBusy(true);
    setDriveActionError(null);
    try {
      await onConnectDrive();
    } catch (err) {
      setDriveActionError(formatUserError(err, t));
    } finally {
      setDriveBusy(false);
    }
  };

  const handleConfirmDriveAuth = async () => {
    if (!onConfirmDriveAuth) return;
    setDriveBusy(true);
    setDriveActionError(null);
    try {
      await onConfirmDriveAuth();
    } catch (err) {
      setDriveActionError(formatUserError(err, t));
    } finally {
      setDriveBusy(false);
    }
  };

  const handleInspectDriveCache = async () => {
    setCacheBusy(true);
    setDesktopError(null);
    setCacheSummary(null);
    try {
      setCacheSummary(await inspectDriveCache());
    } catch (err) {
      setDesktopError(`${t.settings.driveCacheReadFailed} ${formatUserError(err, t)}`);
    } finally {
      setCacheBusy(false);
    }
  };

  const handleSetupDesktopDrive = async () => {
    setAuthPhase('waiting');
    setDesktopError(null);
    setCacheSummary(null);
    try {
      await setupPersistentDrive();
    } catch (err) {
      if (errorText(err) !== 'Desktop Drive OAuth cancelled') setDesktopError(formatUserError(err, t));
      return;
    } finally {
      setAuthPhase(null);
    }
    if (draft.use_drive_cache) await handleInspectDriveCache();
  };

  const handleCancelDesktop = async () => {
    try {
      if (!(await cancelDesktopDriveAuth())) {
        setAuthPhase((phase) => phase === 'waiting' ? 'finishing' : phase);
      }
    } catch (err) {
      setDesktopError(formatUserError(err, t));
    }
  };

  const handleClearDesktopDrive = async () => {
    setCacheBusy(true);
    setDesktopError(null);
    try {
      await clearPersistentDrive();
      setCacheSummary(null);
    } catch (err) {
      setDesktopError(formatUserError(err, t));
    } finally {
      setCacheBusy(false);
    }
  };

  const formatCacheBytes = (bytes: number): string => {
    if (bytes >= 1024 ** 3) return `${formatNumber(bytes / 1024 ** 3, t.locale, 2)} GB`;
    if (bytes >= 1024 ** 2) return `${formatNumber(bytes / 1024 ** 2, t.locale, 1)} MB`;
    if (bytes >= 1024) return `${formatNumber(bytes / 1024, t.locale, 0)} KB`;
    return `${bytes} B`;
  };

  const clean = (v: string | null | undefined) => v?.trim() || null;
  const draftClientId = clean(draft.drive_client_id);
  const draftClientSecret = clean(draft.drive_client_secret);
  const savedClientId = clean(config.drive_client_id);
  const clientDirty =
    draftClientId !== savedClientId || draftClientSecret !== clean(config.drive_client_secret);
  const desktopConfigured = driveState?.drive_persistent_configured === true;
  const reauthNeeded = !clientDirty && driveState?.drive_client_reauth_needed === true;
  const showDesktopConnect = !desktopConfigured || reauthNeeded || clientDirty;
  const clientInUse =
    !clientDirty &&
    savedClientId !== null &&
    desktopConfigured &&
    driveState?.drive_client_reauth_needed !== true;

  const activeAcct = accounts.find((a) => a.id === activeAccountId) ?? accounts[0];
  const driveEmail = driveState?.drive_account_email ?? activeAcct?.email ?? null;
  const cacheGb = driveState?.drive_cache_used_gb;
  const usedGb = driveState?.drive_used_gb;
  const totalGb = driveState?.drive_total_gb;
  const storageParts: string[] = [];
  if (cacheGb != null && Number.isFinite(cacheGb)) {
    storageParts.push(`${t.settings.driveCacheLabel} ${formatNumber(cacheGb, t.locale, 1)} GB`);
  }
  if (usedGb != null && totalGb != null && totalGb > 0) {
    storageParts.push(
      `Drive ${formatNumber(usedGb, t.locale, 1)} / ${formatNumber(totalGb, t.locale, 0)} GB`
    );
  }

  return (
    <div className="card" id="settings-drive-card">
      <div className="access-steps" role="tablist" aria-label={t.settings.hfDriveSection}>
        {tabs.map((tab, index) => (
          <React.Fragment key={tab}>
            {index > 0 && <i aria-hidden="true" />}
            <button
              type="button"
              id={`drive-tab-${tab}`}
              role="tab"
              aria-selected={activeTab === tab}
              aria-current={activeTab === tab ? 'step' : undefined}
              aria-controls={`drive-panel-${tab}`}
              tabIndex={activeTab === tab ? 0 : -1}
              onClick={() => selectTab(tab)}
              onKeyDown={(event) => navigateTabs(event, index)}
            >
              <span aria-hidden="true">{index + 1}</span>
              {tabLabels[tab]}
            </button>
          </React.Fragment>
        ))}
      </div>

      <div className="access-content">
        {authUrl && (
          <div className="drive-auth-box" data-testid="drive-auth-box">
            <p className="drive-auth-prompt">{t.settings.driveAuthPrompt}</p>
            {driveState?.drive_auth_auto_detect === 'checking' && (
              <p className="drive-inline-hint" data-testid="settings-drive-auth-auto-checking">
                {t.drive.authAutoChecking}
              </p>
            )}
            {driveState?.drive_auth_auto_detect === 'manual_only' && (
              <p className="drive-inline-hint" data-testid="settings-drive-auth-manual-fallback">
                {t.drive.authManualFallback}
              </p>
            )}
            <div className="drive-auth-actions">
              <a
                href={authUrl}
                onClick={(e) => {
                  e.preventDefault();
                  void openExternalUrl(authUrl);
                }}
                className="btn btn-sm"
              >
                <ExternalLink size={13} />
                {t.drive.openUrl}
              </a>
              <button type="button" className="btn btn-sm" onClick={() => void copy(authUrl)}>
                <CopyIcon status={statusFor()} t={t} />
                {copyLabel(statusFor(), t.settings.driveCopyUrl, t.drive.copiedUrl, t)}
              </button>
              {onConfirmDriveAuth && (
                <button
                  type="button"
                  className="btn btn-sm btn-success"
                  disabled={driveBusy}
                  onClick={handleConfirmDriveAuth}
                >
                  <Check size={13} />
                  {t.settings.driveConfirmAuth}
                </button>
              )}
            </div>
          </div>
        )}

        {(driveActionError || driveState?.drive_error) && (
          <div role="alert" className="service-error-box" data-testid="drive-error-box">
            <div>{driveActionError ?? formatStatusMessage(driveState?.drive_error, t)}</div>
            <div className="service-error-hint">{t.drive.settingsErrorHint}</div>
          </div>
        )}

        <div
          role="tabpanel"
          id="drive-panel-hf"
          aria-labelledby="drive-tab-hf"
          hidden={activeTab !== 'hf'}
        >
          <div className="access-heading">
            <KeyRound size={21} aria-hidden="true" />
            <div>
              <h3>{w.hfTitle}</h3>
              <p>{w.hfHelp}</p>
            </div>
          </div>
          <div className="field">
            <label htmlFor="drive-hf-token">{t.settings.hfToken}</label>
            <div style={{ display: 'flex', gap: 6 }}>
              <input
                id="drive-hf-token"
                autoComplete="off"
                spellCheck={false}
                className="input"
                type={showHfToken ? 'text' : 'password'}
                value={draft.hf_token ?? ''}
                onChange={(e) => setDraft((p) => ({ ...p, hf_token: e.target.value }))}
                placeholder={t.settings.hfTokenPlaceholder}
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
              />
              <button
                type="button"
                className="btn btn-icon"
                aria-label={showHfToken ? t.settings.hideKey : t.settings.showKey}
                onClick={() => setShowHfToken((v) => !v)}
              >
                {showHfToken ? <EyeOff size={15} /> : <Eye size={15} />}
              </button>
            </div>
          </div>
          <a
            className="access-token-link"
            href={tokenUrl}
            onClick={(event) => {
              event.preventDefault();
              void openExternalUrl(tokenUrl);
            }}
          >
            {w.getToken} <ExternalLink size={13} />
          </a>
        </div>

        <div
          role="tabpanel"
          id="drive-panel-drive"
          aria-labelledby="drive-tab-drive"
          hidden={activeTab !== 'drive'}
        >
          <div className="access-heading">
            <HardDrive size={21} aria-hidden="true" />
            <div>
              <h3>{t.settings.useDriveCache}</h3>
              <p>{w.driveHelp}</p>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={draft.use_drive_cache}
              aria-label={t.settings.useDriveCache}
              className={`switch ${draft.use_drive_cache ? 'on' : ''}`}
              onClick={() => setDraft((p) => ({ ...p, use_drive_cache: !p.use_drive_cache }))}
            />
          </div>

          <div className="drive-status-row">
            <span
              className={`drive-status-badge ${effectiveDriveStatus}`}
              role="status"
              aria-label={t.settings.driveStatusLabel}
              data-testid="drive-status-badge"
            >
              {t.settings.driveStatusText[effectiveDriveStatus]}
            </span>
            {draft.use_drive_cache && onConnectDrive && !(authUrl && onConfirmDriveAuth) && (
              <button
                type="button"
                className="btn btn-sm"
                disabled={driveBusy || effectiveDriveStatus === 'mounting'}
                onClick={handleConnectDrive}
              >
                <Link2 size={13} />
                {effectiveDriveStatus === 'error'
                  ? t.settings.driveRetry
                  : effectiveDriveStatus === 'mounted'
                    ? t.settings.driveVerify
                    : t.settings.driveConnect}
              </button>
            )}
          </div>
          {draft.use_drive_cache && !config.use_drive_cache ? (
            <p className="drive-inline-hint" data-testid="drive-unsaved-hint">
              {t.drive.saveFirstHint}
            </p>
          ) : draft.use_drive_cache &&
            activeVms === 0 &&
            (effectiveDriveStatus === 'configured' || effectiveDriveStatus === 'disabled') ? (
            <p className="drive-inline-hint" data-testid="drive-no-vm-hint">
              {t.drive.noVmHint}
            </p>
          ) : (
            draft.use_drive_cache &&
            !authUrl &&
            effectiveDriveStatus !== 'error' && (
              <p className="drive-inline-hint">{t.settings.driveConsentHint}</p>
            )
          )}

          {(driveEmail || storageParts.length > 0) && (
            <dl className="drive-account-meta" data-testid="drive-account-storage-meta">
              {driveEmail && (
                <>
                  <dt>{t.settings.driveAccountLabel}</dt>
                  <dd>{driveEmail}</dd>
                </>
              )}
              {storageParts.length > 0 && (
                <>
                  <dt>{t.settings.driveStorageLabel}</dt>
                  <dd>{storageParts.join(' · ')}</dd>
                </>
              )}
            </dl>
          )}
          <div className="field">
            <label htmlFor="drive-cache-path">{t.settings.driveCachePath}</label>
            <input
              id="drive-cache-path"
              className="input"
              disabled={!draft.use_drive_cache}
              value={draft.drive_cache_path}
              onChange={(e) => setDraft((p) => ({ ...p, drive_cache_path: e.target.value }))}
              style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
            />
          </div>

          <div
            className="drive-desktop-cache"
            data-testid="drive-desktop-cache-manager"
            style={{
              marginTop: 12,
              padding: '10px 12px',
              borderRadius: 8,
              border: '1px solid var(--border)',
              background: 'var(--bg-subtle, rgba(255,255,255,0.02))',
            }}
          >
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 8,
                flexWrap: 'wrap',
              }}
            >
              <div>
                <strong style={{ fontSize: 13 }}>{t.settings.driveDesktopCacheTitle}</strong>
                <p role="status" className="drive-inline-hint" style={{ margin: '2px 0 0' }}>
                  {authPhase === 'waiting' ? t.settings.driveDesktopWaiting
                    : authPhase === 'finishing' ? t.settings.driveDesktopFinishing
                    : desktopConfigured ? t.settings.drivePersistentReady : t.settings.driveDesktopOffline}
                </p>
              </div>
              <div className="drive-auth-actions" style={{ marginTop: 0 }}>
                {authPhase === 'waiting' && (
                  <button type="button" className="btn btn-sm" onClick={() => void handleCancelDesktop()}>
                    {t.settings.driveDesktopCancel}
                  </button>
                )}
                {showDesktopConnect && !authPhase && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={desktopBusy || clientDirty}
                    title={clientDirty ? t.settings.driveClientSaveFirst : undefined}
                    data-testid="drive-desktop-connect"
                    onClick={() => void handleSetupDesktopDrive()}
                  >
                    <Link2 size={13} />
                    {desktopConfigured
                      ? t.settings.driveDesktopCacheReconnect
                      : t.settings.driveDesktopCacheConnect}
                  </button>
                )}
                {desktopConfigured && (
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    disabled={desktopBusy}
                    data-testid="drive-desktop-disconnect"
                    onClick={() => void handleClearDesktopDrive()}
                  >
                    {t.settings.drivePersistentClear}
                  </button>
                )}
                {draft.use_drive_cache && desktopConfigured && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={desktopBusy}
                    data-testid="drive-desktop-cache-inspect"
                    onClick={() => void handleInspectDriveCache()}
                  >
                    <RefreshCw size={13} className={cacheBusy ? 'spin' : undefined} />
                    {cacheBusy
                      ? t.settings.driveDesktopCacheRefreshing
                      : t.settings.driveDesktopCacheInspect}
                  </button>
                )}
                {draft.use_drive_cache && onOpenDriveCachePage && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid="settings-open-drive-cache-btn"
                    onClick={onOpenDriveCachePage}
                  >
                    <span>{t.settings.openDriveCachePage}</span>
                    <ArrowRight size={13} aria-hidden="true" />
                  </button>
                )}
              </div>
            </div>

            {clientDirty && <p className="drive-inline-hint" data-testid="drive-client-save-first">{t.settings.driveClientSaveFirst}</p>}
            {desktopError && <div role="alert" className="service-error-box">{desktopError}</div>}

            {draft.use_drive_cache && cacheSummary && (
              <div style={{ marginTop: 10 }} data-testid="drive-desktop-cache-results">
                {!cacheSummary.desktop_auth_configured ? (
                  <p className="drive-inline-hint warn">{t.driveCache.setupRequiredBody}</p>
                ) : !cacheSummary.exists ? (
                  <p className="drive-inline-hint">{t.settings.driveDesktopCacheEmpty}</p>
                ) : (
                  <>
                    <div
                      className="drive-inline-hint"
                      style={{ margin: '0 0 8px' }}
                    >
                      {formatCacheBytes(cacheSummary.total_bytes)} ·{' '}
                      {t.settings.driveDesktopCacheFiles.replace(
                        '{count}',
                        String(cacheSummary.file_count)
                      )}
                    </div>

                    {cacheSummary.entries.length > 0 && (
                      <ul
                        style={{
                          listStyle: 'none',
                          margin: 0,
                          padding: 0,
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 4,
                        }}
                      >
                        {cacheSummary.entries.map((entry) => (
                          <li
                            key={entry.name}
                            data-testid={`drive-cache-entry-${entry.name}`}
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'space-between',
                              gap: 8,
                              padding: '5px 8px',
                              borderRadius: 6,
                              background: 'rgba(255,255,255,0.03)',
                              fontSize: 12,
                            }}
                          >
                            <span
                              style={{
                                display: 'inline-flex',
                                alignItems: 'center',
                                gap: 6,
                                fontFamily: 'var(--font-mono)',
                                overflow: 'hidden',
                                textOverflow: 'ellipsis',
                              }}
                            >
                              {entry.is_dir && <Folder size={13} aria-hidden="true" />}
                              <span>{entry.name}</span>
                            </span>
                            <span style={{ opacity: 0.7 }}>
                              {entry.is_dir
                                ? t.settings.driveDesktopCacheFolder
                                : entry.size_bytes != null
                                  ? formatCacheBytes(entry.size_bytes)
                                  : ''}
                            </span>
                          </li>
                        ))}
                      </ul>
                    )}
                  </>
                )}
              </div>
            )}
          </div>
          <div className="access-advanced">
            <button
              type="button"
              aria-expanded={advanced}
              aria-controls="drive-client-fields"
              onClick={() => {
                setAdvanced(!advanced);
                setShowClientSecret(false);
              }}
            >
              {w.advanced}
              {reauthNeeded && <span>{t.accounts.reauthRequired}</span>}
              <ChevronDown size={16} aria-hidden="true" />
            </button>
            <div id="drive-client-fields" data-testid="drive-client" hidden={!advanced}>
              <p className="drive-inline-hint">{t.settings.driveClientIntro}</p>
              <div className="field">
                <label htmlFor="drive-client-id">{t.settings.driveClientId}</label>
                <input
                  id="drive-client-id"
                  className="input"
                  autoComplete="off"
                  spellCheck={false}
                  value={draft.drive_client_id ?? ''}
                  onChange={(e) => setDraft((p) => ({ ...p, drive_client_id: e.target.value }))}
                  placeholder={t.settings.driveClientIdPlaceholder}
                  style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                />
              </div>
              <div className="field">
                <label htmlFor="drive-client-secret">{t.settings.driveClientSecret}</label>
                <div style={{ display: 'flex', gap: 6 }}>
                  <input
                    id="drive-client-secret"
                    className="input"
                    type={showClientSecret ? 'text' : 'password'}
                    autoComplete="off"
                    spellCheck={false}
                    value={draft.drive_client_secret ?? ''}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, drive_client_secret: e.target.value }))
                    }
                    placeholder={t.settings.driveClientSecretPlaceholder}
                    style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                  />
                  <button
                    type="button"
                    className="btn btn-icon"
                    aria-label={showClientSecret ? t.settings.hideKey : t.settings.showKey}
                    onClick={() => setShowClientSecret((v) => !v)}
                  >
                    {showClientSecret ? <EyeOff size={15} /> : <Eye size={15} />}
                  </button>
                </div>
              </div>
              {draftClientId !== null && draftClientSecret === null && (
                <p className="drive-inline-hint warn" data-testid="drive-client-secret-missing">
                  {t.settings.driveClientSecretMissing}
                </p>
              )}
              {reauthNeeded && (
                <p className="drive-inline-hint warn" data-testid="drive-client-reauth">
                  {savedClientId !== null
                    ? t.settings.driveClientReauth
                    : t.settings.driveClientReauthShared}
                </p>
              )}
              {clientInUse && (
                <p className="drive-inline-hint ok" data-testid="drive-client-in-use">
                  {t.settings.driveClientInUse}
                </p>
              )}
            </div>
          </div>
        </div>

        <div
          role="tabpanel"
          id="drive-panel-review"
          aria-labelledby="drive-tab-review"
          hidden={activeTab !== 'review'}
        >
          <div className="access-heading">
            <ListChecks size={21} aria-hidden="true" />
            <div>
              <h3>{w.reviewTitle}</h3>
              <p>{w.reviewHelp}</p>
            </div>
          </div>
          <div className="access-summary">
            <div>
              <div>
                <strong>Google Drive</strong>
                <p>{draft.use_drive_cache ? draft.drive_cache_path : w.off}</p>
                {draftClientId && <p>{w.customClient}</p>}
              </div>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => moveTo('drive')}
                aria-label={w.edit + ' Google Drive'}
              >
                <Pencil size={13} />
                {w.edit}
              </button>
            </div>
            <div>
              <div>
                <strong>Hugging Face</strong>
                <p>{draft.hf_token?.trim() ? w.tokenSet : w.noToken}</p>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => moveTo('hf')}
                aria-label={w.edit + ' Hugging Face'}
              >
                <Pencil size={13} />
                {w.edit}
              </button>
            </div>
          </div>
        </div>
      </div>

      <div className="access-footer">
        {step > 0 && (
          <button type="button" className="btn btn-ghost" onClick={() => moveTo(tabs[step - 1])}>
            <ArrowLeft size={15} />
            {t.tour.back}
          </button>
        )}
        {activeTab === 'review' ? (
          <button type="button" className="btn btn-primary" disabled={saving} onClick={onSave}>
            {saved ? <Check size={15} /> : <Save size={15} />}
            {saving ? t.settings.saving : saved ? t.settings.saved : w.finish}
          </button>
        ) : (
          <button type="button" className="btn btn-primary" onClick={() => moveTo(tabs[step + 1])}>
            {activeTab === 'hf' ? w.reviewAction : t.tour.next}
            <ArrowRight size={15} />
          </button>
        )}
      </div>
    </div>
  );
};
