import React, { useEffect, useRef, useState } from 'react';
import { Download, Loader2, Mic, Upload, Volume2, X } from 'lucide-react';
import type { DriveConnectionState, ModelEntry, ServiceRuntimeState } from '../types/api';
import type { Translations } from '../i18n/translations';
import { buildAuthHeaders, isTauriEnv } from '../api/tauri';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';
import { WakeStatusCard } from './WakeStatusCard';
import { formatClockTime } from '../lib/datetime';
import { formatUserError } from '../i18n/errorMessages';

interface AudioClip {
  id: number;
  url: string;
  model: string;
  voice: string;
  format: 'wav' | 'mp3';
  text: string;
  createdAt: string;
}

interface TtsPlaygroundProps {
  apiBaseUrl: string;
  apiKey?: string | null;
  autoWake: boolean;
  runtime: ServiceRuntimeState;
  models: ModelEntry[];
  selectedModelId: string;
  driveState?: DriveConnectionState;
  onConfirmDriveAuth?: () => Promise<DriveConnectionState | void>;
  pendingPrompt?: { text: string; token: number } | null;
  onPendingPromptConsumed?: () => void;
  t: Translations;
  onStartService: () => void;
  /** Remembers the picked model as the service's selected model (saved in the app config). */
  onSelectModel?: (modelId: string) => void;
}

const FORMAT_OPTIONS: DarkSelectOption[] = [
  { value: 'wav', label: 'WAV' },
  { value: 'mp3', label: 'MP3' },
];

function createSilentWavBlob(): Blob {
  const sampleRate = 16000;
  const numSamples = Math.floor(sampleRate * 0.6);
  const buffer = new ArrayBuffer(44 + numSamples * 2);
  const view = new DataView(buffer);
  const writeStr = (offset: number, str: string) => {
    for (let i = 0; i < str.length; i++) view.setUint8(offset + i, str.charCodeAt(i));
  };
  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + numSamples * 2, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeStr(36, 'data');
  view.setUint32(40, numSamples * 2, true);
  for (let i = 0; i < numSamples; i++) {
    const val = Math.sin((2 * Math.PI * 440 * i) / sampleRate) * 0.15;
    view.setInt16(44 + i * 2, val * 32767, true);
  }
  return new Blob([buffer], { type: 'audio/wav' });
}

