import React, { useState } from 'react';
import { Check, ExternalLink, HardDrive } from 'lucide-react';
import { openExternalUrl } from '../api/tauri';
import type { DriveConnectionState } from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import { useCopyFeedback } from '../lib/useCopyFeedback';
import { CopyIcon, copyLabel } from './CopyIcon';

interface DriveAuthBannerProps {
  driveState: DriveConnectionState;
  t: Translations;
  onConfirmDriveAuth: () => Promise<DriveConnectionState | void>;
}

export const DriveAuthBanner: React.FC<DriveAuthBannerProps> = ({
  driveState,
  t,
  onConfirmDriveAuth,
}) => {
  const [confirming, setConfirming] = useState(false);
  const { copy, statusFor } = useCopyFeedback(1600);
  const [confirmError, setConfirmError] = useState<string | null>(null);

  if (driveState.drive_status !== 'auth_required' || !driveState.drive_auth_url) {
    return null;
  }

  const handleCopy = () => {
    if (!driveState.drive_auth_url) return;
    void copy(driveState.drive_auth_url);
  };

  const handleConfirm = async () => {
    setConfirming(true);
    setConfirmError(null);
    try {
      await onConfirmDriveAuth();
    } catch (err) {
      setConfirmError(formatUserError(err, t));
    } finally {
      setConfirming(false);
    }
  };

  return (
    <div
      className="global-drive-banner"
      role="alert"
      data-testid="global-drive-auth-banner"
    >
      <div className="global-drive-banner-head">
        <HardDrive size={15} color="#7dd3fc" />
        <strong>{t.drive.authRequiredTitle}</strong>
      </div>
      <p className="drive-auth-prompt">{t.drive.authRequiredBody}</p>
      {driveState.drive_auth_auto_detect === 'checking' && (
        <p className="drive-inline-hint" data-testid="drive-auth-auto-checking">
          {t.drive.authAutoChecking}
        </p>
      )}
      {driveState.drive_auth_auto_detect === 'manual_only' && (
        <p className="drive-inline-hint" data-testid="drive-auth-manual-fallback">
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
        <button type="button" className="btn btn-sm" onClick={handleCopy}>
          <CopyIcon status={statusFor()} t={t} />
          {copyLabel(statusFor(), t.drive.copyUrl, t.drive.copiedUrl, t)}
        </button>
        <button
          type="button"
          className="btn btn-sm btn-success"
          disabled={confirming}
          onClick={handleConfirm}
        >
          <Check size={13} />
          {confirming ? t.drive.confirming : t.drive.confirmAuth}
        </button>
      </div>
      {confirmError && <div className="service-error-box">{confirmError}</div>}
    </div>
  );
};
