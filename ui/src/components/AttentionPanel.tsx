import React, { useCallback, useEffect, useState } from 'react';
import { AlertTriangle, CheckCircle2, RefreshCw } from 'lucide-react';
import type { AttentionItem, Insights } from '../types/api';
import type { Translations } from '../i18n/translations';
import { getInsights } from '../api/tauri';
import { formatUserError } from '../i18n/errorMessages';
import { CopyIcon } from './CopyIcon';
import { useCopyFeedback } from '../lib/useCopyFeedback';

interface AttentionPanelProps {
  t: Translations;
  /** Re-fetch when this token changes (e.g. after a usage refresh or a service stop). */
  refreshToken?: string;
  onOpenJobs?: () => void;
  onOpenMachines?: () => void;
}

const REFRESH_MS = 30_000;

/** Dashboard panel listing everything that needs a look, critical items first (MON-4, MON-9). */
export const AttentionPanel: React.FC<AttentionPanelProps> = ({
  t,
  refreshToken,
  onOpenJobs,
  onOpenMachines,
}) => {
  const ta = t.attention;
  const [insights, setInsights] = useState<Insights | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const { copy, statusFor } = useCopyFeedback();

  const load = useCallback(async () => {
    setBusy(true);
    try {
      setInsights(await getInsights());
      setError(null);
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load, refreshToken]);

  useEffect(() => {
    const id = window.setInterval(() => {
      if (document.visibilityState === 'visible') void load();
    }, REFRESH_MS);
    return () => window.clearInterval(id);
  }, [load]);

  if (error && !insights) {
    return (
      <section className="card attention-panel" data-testid="attention-panel">
        <div className="attention-header">
          <h3>{ta.title}</h3>
          <button type="button" className="btn btn-sm" onClick={() => void load()} disabled={busy}>
            <RefreshCw size={13} className={busy ? 'spin' : undefined} aria-hidden="true" />
          </button>
        </div>
        <p className="attention-error" role="alert">
          <AlertTriangle size={14} aria-hidden="true" /> {error}
        </p>
      </section>
    );
  }

  if (!insights) return null;
  const items = insights.attention;

  return (
    <section className="card attention-panel" data-testid="attention-panel" aria-live="polite">
      <div className="attention-header">
        <h3>
          {ta.title}
          {items.length > 0 && <span className="attention-count">{items.length}</span>}
        </h3>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void load()}
          disabled={busy}
          aria-label={ta.title}
        >
          <RefreshCw size={13} className={busy ? 'spin' : undefined} aria-hidden="true" />
        </button>
      </div>

      {items.length === 0 ? (
        <p className="attention-clear" data-testid="attention-clear">
          <CheckCircle2 size={15} aria-hidden="true" />
          {ta.allClear}
        </p>
      ) : (
        <ul className="attention-list">
          {items.map((item: AttentionItem) => (
            <li
              key={`${item.kind}-${item.subject}`}
              className={`attention-item attention-${item.severity}`}
              data-testid={`attention-${item.kind}`}
            >
              <span className={`attention-badge attention-badge-${item.severity}`}>
                {item.severity === 'critical' ? ta.critical : ta.warning}
              </span>
              <div className="attention-body">
                <span className="attention-kind">{ta.kinds[item.kind]}</span>
                <span className="attention-message">{item.message}</span>
                {item.command && (
                  <span className="attention-command">
                    <code>{item.command}</code>
                    <button
                      type="button"
                      className="btn btn-sm btn-ghost"
                      title={ta.copyCommand}
                      aria-label={`${ta.copyCommand}: ${item.command}`}
                      onClick={() => void copy(item.command ?? '', `${item.kind}-${item.subject}`)}
                    >
                      <CopyIcon status={statusFor(`${item.kind}-${item.subject}`)} t={t} />
                    </button>
                  </span>
                )}
              </div>
              <div className="attention-actions">
                {item.kind === 'failed' || item.kind === 'stalled' ? (
                  onOpenJobs && (
                    <button type="button" className="btn btn-sm btn-ghost" onClick={onOpenJobs}>
                      {t.jobs.title}
                    </button>
                  )
                ) : (
                  onOpenMachines && (
                    <button type="button" className="btn btn-sm btn-ghost" onClick={onOpenMachines}>
                      {t.nav.machines}
                    </button>
                  )
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
};