export const TtsPlayground: React.FC<TtsPlaygroundProps> = ({
  apiBaseUrl,
  apiKey,
  autoWake,
  runtime,
  models,
  selectedModelId,
  driveState,
  onConfirmDriveAuth,
  pendingPrompt,
  onPendingPromptConsumed,
  t,
  onStartService,
  onSelectModel,
}) => {
  const [modelId, setModelId] = useState(selectedModelId);
  const [voice, setVoice] = useState('default_tr');
  const [format, setFormat] = useState<'wav' | 'mp3'>('wav');
  const [text, setText] = useState(t.tts.presets[0] ?? '');
  const [refAudioName, setRefAudioName] = useState<string | null>(null);
  const [refAudioB64, setRefAudioB64] = useState<string | null>(null);
  const [synthesizing, setSynthesizing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [clips, setClips] = useState<AudioClip[]>([]);

  const fileRef = useRef<HTMLInputElement | null>(null);
  const lastConsumedTokenRef = useRef<number | null>(null);

  useEffect(() => {
    setModelId(selectedModelId);
    const m = models.find((x) => x.id === selectedModelId);
    if (m?.default_voice) setVoice(m.default_voice);
  }, [selectedModelId, models]);

  const activeModel = models.find((m) => m.id === modelId);

  const modelOptions: DarkSelectOption[] = models.map((m) => ({
    value: m.id,
    label: m.name,
    badge: m.supports_voice_clone ? 'Clone' : m.recommended_gpu,
  }));

  const handleModelSelect = (nextId: string) => {
    setModelId(nextId);
    onSelectModel?.(nextId);
    const m = models.find((x) => x.id === nextId);
    if (m?.default_voice) setVoice(m.default_voice);
  };

  const handleRefAudio = (file: File) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        const idx = reader.result.indexOf(',');
        setRefAudioB64(idx >= 0 ? reader.result.slice(idx + 1) : reader.result);
        setRefAudioName(file.name);
      }
    };
    reader.readAsDataURL(file);
  };

  const handleSynthesize = async (overrideText?: string | unknown) => {
    const hasOverride = typeof overrideText === 'string';
    const activeText = (hasOverride ? overrideText : text).trim();
    if (!activeText || synthesizing) return;
    if (hasOverride) {
      setText(overrideText);
    }
    setSynthesizing(true);
    setError(null);

    try {
      let blob: Blob;
      if (!isTauriEnv()) {
        await new Promise((r) => setTimeout(r, 500));
        blob = createSilentWavBlob();
      } else {
        const body: Record<string, unknown> = {
          model: modelId,
          voice: voice.trim() || 'default_tr',
          input: activeText,
          response_format: format,
        };
        if (refAudioB64) {
          body.reference_audio_b64 = refAudioB64;
        }

        const resp = await fetch(`${apiBaseUrl}/audio/speech`, {
          method: 'POST',
          headers: buildAuthHeaders(apiKey),
          body: JSON.stringify(body),
        });
        if (!resp.ok) {
          throw new Error(`HTTP ${resp.status}: ${await resp.text()}`);
        }
        blob = await resp.blob();
      }

      const url = URL.createObjectURL(blob);
      setClips((prev) => [
        {
          id: Date.now(),
          url,
          model: modelId,
          voice,
          format,
          text: activeText,
          createdAt: new Date().toISOString(),
        },
        ...prev,
      ]);
    } catch (e) {
      setError(formatUserError(e, t));
    } finally {
      setSynthesizing(false);
    }
  };

  useEffect(() => {
    if (!pendingPrompt || !pendingPrompt.text.trim()) return;
    if (lastConsumedTokenRef.current === pendingPrompt.token) return;
    lastConsumedTokenRef.current = pendingPrompt.token;
    onPendingPromptConsumed?.();
    void handleSynthesize(pendingPrompt.text);
    // Deliberately keyed on the prompt token only: re-running on every handler identity change would resend the prompt.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingPrompt?.token]);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 16, flex: 1 }}>
      <div className="section-header">
        <h2>{t.tts.title}</h2>
      </div>

      <div className="playground-layout">
        <div className="card" style={{ height: 'fit-content' }}>
          <div className="field" data-tour="tts-model-select">
            <label>{t.tts.modelLabel}</label>
            <DarkSelect
              value={modelId}
              options={modelOptions}
              onChange={handleModelSelect}
              ariaLabel={t.tts.modelLabel}
            />
          </div>

          <div className="row-2">
            <div className="field">
              <label>{t.tts.voiceLabel}</label>
              <input
                aria-label={t.tts.voiceLabel}
                className="input"
                value={voice}
                onChange={(e) => setVoice(e.target.value)}
              />
            </div>

            <div className="field">
              <label>{t.tts.formatLabel}</label>
              <DarkSelect
                value={format}
                options={FORMAT_OPTIONS}
                onChange={(v) => setFormat(v as 'wav' | 'mp3')}
                ariaLabel={t.tts.formatLabel}
              />
            </div>
          </div>

          <div className="field">
            <label>{t.tts.textLabel}</label>
            <textarea
              aria-label={t.tts.textLabel}
              className="textarea"
              style={{ minHeight: 110 }}
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder={t.tts.textPlaceholder}
            />
          </div>

          <div className="field">
            <label>{t.tts.presetsLabel}</label>
            <div className="preset-chips">
              {t.tts.presets.map((preset, idx) => (
                <button
                  key={idx}
                  type="button"
                  className="chip"
                  onClick={() => setText(preset)}
                >
                  #{idx + 1} {preset.slice(0, 30)}...
                </button>
              ))}
            </div>
          </div>

          <div className="field" data-tour="tts-clone-upload">
            <label>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                <Mic size={12} color="#38bdf8" />
                {t.tts.cloneLabel}
              </span>
              {activeModel?.supports_voice_clone && (
                <span className="meta-tag ok">{t.tts.cloneSupported}</span>
              )}
            </label>
            <input
              ref={fileRef}
              type="file"
              accept="audio/*"
              style={{ display: 'none' }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) handleRefAudio(f);
                e.target.value = '';
              }}
            />
            {refAudioName ? (
              <div className="toggle-row">
                <span style={{ fontSize: 12, color: '#34d399' }}>
                  {t.tts.cloneUploaded}: {refAudioName}
                </span>
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  onClick={() => {
                    setRefAudioName(null);
                    setRefAudioB64(null);
                  }}
                >
                  <X size={13} />
                  {t.tts.cloneClear}
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="btn"
                onClick={() => fileRef.current?.click()}
              >
                <Upload size={14} />
                {t.tts.cloneHint}
              </button>
            )}
          </div>

          {error && <div className="service-error-box" role="alert">{error}</div>}

          <button
            type="button"
            className="btn btn-primary"
            style={{ height: 40 }}
            disabled={synthesizing || !text.trim()}
            onClick={() => void handleSynthesize()}
          >
            {synthesizing ? <Loader2 size={15} className="spin" /> : <Volume2 size={15} />}
            {synthesizing ? t.tts.synthesizing : t.tts.synthesize}
          </button>
        </div>

        <div className="card" style={{ minHeight: 380 }}>
          <h3 style={{ fontSize: 15 }}>{t.tts.historyTitle}</h3>

          {(runtime.status === 'sleeping' || runtime.status === 'starting') && (
            <WakeStatusCard
              runtime={runtime}
              autoWake={autoWake}
              isWaiting={synthesizing}
              driveState={driveState}
              onConfirmDriveAuth={onConfirmDriveAuth}
              t={t}
              onStartService={onStartService}
            />
          )}

          {clips.length === 0 ? (
            <div className="empty-state">
              <Volume2 size={32} strokeWidth={1.5} aria-hidden="true" />
              <span className="empty-state-title">{t.tts.emptyHistoryTitle}</span>
              <span>{t.tts.emptyHistory}</span>
              <span className="empty-state-hint">{t.tts.emptyHistoryHint}</span>
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              {clips.map((clip) => (
                <div
                  key={clip.id}
                  style={{
                    padding: 12,
                    borderRadius: 'var(--radius-md)',
                    background: 'var(--bg-input)',
                    border: '1px solid var(--border)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                  }}
                >
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      fontSize: 12,
                      color: 'var(--text-secondary)',
                    }}
                  >
                    <span>
                      <strong>{clip.model}</strong> · {clip.voice} · {formatClockTime(clip.createdAt, t.locale)}
                    </span>
                    <a
                      className="btn btn-sm"
                      href={clip.url}
                      download={`tts-tr-${clip.id}.${clip.format}`}
                      style={{ textDecoration: 'none' }}
                    >
                      <Download size={12} />
                      {t.tts.downloadAudio}
                    </a>
                  </div>
                  <p style={{ fontSize: 12.5, color: 'var(--text-primary)' }}>{clip.text}</p>
                  <audio controls src={clip.url} style={{ width: '100%', height: 36 }} />
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
