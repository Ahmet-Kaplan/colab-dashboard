import React, { useState } from 'react';
import {
  CheckCircle2,
  HardDrive,
  Image as ImageIcon,
  Loader2,
  MessageSquare,
  Sparkles,
  Volume2,
  Zap,
} from 'lucide-react';
import {
  type DriveConnectionState,
  type InferenceServiceId,
  type ServiceId,
  type ServiceRuntimeState,
} from '../types/api';
import type { Translations } from '../i18n/translations';

export interface QuickLaunchBarProps {
  t: Translations;
  fastMode: boolean;
  useDriveCache: boolean;
  driveState: DriveConnectionState;
  services: Record<ServiceId, ServiceRuntimeState>;
  onToggleFastMode: (enabled: boolean) => void;
  onSetupDrive: () => Promise<void> | void;
  onSubmit: (service: InferenceServiceId, prompt: string) => void;
}

// Blender has no prompt box: it is driven by the CLI, so it never appears here.
const MODES: readonly InferenceServiceId[] = ['flux', 'qwen_vl', 'tts_tr'];

export const QuickLaunchBar: React.FC<QuickLaunchBarProps> = ({
  t,
  fastMode,
  useDriveCache,
  driveState,
  services,
  onToggleFastMode,
  onSetupDrive,
  onSubmit,
}) => {
  const [mode, setMode] = useState<InferenceServiceId>('flux');
  const [prompt, setPrompt] = useState('');
  const [driveBusy, setDriveBusy] = useState(false);

  const driveReady = useDriveCache && driveState.drive_status === 'mounted';
  const driveConfigured = useDriveCache && driveState.drive_status === 'configured'
    && driveState.drive_persistent_configured;

  const handleFormSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = prompt.trim();
    if (!trimmed) return;
    setPrompt('');
    onSubmit(mode, trimmed);
  };

  const handleDriveClick = async () => {
    if (driveBusy) return;
    setDriveBusy(true);
    try {
      await onSetupDrive();
    } finally {
      setDriveBusy(false);
    }
  };

  const activeRuntime = services[mode];

  return (
    <section
      className="card"
      data-testid="quick-launch-bar"
      style={{
        marginBottom: 16,
        padding: '14px 16px',
        display: 'flex',
        flexDirection: 'column',
        gap: 10,
      }}
    >
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          flexWrap: 'wrap',
          gap: 10,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <span
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              gap: 6,
              fontSize: 13,
              fontWeight: 600,
              color: 'var(--text-primary)',
              marginRight: 4,
            }}
          >
            <Sparkles size={14} style={{ color: 'var(--accent)' }} />
            {t.quickLaunch.title}
          </span>

          <div style={{ display: 'inline-flex', gap: 6, flexWrap: 'wrap' }} role="tablist">
            {MODES.map((m) => {
              const selected = mode === m;
              const st = services[m]?.status ?? 'sleeping';
              return (
                <button
                  key={m}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  data-testid={`quick-launch-tab-${m}`}
                  className={`btn btn-sm${selected ? ' btn-primary' : ''}`}
                  onClick={() => setMode(m)}
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}
                >
                  {m === 'flux' && <ImageIcon size={13} />}
                  {m === 'qwen_vl' && <MessageSquare size={13} />}
                  {m === 'tts_tr' && <Volume2 size={13} />}
                  <span>{t.quickLaunch.tabs[m]}</span>
                  <span
                    className={`status-dot ${st}`}
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: '50%',
                      background:
                        st === 'running'
                          ? 'var(--emerald)'
                          : st === 'starting'
                          ? 'var(--amber)'
                          : 'var(--text-muted)',
                    }}
                  />
                </button>
              );
            })}
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <button
            type="button"
            className={`btn btn-sm${fastMode ? ' btn-primary' : ''}`}
            data-testid="quick-launch-fast-mode"
            title={t.quickLaunch.fastModeHint}
            aria-pressed={fastMode}
            onClick={() => onToggleFastMode(!fastMode)}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
          >
            <Zap size={13} />
            <span>{t.quickLaunch.fastModeLabel}</span>
          </button>

          {driveReady ? (
            <span
              className="drive-status-badge mounted"
              data-testid="quick-launch-drive-pill"
              style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
            >
              <CheckCircle2 size={12} />
              <span>{t.quickLaunch.driveReadyPill}</span>
            </span>
          ) : (
            <button
              type="button"
              className="btn btn-sm"
              data-testid="quick-launch-drive-pill"
              disabled={driveBusy}
              onClick={() => void handleDriveClick()}
              style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
            >
              {driveBusy ? <Loader2 size={12} className="spin" /> : <HardDrive size={12} />}
              <span>
                {driveBusy
                  ? t.quickLaunch.driveConfiguringPill
                  : driveConfigured
                    ? t.quickLaunch.driveConfiguredPill
                    : t.quickLaunch.driveSetupPill}
              </span>
            </button>
          )}
        </div>
      </div>

      <form
        onSubmit={handleFormSubmit}
        style={{ display: 'flex', alignItems: 'center', gap: 8 }}
      >
        <input
          type="text"
          className="input"
          data-testid="quick-launch-input"
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder={t.quickLaunch.placeholders[mode]}
          aria-label={t.quickLaunch.placeholders[mode]}
          style={{ flex: 1 }}
        />
        <button
          type="submit"
          className="btn btn-primary"
          data-testid="quick-launch-submit"
          disabled={!prompt.trim()}
          style={{ minWidth: 108 }}
        >
          {t.quickLaunch.submitLabels[mode]}
        </button>
      </form>

      {activeRuntime?.fallback_from_model_id && (
        <div
          style={{ fontSize: 11, color: 'var(--amber)' }}
          data-testid="quick-launch-fallback-notice"
        >
          {t.quickLaunch.fallbackActiveNotice.replace(
            '{model}',
            activeRuntime.fallback_from_model_id
          )}
        </div>
      )}
    </section>
  );
};
