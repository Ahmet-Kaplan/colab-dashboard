import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  FileText,
  History,
  ListChecks,
  RefreshCw,
  RotateCcw,
  Search,
} from 'lucide-react';
import type {
  HistoryEvent,
  Insights,
  JobInfo,
  JobState,
  LedgerJob,
  MetricSeries,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import {
  getInsights,
  getJobLog,
  getJobMetrics,
  listHistorySessions,
  listJobs,
  listJobsLedger,
  listSessionHistory,
  retryJob,
} from '../api/tauri';
import { formatUserError } from '../i18n/errorMessages';

interface JobsPageProps {
  t: Translations;
  onToast?: (text: string, tone?: 'info' | 'error') => void;
}

type Tab = 'logs' | 'sessions' | 'history';

const POLL_MS = 3000;

function formatDuration(seconds: number | null): string {
  if (seconds == null || !Number.isFinite(seconds)) return '—';
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return m ? `${h} h ${m} min` : `${h} h`;
}

const STATE_ICON: Record<JobState, React.ReactNode> = {
  failed: <AlertTriangle size={13} aria-hidden="true" />,
  stalled: <Clock size={13} aria-hidden="true" />,
  running: <RefreshCw size={13} aria-hidden="true" />,
  finished: <CheckCircle2 size={13} aria-hidden="true" />,
  quiet: <FileText size={13} aria-hidden="true" />,
};

/** Small SVG line chart for one metric series (no chart library). */
const MetricChart: React.FC<{ series: MetricSeries }> = ({ series }) => {
  const points = series.points;
  if (points.length < 2) return null;
  const values = points.map((p) => p.value);
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = max - min || 1;
  const w = 260;
  const h = 64;
  const path = points
    .map((p, i) => {
      const x = (i / (points.length - 1)) * w;
      const y = h - ((p.value - min) / span) * (h - 8) - 4;
      return `${i === 0 ? 'M' : 'L'}${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(' ');
  return (
    <svg
      className="jobs-chart"
      viewBox={`0 0 ${w} ${h}`}
      role="img"
      aria-label={`${series.name}: ${min.toFixed(4)} → ${max.toFixed(4)}`}
    >
      <path d={path} fill="none" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  );
};

export const JobsPage: React.FC<JobsPageProps> = ({ t, onToast }) => {
  const tj = t.jobs;
  const [tab, setTab] = useState<Tab>('logs');
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [insights, setInsights] = useState<Insights | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [logLines, setLogLines] = useState<string[]>([]);
  const [series, setSeries] = useState<MetricSeries[]>([]);
  const [sessions, setSessions] = useState<string[]>([]);
  const [selectedSession, setSelectedSession] = useState<string | null>(null);
  const [events, setEvents] = useState<HistoryEvent[]>([]);
  const [ledger, setLedger] = useState<LedgerJob[]>([]);
  const [ledgerFilter, setLedgerFilter] = useState<'all' | 'failed'>('all');
  const [retryingId, setRetryingId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const logRef = useRef<HTMLPreElement | null>(null);
  const logEndRef = useRef<HTMLDivElement | null>(null);
  const errorLineRef = useRef<HTMLDivElement | null>(null);

  const refresh = useCallback(async () => {
    setBusy(true);
    try {
      const [nextJobs, nextInsights] = await Promise.all([listJobs(), getInsights()]);
      setJobs(nextJobs);
      setInsights(nextInsights);
      setLoadError(null);
    } catch (err) {
      setLoadError(formatUserError(err, t));
    } finally {
      setBusy(false);
    }
  }, [t]);

  const loadLedger = useCallback(async () => {
    try {
      const list = await listJobsLedger(ledgerFilter === 'failed' ? 'failed' : null, null, 100);
      setLedger(list);
    } catch (err) {
      setLoadError(formatUserError(err, t));
    }
  }, [ledgerFilter, t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    if (tab === 'history') void loadLedger();
  }, [tab, loadLedger]);

  // Poll while the page is visible so job progress stays live without background work.
  useEffect(() => {
    if (tab !== 'logs') return undefined;
    const id = window.setInterval(() => {
      if (document.visibilityState === 'visible') void refresh();
    }, POLL_MS);
    return () => window.clearInterval(id);
  }, [tab, refresh]);

  const loadSessionList = useCallback(async () => {
    try {
      const list = await listHistorySessions();
      setSessions(list);
      setSelectedSession((prev) => prev ?? list[0] ?? null);
    } catch (err) {
      setLoadError(formatUserError(err, t));
    }
  }, [t]);

  useEffect(() => {
    if (tab === 'sessions') void loadSessionList();
  }, [tab, loadSessionList]);

  useEffect(() => {
    if (!selectedSession) {
      setEvents([]);
      return;
    }
    let cancelled = false;
    listSessionHistory(selectedSession, 100)
      .then((list) => {
        if (!cancelled) setEvents(list);
      })
      .catch((err) => {
        if (!cancelled) setLoadError(formatUserError(err, t));
      });
    return () => {
      cancelled = true;
    };
  }, [selectedSession, t]);

  const selectedJob = useMemo(
    () => jobs.find((j) => j.path === selectedPath) ?? null,
    [jobs, selectedPath]
  );

  useEffect(() => {
    if (!selectedPath) {
      setLogLines([]);
      setSeries([]);
      return;
    }
    let cancelled = false;
    Promise.all([getJobLog(selectedPath, 300), getJobMetrics(selectedPath, 120)])
      .then(([lines, metricSeries]) => {
        if (cancelled) return;
        setLogLines(lines);
        setSeries(metricSeries);
      })
      .catch((err) => {
        if (!cancelled) setLoadError(formatUserError(err, t));
      });
    return () => {
      cancelled = true;
    };
  }, [selectedPath, t, jobs]);

  const filteredJobs = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return jobs;
    return jobs.filter(
      (j) => j.name.toLowerCase().includes(q) || (j.session ?? '').toLowerCase().includes(q)
    );
  }, [jobs, search]);

  const lastErrorIndex = useMemo(() => {
    if (!selectedJob?.last_error) return -1;
    for (let i = logLines.length - 1; i >= 0; i -= 1) {
      if (logLines[i].includes(selectedJob.last_error)) return i;
    }
    return -1;
  }, [logLines, selectedJob]);

  const jumpToError = () => {
    const el = errorLineRef.current;
    if (el && typeof el.scrollIntoView === 'function') {
      el.scrollIntoView({ block: 'center' });
    }
  };

  const runs = insights?.runs;
  const hoursEntries = Object.entries(insights?.machine_hours_7d ?? {});

  return (
    <div className="jobs-page" data-testid="jobs-page">
      <div className="section-header">
        <h2>{tj.title}</h2>
        <div className="jobs-header-actions">
          <button type="button" className="btn btn-sm" onClick={() => void refresh()} disabled={busy}>
            <RefreshCw size={13} className={busy ? 'spin' : undefined} aria-hidden="true" />
            {tj.refresh}
          </button>
        </div>
      </div>

      {insights && (
        <div className="jobs-summary">
          <span>
            {tj.runsSummary}: {runs?.['24h'].ok ?? 0} ok / {runs?.['24h'].failed ?? 0} failed (24 h)
          </span>
          <span>
            {tj.spendToday}: {insights.spend.today == null ? '—' : `${insights.spend.today.toFixed(2)} CU`}
          </span>
          <span>
            {tj.spend30d}: {insights.spend['30d'] == null ? '—' : `${insights.spend['30d'].toFixed(2)} CU`}
          </span>
          {hoursEntries.length > 0 && (
            <span>
              {tj.machineHours}:{' '}
              {hoursEntries.map(([hw, h]) => `${hw} ${h.toFixed(1)}`).join(' · ')}
            </span>
          )}
        </div>
      )}

      {loadError && (
        <div className="jobs-error" role="alert">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{loadError}</span>
        </div>
      )}

      <div className="jobs-tabs" role="tablist" aria-label={tj.title}>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'logs'}
          className={`jobs-tab ${tab === 'logs' ? 'active' : ''}`}
          onClick={() => setTab('logs')}
        >
          <FileText size={14} aria-hidden="true" />
          {tj.tabs.logs}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'sessions'}
          className={`jobs-tab ${tab === 'sessions' ? 'active' : ''}`}
          onClick={() => setTab('sessions')}
        >
          <History size={14} aria-hidden="true" />
          {tj.tabs.sessions}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'history'}
          className={`jobs-tab ${tab === 'history' ? 'active' : ''}`}
          onClick={() => setTab('history')}
        >
          <ListChecks size={14} aria-hidden="true" />
          {tj.tabs.history}
        </button>
      </div>

      {tab === 'logs' && (
        <>
          <div className="jobs-search">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={tj.searchJobs}
              aria-label={tj.searchJobs}
              data-search-input="jobs"
            />
          </div>

          {jobs.length === 0 ? (
            <div className="empty-state" data-testid="jobs-empty">
              <FileText size={28} strokeWidth={1.5} aria-hidden="true" />
              <span className="empty-state-title">{tj.emptyTitle}</span>
              <span>{tj.emptyBody}</span>
            </div>
          ) : (
            <div className="jobs-layout">
              <ul className="jobs-list" aria-label={tj.tabs.logs}>
                {filteredJobs.map((job) => (
                  <li key={job.path}>
                    <button
                      type="button"
                      className={`job-row ${selectedPath === job.path ? 'active' : ''}`}
                      onClick={() => setSelectedPath(job.path)}
                      data-testid={`job-row-${job.name}`}
                    >
                      <span className={`job-badge job-state-${job.state}`}>
                        {STATE_ICON[job.state]}
                        {tj.state[job.state]}
                      </span>
                      <span className="job-name">{job.name}</span>
                      {job.session && <span className="job-session">{job.session}</span>}
                      {job.progress != null && (
                        <span className="job-progress" aria-label={tj.progress}>
                          <span
                            className="job-progress-bar"
                            style={{ width: `${Math.min(100, Math.max(0, job.progress * 100))}%` }}
                          />
                        </span>
                      )}
                      <span className="job-meta">
                        {job.progress != null && `${Math.round(job.progress * 100)}%`}
                        {job.eta_s != null && ` · ${tj.eta} ${formatDuration(job.eta_s)}`}
                        {job.speed && ` · ${job.speed}`}
                        {job.silent_s != null && ` · ${tj.silent} ${formatDuration(job.silent_s)}`}
                      </span>
                      {job.metrics.length > 0 && (
                        <span className="job-metrics">
                          {job.metrics.slice(0, 4).map((m) => (
                            <span key={m.name} className="job-metric">
                              {m.name} {m.value}
                            </span>
                          ))}
                        </span>
                      )}
                      {job.last_error && (
                        <span className="job-error-line">{job.last_error}</span>
                      )}
                    </button>
                  </li>
                ))}
              </ul>

              <div className="jobs-detail">
                {!selectedJob ? (
                  <p className="jobs-placeholder">{tj.noLogSelected}</p>
                ) : (
                  <>
                    <div className="jobs-detail-header">
                      <div>
                        <strong>{selectedJob.name}</strong>
                        <span className="job-session">{selectedJob.session ?? '—'}</span>
                      </div>
                      {selectedJob.last_error && lastErrorIndex >= 0 && (
                        <button type="button" className="btn btn-sm" onClick={jumpToError}>
                          {tj.jumpToError}
                        </button>
                      )}
                    </div>
                    {selectedJob.last_error && (
                      <div className="jobs-last-error" role="status">
                        <strong>{tj.lastError}:</strong> {selectedJob.last_error}
                      </div>
                    )}
                    {selectedJob.metrics.length > 0 && (
                      <div className="jobs-metrics-panel">
                        <span className="jobs-panel-label">{tj.metrics}</span>
                        <div className="job-metrics">
                          {selectedJob.metrics.map((m) => (
                            <span key={m.name} className="job-metric">
                              {m.name} {m.value}
                            </span>
                          ))}
                        </div>
                      </div>
                    )}
                    {series.length > 0 ? (
                      <div className="jobs-charts">
                        {series.map((s) => (
                          <div key={s.name} className="jobs-chart-card">
                            <span className="jobs-panel-label">
                              {s.name} ({s.points.length})
                            </span>
                            <MetricChart series={s} />
                          </div>
                        ))}
                      </div>
                    ) : (
                      selectedJob && <p className="jobs-placeholder">{tj.noMetrics}</p>
                    )}
                    <pre className="jobs-log" ref={logRef} aria-label={tj.logTitle}>
                      {logLines.map((line, i) => {
                        const isError =
                          /Traceback|Error|Exception|out of memory|^Killed$|^\[colab\].*(not found|failed|error)/.test(
                            line
                          );
                        return (
                          <div
                            key={`${i}-${line.slice(0, 16)}`}
                            ref={i === lastErrorIndex ? errorLineRef : undefined}
                            className={isError ? 'job-log-error' : undefined}
                            data-error-line={isError ? 'true' : undefined}
                          >
                            {line}
                          </div>
                        );
                      })}
                      <div ref={logEndRef} />
                    </pre>
                  </>
                )}
              </div>
            </div>
          )}
        </>
      )}

      {tab === 'sessions' && (
        <div className="jobs-sessions">
          {sessions.length === 0 ? (
            <div className="empty-state">
              <History size={28} strokeWidth={1.5} aria-hidden="true" />
              <span className="empty-state-title">{tj.noSessions}</span>
              <span>{tj.sessionsEmpty}</span>
            </div>
          ) : (
            <div className="jobs-layout">
              <ul className="jobs-list" aria-label={tj.sessionsTitle}>
                {sessions.map((session) => (
                  <li key={session}>
                    <button
                      type="button"
                      className={`job-row ${selectedSession === session ? 'active' : ''}`}
                      onClick={() => setSelectedSession(session)}
                    >
                      <span className="job-name">{session}</span>
                    </button>
                  </li>
                ))}
              </ul>
              <div className="jobs-detail">
                <h3>{tj.sessionsTitle}</h3>
                {events.length === 0 ? (
                  <p className="jobs-placeholder">{tj.eventsEmpty}</p>
                ) : (
                  events.map((event, idx) => (
                    <article key={`${event.timestamp ?? idx}`} className="history-event">
                      <header>
                        <strong>{event.type ?? 'event'}</strong>
                        {event.timestamp && (
                          <time dateTime={event.timestamp}>{event.timestamp}</time>
                        )}
                      </header>
                      {event.code && (
                        <div className="history-block">
                          <span className="jobs-panel-label">{tj.eventCode}</span>
                          <pre>{event.code}</pre>
                        </div>
                      )}
                      {event.output && (
                        <div className="history-block">
                          <span className="jobs-panel-label">{tj.eventOutput}</span>
                          <pre>{event.output}</pre>
                        </div>
                      )}
                      {event.error && (
                        <div className="history-block history-error">
                          <span className="jobs-panel-label">{tj.eventError}</span>
                          <pre>{event.error}</pre>
                        </div>
                      )}
                      {typeof event.images === 'number' && event.images > 0 && (
                        <span className="job-metric">
                          {event.images} {tj.eventImages}
                        </span>
                      )}
                    </article>
                  ))
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {tab === 'history' && (
        <div className="jobs-ledger" data-testid="jobs-ledger">
          <div className="jobs-ledger-filters">
            <button
              type="button"
              className={`jobs-tab ${ledgerFilter === 'all' ? 'active' : ''}`}
              onClick={() => setLedgerFilter('all')}
            >
              {tj.ledgerFilterAll}
            </button>
            <button
              type="button"
              className={`jobs-tab ${ledgerFilter === 'failed' ? 'active' : ''}`}
              onClick={() => setLedgerFilter('failed')}
            >
              {tj.ledgerFilterFailed}
            </button>
          </div>
          {ledger.length === 0 ? (
            <p className="jobs-placeholder">{tj.ledgerEmpty}</p>
          ) : (
            <ul className="jobs-list">
              {ledger.map((job) => {
                const retryable =
                  ['failed', 'interrupted', 'cancelled', 'needs_attention'].includes(job.status) &&
                  ['service_start', 'service_stop'].includes(job.kind);
                const kindLabel =
                  tj.ledgerKind[job.kind as keyof typeof tj.ledgerKind] ?? job.kind;
                return (
                  <li key={job.id} className="history-event" data-testid={`ledger-${job.kind}`}>
                    <header>
                      <span>
                        <strong>{kindLabel}</strong>
                        {job.service ? ` · ${job.service}` : ''}
                        {job.retry_of ? ` · ${tj.ledgerRetry} ↺` : ''}
                      </span>
                      <span className={`job-badge job-ledger-${job.status}`}>
                        {tj.ledgerStatus[job.status]}
                      </span>
                    </header>
                    {job.error && <span className="job-error-line">{job.error}</span>}
                    <ol className="ledger-events">
                      {job.events.map((ev) => (
                        <li key={ev.seq}>
                          <code>{ev.stage}</code>
                          <span>{ev.message}</span>
                          <time dateTime={ev.ts}>{ev.ts}</time>
                        </li>
                      ))}
                    </ol>
                    {retryable && (
                      <div>
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={retryingId === job.id}
                          onClick={() => {
                            setRetryingId(job.id);
                            retryJob(job.id)
                              .then(() => {
                                onToast?.(tj.ledgerRetry);
                                return loadLedger();
                              })
                              .catch((err) => setLoadError(formatUserError(err, t)))
                              .finally(() => setRetryingId(null));
                          }}
                        >
                          <RotateCcw size={13} aria-hidden="true" />
                          {retryingId === job.id ? tj.ledgerRetrying : tj.ledgerRetry}
                        </button>
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}

      {onToast && (
        <span className="sr-only" aria-live="polite">
          {loadError ?? ''}
        </span>
      )}
    </div>
  );
};
