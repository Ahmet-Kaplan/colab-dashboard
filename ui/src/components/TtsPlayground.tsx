import React, { useEffect, useRef, useState } from 'react';
import { Download, Loader2, Mic, Play, Square, Upload, Volume2, X } from 'lucide-react';
import type {
  AudioPlaybackCapabilities,
  DriveConnectionState,
  LanguageCode,
  ModelEntry,
  ServiceRuntimeState,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import {
  buildAuthHeaders,
  getAudioPlaybackCapabilities,
  isTauriEnv,
  playAudioClip,
  stopAudioClip,
} from '../api/tauri';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';
import { WakeStatusCard } from './WakeStatusCard';
import { formatClockTime } from '../lib/datetime';
import { formatUserError } from '../i18n/errorMessages';
import {
  groupTtsModels,
  ttsModelName,
  ttsLanguageOptions,
  ttsVariant,
  getDefaultLanguageForModel,
  getDefaultVoiceForModelLanguage,
  getEngineVoicesForLanguage,
  getPresetsForLanguage,
  getSupportedLanguagesForModel,
  isBuiltInPresetText,
  requiresReferenceAudio,
} from '../lib/ttsLanguages';

interface AudioClip {
  id: number;
  url: string;
  blob: Blob;
  model: string;
  language: string;
  voice: string;
  format: 'wav' | 'mp3';
  text: string;
  createdAt: string;
}

const FAIL_SAFE_AUDIO_CAPS: AudioPlaybackCapabilities = {
  webview_audio_supported: false,
  native_playback_available: false,
  native_player: null,
  missing_gstreamer_elements: [],
};

async function blobToBase64(blob: Blob): Promise<string> {
  if (typeof blob.arrayBuffer === 'function') {
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let binary = '';
    const chunkSize = 0x8000;
    for (let i = 0; i < bytes.length; i += chunkSize) {
      binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
    }
    return btoa(binary);
  }
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        const idx = reader.result.indexOf(',');
        resolve(idx >= 0 ? reader.result.slice(idx + 1) : reader.result);
      } else {
        reject(new Error('Failed to encode audio clip'));
      }
    };
    reader.onerror = () => reject(reader.error ?? new Error('Failed to read audio clip'));
    reader.readAsDataURL(blob);
  });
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
  speechLanguage?: string;
  onSpeechLanguageChange?: (code: string) => void;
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
  speechLanguage,
  onSpeechLanguageChange,
}) => {
  const initialModel = models.find((m) => m.id === selectedModelId) ?? models[0];
  const initialLanguage = speechLanguage !== undefined &&
    getSupportedLanguagesForModel(initialModel).includes(speechLanguage)
      ? speechLanguage : getDefaultLanguageForModel(initialModel);
  const initialVoice = getDefaultVoiceForModelLanguage(initialModel, initialLanguage);

  const [modelId, setModelId] = useState(selectedModelId);
  const [language, setLanguage] = useState(initialLanguage);
  const [voice, setVoice] = useState(initialVoice);
  const [format, setFormat] = useState<'wav' | 'mp3'>('wav');
  const [text, setText] = useState(
    () => initialLanguage ? getPresetsForLanguage(initialLanguage, [])[0] ?? '' : ''
  );
  const [refAudioName, setRefAudioName] = useState<string | null>(null);
  const [refAudioB64, setRefAudioB64] = useState<string | null>(null);
  const [refText, setRefText] = useState('');
  const [synthesizing, setSynthesizing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [clips, setClips] = useState<AudioClip[]>([]);
  const [audioCaps, setAudioCaps] = useState<AudioPlaybackCapabilities | null>(null);
  const [playingClipId, setPlayingClipId] = useState<number | null>(null);

  const fileRef = useRef<HTMLInputElement | null>(null);
  const lastConsumedTokenRef = useRef<number | null>(null);
  const audioCapsPromiseRef = useRef<Promise<AudioPlaybackCapabilities> | null>(null);
  const playingClipIdRef = useRef<number | null>(null);
  const clipUrlsRef = useRef<string[]>([]);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    const probe = getAudioPlaybackCapabilities()
      .catch(() => FAIL_SAFE_AUDIO_CAPS);
    audioCapsPromiseRef.current = probe;
    void probe.then((caps) => {
      if (mountedRef.current) {
        setAudioCaps(caps);
      }
    });
    return () => {
      mountedRef.current = false;
      if (playingClipIdRef.current !== null) {
        playingClipIdRef.current = null;
        void stopAudioClip().catch(() => {});
      }
      if (typeof URL.revokeObjectURL === 'function') {
        for (const url of clipUrlsRef.current) {
          URL.revokeObjectURL(url);
        }
      }
      clipUrlsRef.current = [];
    };
  }, []);

  const uiLang: LanguageCode = t.locale.toLowerCase().startsWith('tr') ? 'tr' : 'en';
  const selected = models.find(m => m.id === modelId);
  const activeModel = selected && getSupportedLanguagesForModel(selected).includes(language)
    ? selected : undefined;
  const fixedLanguage = !language;
  const engineVoices = getEngineVoicesForLanguage(activeModel, language);
  const activePresets = language ? getPresetsForLanguage(language, []) : [];
  const languageOptions = ttsLanguageOptions(models, uiLang, t.models.unknownLanguage)
    .map(option => ({ ...option, badge: option.value.toUpperCase() }));
  const modelOptions = groupTtsModels(models, language).map(({model, group}) => ({
    value: model.id,
    label: ttsModelName(model, language),
    group: t.models[group],
    badge: model.supports_voice_clone ? t.tts.cloneSupported : model.recommended_gpu,
  }));

  // Catalog polling must not reset a pending language choice or a typed voice.
  const lastSelectedId = useRef(selectedModelId);
  useEffect(() => {
    if (lastSelectedId.current === selectedModelId) return;
    lastSelectedId.current = selectedModelId;
    if (selectedModelId === modelId) return;
    const next = models.find(m => m.id === selectedModelId);
    const lang = getSupportedLanguagesForModel(next).includes(language)
      ? language : getDefaultLanguageForModel(next);
    setModelId(selectedModelId);
    setLanguage(lang);
    setVoice(getDefaultVoiceForModelLanguage(next, lang));
  }, [selectedModelId, models, modelId, language]);

  const handleModelSelect = (nextId: string) => {
    const next = models.find(m => m.id === nextId);
    if (!next || !getSupportedLanguagesForModel(next).includes(language)) return;
    setModelId(nextId);
    setVoice(getDefaultVoiceForModelLanguage(next, language));
    setError(null);
    onSpeechLanguageChange?.(language);
    onSelectModel?.(nextId);
  };

  const handleLanguageSelect = (nextLang: string) => {
    setLanguage(nextLang);
    setError(null);
    const compatible = selected && getSupportedLanguagesForModel(selected).includes(nextLang);
    setVoice(compatible ? getDefaultVoiceForModelLanguage(selected, nextLang) : '');
    if (compatible) onSpeechLanguageChange?.(nextLang);
    if (isBuiltInPresetText(text, t.tts.presets)) {
      setText(nextLang ? getPresetsForLanguage(nextLang, [])[0] ?? '' : '');
    }
  };

  const handleRefAudio = (file: File) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        const idx = reader.result.indexOf(',');
        setRefAudioB64(idx >= 0 ? reader.result.slice(idx + 1) : reader.result);
        setRefAudioName(file.name);
        setError(null);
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

    if (!activeModel) {
      setError(t.tts.unsupportedLanguage);
      return;
    }
    if (requiresReferenceAudio(activeModel) && !refAudioB64) {
      setError(t.tts.refAudioRequired);
      return;
    }

    setSynthesizing(true);
    setError(null);

    try {
      let blob: Blob;
      const resolvedVoice =
        voice.trim() || getDefaultVoiceForModelLanguage(activeModel, language);
      if (!isTauriEnv()) {
        await new Promise((r) => setTimeout(r, 500));
        blob = createSilentWavBlob();
      } else {
        const body: Record<string, unknown> = {
          model: modelId,
          voice: resolvedVoice,
          ...(!fixedLanguage && { language }),
          input: activeText,
          response_format: format,
        };
        if (refAudioB64 && activeModel.supports_voice_clone) {
          body.reference_audio_b64 = refAudioB64;
          if (refText.trim()) {
            body.reference_text = refText.trim();
          }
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

      if (audioCaps === null && audioCapsPromiseRef.current) {
        const resolvedCaps = await audioCapsPromiseRef.current;
        if (mountedRef.current) {
          setAudioCaps(resolvedCaps);
        }
      }

      const url = URL.createObjectURL(blob);
      clipUrlsRef.current.push(url);
      setClips((prev) => [
        {
          id: Date.now(),
          url,
          blob,
          model: modelId,
          language: fixedLanguage ? '' : language,
          voice: resolvedVoice,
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

  const handleToggleNativePlayback = async (clip: AudioClip) => {
    if (playingClipIdRef.current === clip.id) {
      playingClipIdRef.current = null;
      setPlayingClipId(null);
      try {
        await stopAudioClip();
      } catch (e) {
        if (mountedRef.current) {
          setError(formatUserError(e, t));
        }
      }
      return;
    }

    setError(null);
    playingClipIdRef.current = clip.id;
    setPlayingClipId(clip.id);
    try {
      const audioB64 = await blobToBase64(clip.blob);
      if (!mountedRef.current || playingClipIdRef.current !== clip.id) return;
      await playAudioClip(audioB64, clip.format);
    } catch (e) {
      if (mountedRef.current) {
        setError(formatUserError(e, t));
      }
    } finally {
      if (mountedRef.current && playingClipIdRef.current === clip.id) {
        playingClipIdRef.current = null;
        setPlayingClipId(null);
      }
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
          <div className="field" data-testid="tts-language-select">
            <label>{t.tts.languageLabel}</label>
            <DarkSelect
              value={language}
              options={languageOptions}
              onChange={handleLanguageSelect}
              ariaLabel={t.tts.languageLabel}
            />
          </div>

          <div className="field" data-tour="tts-model-select">
            <label>{t.tts.modelLabel}</label>
            <DarkSelect
              value={activeModel?.id ?? ''}
              options={modelOptions}
              onChange={handleModelSelect}
              placeholder={t.models.pickModel}
              ariaLabel={t.tts.modelLabel}
            />
          </div>

          <div className="row-2">
            <div className="field">
              <label>{t.tts.voiceLabel}</label>
              <input
                aria-label={t.tts.voiceLabel}
                disabled={!activeModel}
                readOnly={!!activeModel && !!ttsVariant(activeModel, language)}
                list="tts-voice-presets"
                className="input"
                value={voice}
                onChange={(e) => setVoice(e.target.value)}
              />
              <datalist id="tts-voice-presets">
                {engineVoices.map((v) => (
                  <option key={v} value={v} />
                ))}
              </datalist>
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

          {activePresets.length > 0 && <div className="field">
            <label>{t.tts.presetsLabel}</label>
            <div className="preset-chips">
              {activePresets.map((preset, idx) => (
                <button
                  key={`${language}-${idx}`}
                  type="button"
                  className="chip"
                  onClick={() => setText(preset)}
                >
                  #{idx + 1} {preset.slice(0, 30)}...
                </button>
              ))}
            </div>
          </div>}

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
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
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
                      setRefText('');
                    }}
                  >
                    <X size={13} />
                    {t.tts.cloneClear}
                  </button>
                </div>
                <input
                  aria-label={t.tts.refTextLabel}
                  className="input"
                  value={refText}
                  onChange={(e) => setRefText(e.target.value)}
                  placeholder={t.tts.refTextPlaceholder}
                />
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
            disabled={!activeModel || synthesizing || !text.trim()}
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

          {audioCaps && !audioCaps.webview_audio_supported && (
            <div
              role="status"
              style={{
                fontSize: 12,
                color: 'var(--text-secondary)',
                padding: '8px 10px',
                borderRadius: 'var(--radius-md)',
                background: 'var(--bg-input)',
                border: '1px solid var(--border)',
              }}
            >
              {audioCaps.native_playback_available && audioCaps.native_player
                ? t.tts.nativePlaybackNotice.replace('{player}', audioCaps.native_player)
                : t.tts.noPlaybackNotice}
            </div>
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
                      <strong>{clip.model}</strong> · {clip.language && `${clip.language.toUpperCase()} ·`} {clip.voice} ·{' '}
                      {formatClockTime(clip.createdAt, t.locale)}
                    </span>
                    <a
                      className="btn btn-sm"
                      href={clip.url}
                      download={`tts-${clip.language ? clip.language + '-' : ''}${clip.id}.${clip.format}`}
                      style={{ textDecoration: 'none' }}
                    >
                      <Download size={12} />
                      {t.tts.downloadAudio}
                    </a>
                  </div>
                  <p style={{ fontSize: 12.5, color: 'var(--text-primary)' }}>{clip.text}</p>
                  {audioCaps?.webview_audio_supported ? (
                    <audio controls src={clip.url} style={{ width: '100%', height: 36 }} />
                  ) : audioCaps?.native_playback_available ? (
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      <button
                        type="button"
                        className={`btn btn-sm ${playingClipId === clip.id ? 'btn-primary' : ''}`}
                        onClick={() => void handleToggleNativePlayback(clip)}
                      >
                        {playingClipId === clip.id ? <Square size={12} /> : <Play size={12} />}
                        {playingClipId === clip.id ? t.tts.stopAudio : t.tts.playAudio}
                      </button>
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
