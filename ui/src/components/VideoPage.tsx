import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Download, Film, Play, Square } from 'lucide-react';
import type { VideoJob } from '../types/api';
import type { Translations } from '../i18n/translations';
import { cancelVideo, createVideo, fetchVideoContent, getVideo } from '../api/video';

interface VideoPageProps {
  apiBaseUrl: string;
  apiKey?: string | null;
  t: Translations;
}

const TERMINAL = ['succeeded', 'failed', 'cancelled', 'interrupted', 'needs_attention'];

export const VideoPage: React.FC<VideoPageProps> = ({ apiBaseUrl, apiKey, t }) => {
  const copy = t.video;
  const [prompt, setPrompt] = useState('');
  const [model, setModel] = useState('video-default');
  const [duration, setDuration] = useState('4');
  const [fps, setFps] = useState('24');
  const [width, setWidth] = useState('768');
  const [height, setHeight] = useState('512');
  const [steps, setSteps] = useState('20');
  const [seed, setSeed] = useState('');
  const [job, setJob] = useState<VideoJob | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [videoUrl, setVideoUrl] = useState<string | null>(null);
  const videoUrlRef = useRef<string | null>(null);

  const setBlobUrl = useCallback((url: string | null) => {
    if (videoUrlRef.current) URL.revokeObjectURL(videoUrlRef.current);
    videoUrlRef.current = url;
    setVideoUrl(url);
  }, []);

  useEffect(() => {
    return () => {
      if (videoUrlRef.current) URL.revokeObjectURL(videoUrlRef.current);
    };
  }, []);

  const handleSubmit = async () => {
    if (!prompt.trim()) return;
    setBusy(true);
    setError(null);
    setBlobUrl(null);
    try {
      const created = await createVideo(apiBaseUrl, apiKey, {
        model: model.trim() || null,
        prompt: prompt.trim(),
        duration_seconds: Number(duration) || 4,
        fps: Number(fps) || 24,
        width: Number(width) || 768,
        height: Number(height) || 512,
        steps: Number(steps) || 20,
        seed: seed.trim() ? Number(seed) : null,
      });
      setJob(created);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCancel = async () => {
    if (!job || TERMINAL.includes(job.status)) return;
    setBusy(true);
    setError(null);
    try {
      setJob(await cancelVideo(apiBaseUrl, apiKey, job.id));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!job || TERMINAL.includes(job.status)) return;
    let stopped = false;
    const timer = setInterval(async () => {
      try {
        const latest = await getVideo(apiBaseUrl, apiKey, job.id);
        if (stopped) return;
        setJob(latest);
        if (latest.status === 'succeeded') {
          const blob = await fetchVideoContent(apiBaseUrl, apiKey, latest.id);
          if (!stopped) setBlobUrl(URL.createObjectURL(blob));
        }
      } catch (err) {
        if (!stopped) setError(err instanceof Error ? err.message : String(err));
      }
    }, 1000);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [job, apiBaseUrl, apiKey, setBlobUrl]);

  return (
    <div className="video-page" data-testid="video-page">
      <div className="section-header">
        <h2>{copy.title}</h2>
        <p style={{ color: 'var(--text-muted)', fontSize: 13 }}>{copy.hint}</p>
      </div>
      {error && (
        <div role="alert" className="files-error">
          {error}
        </div>
      )}

      <div className="card" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
        <div className="row-2">
          <div className="field">
            <label>{copy.model}</label>
            <input
              className="input"
              aria-label={copy.model}
              value={model}
              onChange={(e) => setModel(e.target.value)}
            />
          </div>
          <div className="field">
            <label>{copy.prompt}</label>
            <input
              className="input"
              aria-label={copy.prompt}
              placeholder="A paper boat on a calm lake at sunrise…"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
            />
          </div>
        </div>
        <div className="row-2">
          <div className="field">
            <label>{copy.duration}</label>
            <input
              className="input"
              type="number"
              min="1"
              max="30"
              aria-label={copy.duration}
              value={duration}
              onChange={(e) => setDuration(e.target.value)}
            />
          </div>
          <div className="field">
            <label>{copy.fps}</label>
            <input
              className="input"
              type="number"
              min="1"
              max="60"
              aria-label={copy.fps}
              value={fps}
              onChange={(e) => setFps(e.target.value)}
            />
          </div>
        </div>
        <div className="row-2">
          <div className="field">
            <label>{copy.width}</label>
            <input
              className="input"
              type="number"
              aria-label={copy.width}
              value={width}
              onChange={(e) => setWidth(e.target.value)}
            />
          </div>
          <div className="field">
            <label>{copy.height}</label>
            <input
              className="input"
              type="number"
              aria-label={copy.height}
              value={height}
              onChange={(e) => setHeight(e.target.value)}
            />
          </div>
        </div>
        <div className="row-2">
          <div className="field">
            <label>{copy.steps}</label>
            <input
              className="input"
              type="number"
              aria-label={copy.steps}
              value={steps}
              onChange={(e) => setSteps(e.target.value)}
            />
          </div>
          <div className="field">
            <label>{copy.seed}</label>
            <input
              className="input"
              type="number"
              aria-label={copy.seed}
              value={seed}
              onChange={(e) => setSeed(e.target.value)}
            />
          </div>
        </div>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="btn btn-primary"
            data-testid="video-generate"
            disabled={busy || !prompt.trim()}
            onClick={() => void handleSubmit()}
          >
            <Play size={14} />
            {busy ? copy.generating : copy.generate}
          </button>
          {job && !TERMINAL.includes(job.status) && (
            <button
              type="button"
              className="btn"
              data-testid="video-cancel"
              disabled={busy}
              onClick={() => void handleCancel()}
            >
              <Square size={14} />
              {copy.cancel}
            </button>
          )}
        </div>
      </div>

      {job ? (
        <div className="card" data-testid="video-result" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Film size={16} />
            <h3 style={{ fontSize: 15 }}>{copy.result}</h3>
            <span role="status" aria-live="polite" className={`files-status files-status-${job.status}`} data-testid="video-status">
              {t.jobs.ledgerStatus[job.status] ?? job.status}
            </span>
            <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>{job.id}</span>
          </div>
          <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
            {copy.frames}: {job.frames ?? '—'} · {copy.actualDuration}:{' '}
            {job.actual_duration_seconds != null
              ? `${Number(job.actual_duration_seconds).toFixed(2)}s`
              : '—'}{' '}
            · FPS: {job.fps ?? '—'} · {job.width ?? '—'}×{job.height ?? '—'}
          </div>
          {job.stage && <div style={{ fontSize: 12 }}>{job.stage}</div>}
          {typeof job.progress === 'number' && !TERMINAL.includes(job.status) && (
            <div className="files-progress">
              <div
                className="files-progress-bar"
                style={{ width: `${Math.round(job.progress * 100)}%` }}
              />
            </div>
          )}
          {job.error?.message && (
            <div role="alert" className="files-error-inline">
              {job.error.message}
            </div>
          )}
          {job.status === 'succeeded' && videoUrl && (
            <>
              <video
                data-testid="video-player"
                src={videoUrl}
                controls
                style={{ width: '100%', borderRadius: 8, border: '1px solid var(--border)' }}
              />
              <a className="btn btn-sm" href={videoUrl} download={`${job.id}.mp4`} data-testid="video-download">
                <Download size={13} />
                {copy.download}
              </a>
            </>
          )}
        </div>
      ) : (
        <div className="card files-empty" data-testid="video-empty">
          {copy.empty}
        </div>
      )}
    </div>
  );
};
