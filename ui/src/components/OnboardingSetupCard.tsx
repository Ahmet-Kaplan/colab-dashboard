import React, { useState } from 'react';
import {
  Check,
  CheckCircle2,
  Copy,
  HardDrive,
  RefreshCw,
  Sparkles,
  Terminal,
  Users,
  X,
} from 'lucide-react';
import type { ColabSetupStatus } from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import { setupProgress } from '../tour/guidance';

interface OnboardingSetupCardProps {
  setupStatus: ColabSetupStatus | null;
  accountsCount: number;
  useDriveCache: boolean;
  driveCachePath: string;
  checking: boolean;
  t: Translations;
  onRecheckSetup: () => Promise<void> | void;
  onOpenAccountsSettings: () => void;
  onEnableDriveCache: (cachePath: string) => Promise<void>;
  onSkip: () => Promise<void> | void;
  /**
   * Starts the dashboard tour. When given, the card offers it once the required steps (CLI and
   * account) are done, so a user who never dismisses the card still gets the tour.
   */
  onStartTour?: () => void;
}

export const OnboardingSetupCard: React.FC<OnboardingSetupCardProps> = ({
  setupStatus,
  accountsCount,
  useDriveCache,
  driveCachePath,
  checking,
  t,
  onRecheckSetup,
  onOpenAccountsSettings,
  onEnableDriveCache,
  onSkip,
  onStartTour,
}) => {
  // Follow snapshots until the first edit. Clearing the field is an edit too.
  const [editedPath, setEditedPath] = useState<string | null>(null);
  const pathDraft = editedPath ?? driveCachePath;
  const [enabling, setEnabling] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [copyState, setCopyState] = useState<'idle' | 'copied' | 'failed'>('idle');

  const cliOk = setupStatus ? setupStatus.cli_found : null;
  const authOk = setupStatus ? accountsCount > 0 || setupStatus.authenticated : accountsCount > 0;
  const progress = setupProgress([cliOk, authOk, useDriveCache]);
  // Drive is recommended, not required: CLI + account are enough to run a first GPU job.
  const requiredReady = cliOk === true && authOk;

  const handleCopyInstall = async () => {
    try {
      await navigator.clipboard.writeText(t.onboarding.cliInstallCmd);
      setCopyState('copied');
    } catch {
      setCopyState('failed');
    }
    setTimeout(() => setCopyState('idle'), 1800);
  };

  const handleEnable = async () => {
    const trimmed = pathDraft.trim() || driveCachePath;
    setEnabling(true);
    setActionError(null);
    try {
      await onEnableDriveCache(trimmed);
    } catch (err) {
      setActionError(formatUserError(err, t));
    } finally {
      setEnabling(false);
    }
  };

  return (
    <section className="onboarding-card" data-testid="onboarding-setup-card">
      <div className="onboarding-header">
        <div className="onboarding-heading">
          <h3>
            {t.onboarding.title}
            <span
              className={`onboarding-progress ${progress.allReady ? 'ok' : ''}`}
              data-testid="onboarding-progress"
            >
              {t.onboarding.progress
                .replace('{done}', String(progress.done))
                .replace('{total}', String(progress.total))}
            </span>
          </h3>
          <p className="onboarding-subtitle">
            {progress.allReady ? t.onboarding.allReady : t.onboarding.subtitle}
          </p>
        </div>
        <div className="onboarding-header-actions">
          <button
            type="button"
            className="btn btn-sm"
            disabled={checking}
            onClick={() => void onRecheckSetup()}
          >
            <RefreshCw size={13} className={checking ? 'spin' : ''} />
            {t.onboarding.recheck}
          </button>
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            data-testid="onboarding-dismiss"
            onClick={() => void onSkip()}
            aria-label={t.onboarding.dismiss}
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {requiredReady && onStartTour && (
        <div className="onboarding-tour-prompt" data-testid="onboarding-tour-prompt" role="status">
          <Sparkles size={14} aria-hidden="true" />
          <span>{t.onboarding.tourPrompt}</span>
          <button type="button" className="btn btn-sm" onClick={onStartTour}>
            {t.onboarding.tourStart}
          </button>
        </div>
      )}

      <div className="onboarding-steps">
        {/* 1. Colab CLI */}
        <div className="onboarding-step-row">
          <div className="onboarding-step-info">
            <div className="onboarding-step-title">
              <Terminal size={14} />
              <span>{t.onboarding.cliLabel}</span>
              <span
                className={`onboarding-step-badge ${
                  cliOk === true ? 'ok' : cliOk === false ? 'warn' : ''
                }`}
              >
                {cliOk === true
                  ? setupStatus?.cli_version || t.onboarding.cliOk
                  : cliOk === false
                  ? t.onboarding.cliMissing
                  : t.onboarding.checking}
              </span>
            </div>
            {cliOk === false && (
              <>
                <div className="onboarding-code-row">
                  <code className="onboarding-code">{t.onboarding.cliInstallCmd}</code>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    data-testid="onboarding-copy-cli"
                    onClick={() => void handleCopyInstall()}
                  >
                    {copyState === 'copied' ? <Check size={13} /> : <Copy size={13} />}
                    {copyState === 'copied' ? t.onboarding.copied : t.onboarding.copyCmd}
                  </button>
                </div>
                <p className="onboarding-step-body" role="status">
                  {copyState === 'failed' ? t.onboarding.copyFailed : t.onboarding.cliNext}
                </p>
              </>
            )}
          </div>
        </div>

        {/* 2. Colab Account */}
        <div className="onboarding-step-row">
          <div className="onboarding-step-info">
            <div className="onboarding-step-title">
              <Users size={14} />
              <span>{t.onboarding.authLabel}</span>
              <span className={`onboarding-step-badge ${authOk ? 'ok' : 'warn'}`}>
                {authOk ? t.onboarding.authOk : t.onboarding.authMissing}
              </span>
            </div>
          </div>
          {!authOk && (
            <button
              type="button"
              className="btn btn-sm"
              onClick={onOpenAccountsSettings}
            >
              {t.onboarding.openAccounts}
            </button>
          )}
        </div>

        {/* 3. Google Drive Model Cache (Recommended) */}
        <div className="onboarding-step-row onboarding-drive-row">
          <div className="onboarding-step-info">
            <div className="onboarding-step-title">
              <HardDrive size={14} color="#34d399" />
              <span>{t.onboarding.driveLabel}</span>
              {useDriveCache && (
                <span className="onboarding-step-badge ok">
                  <CheckCircle2 size={11} />
                  {t.onboarding.driveReady}
                </span>
              )}
            </div>
            <p className="onboarding-step-body">{t.onboarding.driveBody}</p>

            {!useDriveCache && (
              <div className="onboarding-drive-form">
                <label className="onboarding-drive-label">
                  <span>{t.onboarding.drivePathLabel}</span>
                  <input
                    className="input"
                    data-testid="onboarding-drive-path"
                    value={pathDraft}
                    onChange={(e) => setEditedPath(e.target.value)}
                    style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                  />
                </label>
                <div className="onboarding-drive-actions">
                  <button
                    type="button"
                    className="btn btn-sm btn-success"
                    data-testid="onboarding-enable-drive"
                    disabled={enabling}
                    onClick={handleEnable}
                  >
                    {enabling ? t.onboarding.enablingDrive : t.onboarding.enableDrive}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    data-testid="onboarding-skip"
                    disabled={enabling}
                    onClick={() => void onSkip()}
                  >
                    {t.onboarding.skipForNow}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>

      {actionError && <div className="service-error-box">{actionError}</div>}
    </section>
  );
};
