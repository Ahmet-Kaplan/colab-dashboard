import React, { useEffect, useState } from 'react';
import { Download, ExternalLink, RefreshCw } from 'lucide-react';
import type {
  AppConfig,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateProgressEvent,
} from '../../types/api';
import type { Translations } from '../../i18n/translations';
import { checkForUpdates, installUpdate, openExternalUrl } from '../../api/tauri';
import { formatUserError } from '../../i18n/errorMessages';
import { formatAccountTime } from './shared';

interface UpdatesSectionProps {
  draft: AppConfig;
  setDraft: React.Dispatch<React.SetStateAction<AppConfig>>;
  updateInfo: UpdateCheckResult | null;
  updateProgress: UpdateProgressEvent | null;
  onUpdateInfoChange?: (info: UpdateCheckResult | null) => void;
  t: Translations;
}

function updateStageLabel(p: UpdateProgressEvent, t: Translations): string {
  const stages = t.updates.stages as Record<string, string>;
  return stages[p.stage] ?? p.message;
}

function updateResultLabel(r: UpdateInstallResult, t: Translations): string {
  if (r.restarting) return t.updates.installedRestarting;
  if (r.downloaded_path) return t.updates.installedManual.replace('{path}', r.downloaded_path);
  return r.message;
}

export const UpdatesSection: React.FC<UpdatesSectionProps> = ({
  draft,
  setDraft,
  updateInfo,
  updateProgress,
  onUpdateInfoChange,
  t,
}) => {
  const [localUpdateInfo, setLocalUpdateInfo] = useState<UpdateCheckResult | null>(updateInfo);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [updateInstallResult, setUpdateInstallResult] = useState<UpdateInstallResult | null>(null);

  useEffect(() => {
    if (updateInfo) {
      setLocalUpdateInfo(updateInfo);
    }
  }, [updateInfo]);

  const effectiveUpdateInfo = localUpdateInfo ?? updateInfo;

  const handleCheckUpdates = async () => {
    setCheckingUpdate(true);
    setUpdateError(null);
    setUpdateInstallResult(null);
    try {
      const res = await checkForUpdates();
      setLocalUpdateInfo(res);
      onUpdateInfoChange?.(res);
    } catch (e) {
      setUpdateError(formatUserError(e, t));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleInstallUpdate = async () => {
    setInstallingUpdate(true);
    setUpdateError(null);
    try {
      const res = await installUpdate();
      setUpdateInstallResult(res);
    } catch (e) {
      setUpdateError(formatUserError(e, t));
    } finally {
      setInstallingUpdate(false);
    }
  };

  return (
    <div className="card" data-testid="settings-updates-card">
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: 12,
          flexWrap: 'wrap',
        }}
      >
        <div>
          <h3 style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 15 }}>
            <Download size={16} color="#818cf8" />
            {t.updates.title}
          </h3>
          <p style={{ fontSize: 12.5, color: 'var(--text-muted)', marginTop: 2 }}>
            {t.updates.subtitle}
          </p>
        </div>
        <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <span className="meta-tag">
            {t.updates.currentVersion}: v{effectiveUpdateInfo?.current_version ?? '0.4.0'}
          </span>
          {effectiveUpdateInfo?.install_mode && (
            <span className="meta-tag">
              {t.updates.installModeLabel}: {effectiveUpdateInfo.install_mode}
            </span>
          )}
        </div>
      </div>

      <div className="toggle-row">
        <div>
          <div className="toggle-label">{t.updates.autoCheckLabel}</div>
          <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
            {t.updates.autoCheckDesc}
          </div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={draft.auto_check_updates ?? true}
          className={`switch ${(draft.auto_check_updates ?? true) ? 'on' : ''}`}
          onClick={() =>
            setDraft((d) => ({
              ...d,
              auto_check_updates: !(d.auto_check_updates ?? true),
            }))
          }
          aria-label={t.updates.autoCheckLabel}
        />
      </div>

      <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
        <button
          type="button"
          className="btn"
          data-testid="check-updates-btn"
          disabled={checkingUpdate || installingUpdate}
          onClick={() => void handleCheckUpdates()}
        >
          <RefreshCw size={14} className={checkingUpdate ? 'spin' : ''} />
          {checkingUpdate ? t.updates.checking : t.updates.checkBtn}
        </button>

        {effectiveUpdateInfo?.update_available && (
          <button
            type="button"
            className="btn btn-primary"
            data-testid="install-update-btn"
            disabled={installingUpdate || checkingUpdate}
            onClick={() => void handleInstallUpdate()}
          >
            <Download size={14} />
            {installingUpdate ? t.updates.installing : t.updates.installBtn}
          </button>
        )}

        {effectiveUpdateInfo?.release_url && (
          <a
            href={effectiveUpdateInfo.release_url}
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(effectiveUpdateInfo.release_url!);
            }}
            className="btn btn-sm"
            style={{ textDecoration: 'none' }}
          >
            <ExternalLink size={13} />
            {t.updates.viewOnGithub}
          </a>
        )}

        {effectiveUpdateInfo?.checked_at && (
          <span style={{ fontSize: 11.5, color: 'var(--text-muted)', marginLeft: 'auto' }}>
            {t.updates.lastChecked}: {formatAccountTime(effectiveUpdateInfo.checked_at, t.locale)}
          </span>
        )}
      </div>

      {installingUpdate && updateProgress && (
        <div>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 12, marginBottom: 4 }}>
            <span>{updateStageLabel(updateProgress, t)}</span>
            {updateProgress.percent != null && <span>{updateProgress.percent}%</span>}
          </div>
          <div
            style={{
              height: 6,
              borderRadius: 999,
              background: 'var(--surface-3, rgba(255,255,255,0.08))',
              overflow: 'hidden',
            }}
          >
            <div
              style={{
                height: '100%',
                width: `${Math.min(100, Math.max(0, updateProgress.percent ?? 15))}%`,
                background: 'var(--accent, #7c5cff)',
                transition: 'width 200ms ease',
              }}
            />
          </div>
        </div>
      )}

      {updateError && (
        <div className="service-error-box">
          {updateError}
        </div>
      )}

      {updateInstallResult && (
        <div
          style={{
            marginTop: 10,
            padding: '8px 12px',
            borderRadius: 8,
            background: 'rgba(34, 197, 94, 0.12)',
            border: '1px solid rgba(34, 197, 94, 0.35)',
            fontSize: 12.5,
          }}
        >
          {updateResultLabel(updateInstallResult, t)}
        </div>
      )}

      {effectiveUpdateInfo && !updateError && (
        <div
          style={{
            marginTop: 12,
            padding: '10px 12px',
            borderRadius: 8,
            background: effectiveUpdateInfo.update_available
              ? 'rgba(124, 92, 255, 0.12)'
              : 'rgba(255, 255, 255, 0.03)',
            border: effectiveUpdateInfo.update_available
              ? '1px solid rgba(124, 92, 255, 0.4)'
              : '1px solid var(--border)',
            fontSize: 12.5,
          }}
        >
          {effectiveUpdateInfo.no_releases_yet ? (
            <span style={{ color: 'var(--text-muted)' }}>{t.updates.noReleasesYet}</span>
          ) : effectiveUpdateInfo.update_available ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <strong>
                {t.updates.availableTitle}: v{effectiveUpdateInfo.latest_version}
              </strong>
              {effectiveUpdateInfo.release_notes && (
                <pre
                  style={{
                    margin: 0,
                    whiteSpace: 'pre-wrap',
                    fontFamily: 'inherit',
                    fontSize: 12,
                    color: 'var(--text-muted)',
                    maxHeight: 160,
                    overflowY: 'auto',
                  }}
                >
                  {effectiveUpdateInfo.release_notes}
                </pre>
              )}
            </div>
          ) : (
            <span style={{ color: 'var(--text-muted)' }}>
              {t.updates.upToDate}{' '}
              {effectiveUpdateInfo.latest_version && `(v${effectiveUpdateInfo.latest_version})`}
            </span>
          )}
        </div>
      )}
    </div>
  );
};
