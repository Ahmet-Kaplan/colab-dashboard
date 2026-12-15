import React, { useEffect, useState } from 'react';
import { AlertCircle, Check, ExternalLink, Loader2, Play } from 'lucide-react';
import { openExternalUrl } from '../api/tauri';
import type { BootStage, DriveConnectionState, ServiceRuntimeState } from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatStatusMessage, formatUserError, presentServiceError } from '../i18n/errorMessages';
import { useCopyFeedback } from '../lib/useCopyFeedback';
import { CopyIcon, copyLabel } from './CopyIcon';

interface WakeStatusCardProps {
  runtime: ServiceRuntimeState;
  autoWake: boolean;
  isWaiting: boolean;
  t: Translations;
  driveState?: DriveConnectionState;
  onConfirmDriveAuth?: () => Promise<DriveConnectionState | void>;
  onStartService?: () => void;
}

export function getBootStageLabel(stage: BootStage, t: Translations): string {
  return t.bootStages[stage] ?? stage;
}

export function computeBootPercent(runtime: ServiceRuntimeState): number {
  const p = runtime.progress;
  if (!p) return runtime.status === 'running' ? 100 : 12;
  if (typeof p.percent === 'number' && Number.isFinite(p.percent)) {
    return Math.max(0, Math.min(100, Math.round(p.percent)));
  }
  if (p.stage === 'ready') return 100;
  if (p.stage_total > 0) {
    return Math.max(5, Math.min(98, Math.round((p.stage_index / p.stage_total) * 100)));
  }
  return 15;
}

export const WakeStatusCard: React.FC<WakeStatusCardProps> = ({
  runtime,
  autoWake,
  isWaiting,
  t,
  driveState,
  onConfirmDriveAuth,
  onStartService,
}) => {
  const [elapsed, setElapsed] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const { copy: copyUrl, statusFor: copyStatus } = useCopyFeedback(1600);
  const [confirmError, setConfirmError] = useState<string | null>(null);

  const isBooting =
    runtime.status === 'starting' ||
    (isWaiting && runtime.status !== 'running' && runtime.status !== 'error');

  useEffect(() => {
    if (!isBooting) {
      setElapsed(0);
      return;
    }
    const start = Date.now();
    const id = setInterval(() => {
      setElapsed(Math.floor((Date.now() - start) / 1000));
    }, 1000);
    return () => clearInterval(id);
  }, [isBooting]);

  if (runtime.status === 'sleeping' && !isWaiting) {
    return (
      <div className="wake-card sleeping">
        <div className="wake-card-row">
          <span className="wake-card-title">
            {autoWake ? t.wake.sleepingAuto : t.wake.sleepingManual}
          </span>
          {!autoWake && onStartService && (
            <button className="btn btn-sm btn-success" onClick={onStartService}>
              <Play size={12} />
              {t.services.start}
            </button>
          )}
        </div>
      </div>
    );
  }

  if (runtime.status === 'error' && runtime.error_message) {
    const errorView = presentServiceError(runtime.error_message, runtime.error_code, t);
    return (
      <div className="service-error-box" role="alert" data-testid="wake-runtime-error">
        <div className="service-error-row">
          <AlertCircle size={14} className="service-error-icon" aria-hidden="true" />
          <div className="service-error-body">
            <div className="service-error-message">{errorView.message}</div>
            {errorView.hint && <div className="service-error-hint">{errorView.hint}</div>}
          </div>
        </div>
      </div>
    );
  }

  if (!isBooting) return null;

  const progress = runtime.progress;
  const stage = progress?.stage ?? 'provisioning_vm';
  const isCheckingAccess = stage === 'checking_access';
  const pct = computeBootPercent(runtime);
  const stageLabel = getBootStageLabel(stage, t);
  const stepText =
    !isCheckingAccess && progress && progress.stage_total > 0 && progress.stage_index > 0
      ? `${progress.stage_index}/${progress.stage_total}`
      : '';

  return (
    <div className="wake-card booting" role="status" aria-live="polite">
      <div className="wake-card-row">
        <span className="wake-card-title">
          <Loader2 size={14} className="spin" color="#fbbf24" />
          <span>
            {stageLabel}
            {!isCheckingAccess && progress?.percent != null ? ` (${pct}%)` : ''}
          </span>
        </span>
        <span className="wake-card-meta">
          {stepText && <span>{stepText}</span>}
          <span>{elapsed}s</span>
        </span>
      </div>

      <div
        className="progress-track"
        role="progressbar"
        aria-valuenow={isCheckingAccess ? undefined : pct}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-label={stageLabel}
      >
        <div
          className={`progress-fill${isCheckingAccess ? ' indeterminate' : ''}`}
          style={isCheckingAccess ? undefined : { width: `${pct}%` }}
        />
      </div>

      {(progress?.detail || progress?.last_log_line) && (
        <div className="wake-card-log" title={progress.last_log_line ?? progress.detail ?? ''}>
          {progress.detail ?? progress.last_log_line}
        </div>
      )}

      {driveState?.drive_status === 'auth_required' && driveState.drive_auth_url && (
        <div className="drive-auth-box" data-testid="wake-drive-auth-box">
          <p className="drive-auth-prompt">{t.drive.authRequiredBody}</p>
          {driveState.drive_auth_auto_detect === 'checking' && (
            <p className="drive-inline-hint" data-testid="wake-drive-auth-auto-checking">
              {t.drive.authAutoChecking}
            </p>
          )}
          {driveState.drive_auth_auto_detect === 'manual_only' && (
            <p className="drive-inline-hint" data-testid="wake-drive-auth-manual-fallback">
              {t.drive.authManualFallback}
            </p>
          )}
          <a
            href={driveState.drive_auth_url}
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(driveState.drive_auth_url!);
            }}
            className="drive-auth-url"
          >
            {driveState.drive_auth_url}
          </a>
          <div className="drive-auth-actions">
            <a
              href={driveState.drive_auth_url}
              onClick={(e) => {
                e.preventDefault();
                void openExternalUrl(driveState.drive_auth_url!);
              }}
              className="btn btn-sm"
            >
              <ExternalLink size={13} />
              {t.drive.openUrl}
            </a>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                if (driveState.drive_auth_url) void copyUrl(driveState.drive_auth_url);
              }}
            >
              <CopyIcon status={copyStatus()} t={t} />
              {copyLabel(copyStatus(), t.drive.copyUrl, t.drive.copiedUrl, t)}
            </button>
            {onConfirmDriveAuth && (
              <button
                type="button"
                className="btn btn-sm btn-success"
                disabled={confirming}
                onClick={async () => {
                  setConfirming(true);
                  setConfirmError(null);
                  try {
                    await onConfirmDriveAuth();
                  } catch (err) {
                    setConfirmError(formatUserError(err, t));
                  } finally {
                    setConfirming(false);
                  }
                }}
              >
                <Check size={13} />
                {confirming ? t.drive.confirming : t.drive.confirmAuth}
              </button>
            )}
          </div>
          {confirmError && <div className="service-error-box">{confirmError}</div>}
        </div>
      )}

      {driveState?.drive_status === 'error' && driveState.drive_error && (
        <div className="service-error-box" role="alert" data-testid="wake-drive-error">
          <strong className="service-error-title">{t.drive.errorTitle}</strong>
          <div>{formatStatusMessage(driveState.drive_error, t)}</div>
          <div className="service-error-hint">{t.drive.errorHint}</div>
        </div>
      )}
    </div>
  );
};
