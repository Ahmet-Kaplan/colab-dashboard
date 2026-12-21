import React, { useState } from 'react';
import { Bell, Plus, Save, Trash2, Upload } from 'lucide-react';
import type { AppConfig } from '../../types/api';
import type { Translations } from '../../i18n/translations';
import { exportBackup, importBackup } from '../../api/tauri';
import { formatUserError } from '../../i18n/errorMessages';
import { NumberField } from './NumberField';

interface AlertsSectionProps {
  draft: AppConfig;
  setDraft: React.Dispatch<React.SetStateAction<AppConfig>>;
  t: Translations;
}

/**
 * Settings → Alerts: attention thresholds, job log folders and the secret-free backup actions
 * (MON-4, MON-10, CDX-6).
 */
export const AlertsSection: React.FC<AlertsSectionProps> = ({ draft, setDraft, t }) => {
  const ta = t.settings.alerts;
  const [newDir, setNewDir] = useState('');
  const [status, setStatus] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null);
  const [backupPath, setBackupPath] = useState('');
  const [busy, setBusy] = useState(false);

  const dirs = draft.job_log_dirs ?? ['~/colab-runs'];

  const updateDirs = (next: string[]) => setDraft((prev) => ({ ...prev, job_log_dirs: next }));

  const handleExport = async () => {
    setBusy(true);
    try {
      const path = await exportBackup();
      setStatus({ tone: 'ok', text: ta.exportDone.replace('{path}', path) });
    } catch (err) {
      setStatus({ tone: 'error', text: formatUserError(err, t) });
    } finally {
      setBusy(false);
    }
  };

  const handleImport = async () => {
    if (!backupPath.trim()) {
      setStatus({
        tone: 'error',
        text: formatUserError(new Error('Backup file is invalid'), t),
      });
      return;
    }
    setBusy(true);
    try {
      await importBackup(backupPath.trim());
      setStatus({ tone: 'ok', text: ta.restoreDone });
    } catch (err) {
      setStatus({ tone: 'error', text: formatUserError(err, t) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="settings-grid" data-testid="settings-alerts">
      <div className="settings-grid-item">
        <div className="card">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Bell size={16} color="#818cf8" />
            <h3 style={{ fontSize: 15 }}>{ta.title}</h3>
          </div>

          <div className="toggle-row">
            <span className="toggle-label">{ta.idleLabel}</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <NumberField
                t={t}
                min={1}
                max={1440}
                ariaLabel={ta.idleLabel}
                testId="alert-idle"
                value={draft.idle_alert_minutes ?? 30}
                onCommit={(v) => setDraft((prev) => ({ ...prev, idle_alert_minutes: v }))}
              />
              <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>{ta.minutesUnit}</span>
            </div>
          </div>

          <div className="toggle-row">
            <span className="toggle-label">{ta.stallLabel}</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <NumberField
                t={t}
                min={1}
                max={1440}
                ariaLabel={ta.stallLabel}
                testId="alert-stall"
                value={draft.stall_alert_minutes ?? 15}
                onCommit={(v) => setDraft((prev) => ({ ...prev, stall_alert_minutes: v }))}
              />
              <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>{ta.minutesUnit}</span>
            </div>
          </div>

          <div className="toggle-row">
            <span className="toggle-label">{ta.runwayLabel}</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <NumberField
                t={t}
                min={1}
                max={8760}
                ariaLabel={ta.runwayLabel}
                testId="alert-runway"
                value={Math.round(draft.runway_alert_hours ?? 12)}
                onCommit={(v) => setDraft((prev) => ({ ...prev, runway_alert_hours: v }))}
              />
              <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>{ta.hoursUnit}</span>
            </div>
          </div>
        </div>
      </div>

      <div className="settings-grid-item">
        <div className="card">
          <h3 style={{ fontSize: 15 }}>{ta.logDirsLabel}</h3>
          <p style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 4 }}>{ta.logDirsHint}</p>
          <ul className="alerts-dirs">
            {dirs.map((dir) => (
              <li key={dir} className="toggle-row">
                <code>{dir}</code>
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  aria-label={`${ta.removeDir}: ${dir}`}
                  onClick={() => updateDirs(dirs.filter((d) => d !== dir))}
                >
                  <Trash2 size={13} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
          <div style={{ display: 'flex', gap: 6, marginTop: 8 }}>
            <input
              type="text"
              value={newDir}
              onChange={(e) => setNewDir(e.target.value)}
              placeholder="~/colab-runs"
              aria-label={ta.addDir}
            />
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                const value = newDir.trim();
                if (!value) return;
                if (!dirs.includes(value)) updateDirs([...dirs, value]);
                setNewDir('');
              }}
            >
              <Plus size={13} aria-hidden="true" />
              {ta.addDir}
            </button>
          </div>
        </div>
      </div>

      <div className="settings-grid-item">
        <div className="card">
          <h3 style={{ fontSize: 15 }}>{ta.backupTitle}</h3>
          <p style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 4 }}>{ta.backupBody}</p>
          <div style={{ display: 'flex', gap: 8, marginTop: 10, flexWrap: 'wrap' }}>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => void handleExport()}
              disabled={busy}
            >
              <Save size={13} aria-hidden="true" />
              {ta.exportBackup}
            </button>
          </div>
          <div style={{ display: 'flex', gap: 6, marginTop: 10 }}>
            <input
              type="text"
              value={backupPath}
              onChange={(e) => setBackupPath(e.target.value)}
              placeholder={ta.importPathHint}
              aria-label={ta.importPathLabel}
            />
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => void handleImport()}
              disabled={busy}
            >
              <Upload size={13} aria-hidden="true" />
              {ta.importBackup}
            </button>
          </div>
          {status && (
            <p
              role="status"
              className={status.tone === 'error' ? 'settings-error' : 'settings-ok'}
              style={{ marginTop: 8, fontSize: 12 }}
            >
              {status.text}
            </p>
          )}
        </div>
      </div>
    </div>
  );
};
