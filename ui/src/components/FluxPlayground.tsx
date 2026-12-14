import React, { useEffect, useRef, useState } from 'react';
import {
  Download,
  History,
  Image as ImageIcon,
  Loader2,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import type {
  DriveConnectionState,
  ImageHistoryEntry,
  ModelEntry,
  ServiceRuntimeState,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import {
  buildAuthHeaders,
  clearImageHistory,
  deleteImageHistory,
  isTauriEnv,
  listImageHistory,
  saveImageHistory,
} from '../api/tauri';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';
import { WakeStatusCard } from './WakeStatusCard';
import { formatClockTime } from '../lib/datetime';
import { formatUserError } from '../i18n/errorMessages';

interface FluxPlaygroundProps {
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

const SIZE_OPTIONS: DarkSelectOption[] = [
  { value: '512x512', label: '512 x 512' },
  { value: '768x768', label: '768 x 768' },
  { value: '1024x1024', label: '1024 x 1024' },
  { value: '1024x768', label: '1024 x 768' },
  { value: '768x1024', label: '768 x 1024' },
  { value: '1280x720', label: '1280 x 720' },
];

const MAX_REF_FILE_MB = 10;
const MAX_REF_FILE_BYTES = MAX_REF_FILE_MB * 1024 * 1024;
const ALLOWED_REF_TYPES = new Set(['image/png', 'image/jpeg', 'image/webp']);

interface ReferenceImageItem {
  id: string;
  name: string;
  sizeBytes: number;
  dataUrl: string;
}

function readFileAsDataUrl(file: File, readErrorMessage: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(new Error(readErrorMessage));
    reader.readAsDataURL(file);
  });
}

function formatImageTime(iso: string, locale: string): string {
  return formatClockTime(iso, locale, { seconds: false }) ?? iso;
}

export const FluxPlayground: React.FC<FluxPlaygroundProps> = ({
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
  const [prompt, setPrompt] = useState('');
  const lastConsumedTokenRef = useRef<number | null>(null);
  const [negativePrompt, setNegativePrompt] = useState('');
  const [size, setSize] = useState('1024x1024');
  const [steps, setSteps] = useState(8);
  const [seed, setSeed] = useState('');
  const [loraRepo, setLoraRepo] = useState('');
  const [refImages, setRefImages] = useState<ReferenceImageItem[]>([]);
  const [refError, setRefError] = useState<string | null>(null);
  const [isDraggingRef, setIsDraggingRef] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [generating, setGenerating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [gallery, setGallery] = useState<ImageHistoryEntry[]>([]);
  const [previewItem, setPreviewItem] = useState<ImageHistoryEntry | null>(null);

  const selectedModel = models.find((m) => m.id === modelId);
  const supportsRefImages = Boolean(selectedModel?.supports_image_reference);
  const maxRefImages =
    selectedModel?.max_reference_images && selectedModel.max_reference_images > 0
      ? selectedModel.max_reference_images
      : 4;

  useEffect(() => {
    setModelId(selectedModelId);
  }, [selectedModelId]);

  useEffect(() => {
    if (!supportsRefImages) {
      setRefImages([]);
      setRefError(null);
    } else if (refImages.length > maxRefImages) {
      setRefImages((prev) => prev.slice(0, maxRefImages));
    }
  }, [supportsRefImages, maxRefImages, refImages.length]);

  const addReferenceFiles = async (fileList: FileList | File[]) => {
    setRefError(null);
    const incoming = Array.from(fileList);
    if (incoming.length === 0) return;

    const remaining = maxRefImages - refImages.length;
    if (remaining <= 0) {
      setRefError(t.flux.refLimitError.replace('{max}', String(maxRefImages)));
      return;
    }

    const accepted: ReferenceImageItem[] = [];
    for (const file of incoming) {
      if (accepted.length >= remaining) {
        setRefError(t.flux.refLimitError.replace('{max}', String(maxRefImages)));
        break;
      }
      const mime = (file.type || '').toLowerCase();
      if (!ALLOWED_REF_TYPES.has(mime)) {
        setRefError(t.flux.refTypeError);
        continue;
      }
      if (file.size > MAX_REF_FILE_BYTES) {
        setRefError(t.flux.refSizeError.replace('{mb}', String(MAX_REF_FILE_MB)));
        continue;
      }
      try {
        const dataUrl = await readFileAsDataUrl(file, t.flux.fileReadError.replace('{name}', file.name));
        accepted.push({
          id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
          name: file.name,
          sizeBytes: file.size,
          dataUrl,
        });
      } catch (e) {
        setRefError(formatUserError(e, t));
      }
    }
    if (accepted.length > 0) {
      setRefImages((prev) => [...prev, ...accepted].slice(0, maxRefImages));
    }
  };

  useEffect(() => {
    let active = true;
    void listImageHistory()
      .then((items) => {
        if (active && Array.isArray(items)) setGallery(items);
      })
      .catch(() => {
        // non-fatal
      });
    return () => {
      active = false;
    };
  }, []);

  const modelOptions: DarkSelectOption[] = models.map((m) => ({
    value: m.id,
    label: m.name,
    badge: m.recommended_gpu,
  }));

  const handleGenerate = async (overridePrompt?: string | unknown) => {
    const hasOverride = typeof overridePrompt === 'string';
    const activePrompt = (hasOverride ? overridePrompt : prompt).trim();
    if (!activePrompt || generating) return;
    if (hasOverride) {
      setPrompt(overridePrompt);
    }
    setGenerating(true);
    setError(null);

    const parsedSeed =
      seed.trim() !== '' && !Number.isNaN(Number(seed)) ? Number(seed) : null;

    try {
      let dataUrl: string;
      if (!isTauriEnv()) {
        const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512">
          <defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stop-color="#312e81"/><stop offset="100%" stop-color="#7c3aed"/>
          </linearGradient></defs>
          <rect width="512" height="512" fill="url(#g)"/>
          <text x="50%" y="46%" fill="#ffffff" font-family="sans-serif" font-size="22" text-anchor="middle">Image Mock (${size})</text>
          <text x="50%" y="55%" fill="#cbd5e1" font-family="sans-serif" font-size="14" text-anchor="middle">${activePrompt
            .slice(0, 46)
            .replace(/[<>&"]/g, '')}</text>
        </svg>`;
        dataUrl = `data:image/svg+xml;base64,${btoa(unescape(encodeURIComponent(svg)))}`;
        await new Promise((r) => setTimeout(r, 700));
      } else {
        const body: Record<string, unknown> = {
          model: modelId,
          prompt: activePrompt,
          size,
          steps,
          response_format: 'b64_json',
        };
        if (negativePrompt.trim()) body.negative_prompt = negativePrompt.trim();
        if (parsedSeed != null) body.seed = parsedSeed;
        if (loraRepo.trim()) body.lora_repo = loraRepo.trim();
        if (supportsRefImages && refImages.length > 0) {
          body.reference_images = refImages.map((item) => item.dataUrl);
        }

        const resp = await fetch(`${apiBaseUrl}/images/generations`, {
          method: 'POST',
          headers: buildAuthHeaders(apiKey),
          body: JSON.stringify(body),
        });
        if (!resp.ok) {
          throw new Error(`HTTP ${resp.status}: ${await resp.text()}`);
        }
        const json = await resp.json();
        const item = json?.data?.[0];
        if (item?.b64_json) {
          dataUrl = `data:image/png;base64,${item.b64_json}`;
        } else if (item?.url) {
          dataUrl = item.url;
        } else {
          throw new Error(t.flux.invalidImageResponse);
        }
      }

      const fallbackEntry: ImageHistoryEntry = {
        id: `local-${Date.now()}`,
        prompt: activePrompt,
        negative_prompt: negativePrompt.trim() || null,
        model_id: modelId,
        size,
        steps,
        seed: parsedSeed,
        lora_repo: loraRepo.trim() || null,
        created_at: new Date().toISOString(),
        data_url: dataUrl,
      };
      const savedRaw = await saveImageHistory({
        prompt: activePrompt,
        negative_prompt: negativePrompt.trim() || null,
        model_id: modelId,
        size,
        steps,
        seed: parsedSeed,
        lora_repo: loraRepo.trim() || null,
        data_url: dataUrl,
      }).catch((err) => {
        console.warn('[FluxPlayground] Failed to persist generated image:', err);
        return null;
      });
      const saved = savedRaw && typeof savedRaw.data_url === 'string' ? savedRaw : fallbackEntry;

      setGallery((prev) => [saved, ...prev.filter((i) => i.id !== saved.id)]);
    } catch (e) {
      setError(formatUserError(e, t));
    } finally {
      setGenerating(false);
    }
  };

  useEffect(() => {
    if (!pendingPrompt || !pendingPrompt.text.trim()) return;
    if (lastConsumedTokenRef.current === pendingPrompt.token) return;
    lastConsumedTokenRef.current = pendingPrompt.token;
    onPendingPromptConsumed?.();
    void handleGenerate(pendingPrompt.text);
    // Deliberately keyed on the prompt token only: re-running on every handler identity change would resend the prompt.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingPrompt?.token]);

  const downloadImage = (img: ImageHistoryEntry) => {
    const a = document.createElement('a');
    a.href = img.data_url;
    a.download = `image-${img.id}.png`;
    a.click();
  };

  const reuseImage = (img: ImageHistoryEntry) => {
    setPrompt(img.prompt);
    setNegativePrompt(img.negative_prompt ?? '');
    if (models.some((m) => m.id === img.model_id)) {
      setModelId(img.model_id);
    }
    setSize(img.size);
    setSteps(img.steps);
    setSeed(img.seed != null ? String(img.seed) : '');
    setLoraRepo(img.lora_repo ?? '');
  };

  const handleDeleteImage = async (id: string) => {
    try {
      const next = await deleteImageHistory(id);
      if (Array.isArray(next)) {
        setGallery(next);
      } else {
        setGallery((prev) => prev.filter((i) => i.id !== id));
      }
      if (previewItem?.id === id) setPreviewItem(null);
    } catch (e) {
      setError(formatUserError(e, t));
    }
  };

  const handleClearHistory = async () => {
    try {
      await clearImageHistory();
      setGallery([]);
      setPreviewItem(null);
    } catch (e) {
      setError(formatUserError(e, t));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 16, flex: 1 }}>
      <div className="section-header">
        <h2>{t.flux.title}</h2>
      </div>

      <div className="playground-layout">
        <div className="card" style={{ height: 'fit-content' }} data-tour="flux-controls">
          <div className="field">
            <label>{t.flux.modelLabel}</label>
            <DarkSelect
              value={modelId}
              options={modelOptions}
              onChange={(val) => {
                setModelId(val);
                onSelectModel?.(val);
              }}
              ariaLabel={t.flux.modelLabel}
            />
          </div>

          {supportsRefImages && (
            <div className="field" data-testid="flux-ref-images-field">
              <label>
                <span>{t.flux.refImagesLabel}</span>
                <span className="compact-tags">
                  <span className="meta-tag">
                    {refImages.length}/{maxRefImages}
                  </span>
                  <span className="meta-tag">≤{MAX_REF_FILE_MB}MB</span>
                </span>
              </label>
              <input
                ref={fileInputRef}
                type="file"
                accept="image/png,image/jpeg,image/webp"
                multiple
                style={{ display: 'none' }}
                onChange={(e) => {
                  if (e.target.files) {
                    void addReferenceFiles(e.target.files);
                  }
                  e.target.value = '';
                }}
              />
              <div
                role="button"
                tabIndex={0}
                className={`ref-dropzone${isDraggingRef ? ' dragging' : ''}${
                  refImages.length >= maxRefImages ? ' disabled' : ''
                }`}
                onClick={() => {
                  if (refImages.length < maxRefImages) {
                    fileInputRef.current?.click();
                  }
                }}
                onKeyDown={(e) => {
                  if ((e.key === 'Enter' || e.key === ' ') && refImages.length < maxRefImages) {
                    e.preventDefault();
                    fileInputRef.current?.click();
                  }
                }}
                onDragOver={(e) => {
                  e.preventDefault();
                  if (refImages.length < maxRefImages) setIsDraggingRef(true);
                }}
                onDragLeave={() => setIsDraggingRef(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  setIsDraggingRef(false);
                  if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
                    void addReferenceFiles(e.dataTransfer.files);
                  }
                }}
              >
                <span className="ref-dropzone-text">
                  <Upload size={14} />
                  <span>{t.flux.refDropHint}</span>
                </span>
                <span className="btn btn-sm" style={{ pointerEvents: 'none' }}>
                  {t.flux.refBrowse}
                </span>
              </div>
              {refError && (
                <div className="service-error-box" style={{ marginTop: 6 }}>
                  {refError}
                </div>
              )}
              {refImages.length > 0 && (
                <div className="ref-thumbs">
                  {refImages.map((item) => (
                    <div key={item.id} className="ref-thumb-card" title={item.name}>
                      <img src={item.dataUrl} alt={item.name} />
                      <button
                        type="button"
                        className="ref-thumb-remove"
                        aria-label={t.flux.removeRef.replace('{name}', item.name)}
                        onClick={(e) => {
                          e.stopPropagation();
                          setRefImages((prev) => prev.filter((x) => x.id !== item.id));
                          setRefError(null);
                        }}
                      >
                        <X size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="field">
            <label>{t.flux.promptLabel}</label>
            <textarea
              aria-label={t.flux.promptLabel}
              className="textarea"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={t.flux.promptPlaceholder}
            />
          </div>

          <div className="field">
            <label>{t.flux.negativeLabel}</label>
            <input
              aria-label={t.flux.negativeLabel}
              className="input"
              value={negativePrompt}
              onChange={(e) => setNegativePrompt(e.target.value)}
              placeholder={t.flux.negativePlaceholder}
            />
          </div>

          <div className="row-2">
            <div className="field">
              <label>{t.flux.sizeLabel}</label>
              <DarkSelect
                value={size}
                options={SIZE_OPTIONS}
                onChange={setSize}
                ariaLabel={t.flux.sizeLabel}
              />
            </div>

            <div className="field">
              <label>
                <span>{t.flux.stepsLabel}</span>
                <strong>{steps}</strong>
              </label>
              <input
                type="range"
                aria-label={t.flux.stepsLabel}
                min={1}
                max={50}
                value={steps}
                onChange={(e) => setSteps(Number(e.target.value))}
                style={{ marginTop: 8 }}
              />
            </div>
          </div>

          <div className="row-2">
            <div className="field">
              <label>{t.flux.seedLabel}</label>
              <input
                aria-label={t.flux.seedLabel}
                className="input"
                type="number"
                value={seed}
                onChange={(e) => setSeed(e.target.value)}
                placeholder={t.flux.seedPlaceholder}
              />
            </div>

            <div className="field">
              <label>{t.flux.loraLabel}</label>
              <input
                aria-label={t.flux.loraLabel}
                className="input"
                value={loraRepo}
                onChange={(e) => setLoraRepo(e.target.value)}
                placeholder={t.flux.loraPlaceholder}
              />
            </div>
          </div>

          {error && <div className="service-error-box">{error}</div>}

          <button
            type="button"
            className="btn btn-primary"
            style={{ height: 40 }}
            disabled={generating || !prompt.trim()}
            onClick={() => void handleGenerate()}
          >
            {generating ? <Loader2 size={15} className="spin" /> : <Sparkles size={15} />}
            {generating ? t.flux.generating : t.flux.generate}
          </button>
        </div>

        <div className="card" style={{ minHeight: 380 }} data-tour="flux-gallery">
          <div className="image-history-header">
            <span className="image-history-title">
              <History size={14} />
              <span>{t.flux.historyTitle}</span>
              <span className="active-vms-count">{gallery.length}</span>
            </span>
            {gallery.length > 0 && (
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={handleClearHistory}
              >
                <Trash2 size={12} />
                {t.flux.clearHistory}
              </button>
            )}
          </div>

          {(runtime.status === 'sleeping' || runtime.status === 'starting') && (
            <WakeStatusCard
              runtime={runtime}
              autoWake={autoWake}
              isWaiting={generating}
              driveState={driveState}
              onConfirmDriveAuth={onConfirmDriveAuth}
              t={t}
              onStartService={onStartService}
            />
          )}

          {gallery.length === 0 ? (
            <div className="empty-state">
              <ImageIcon size={32} strokeWidth={1.5} aria-hidden="true" />
              <span className="empty-state-title">{t.flux.emptyGalleryTitle}</span>
              <span>{t.flux.emptyGallery}</span>
              <span className="empty-state-hint">{t.flux.emptyGalleryHint}</span>
            </div>
          ) : (
            <div className="image-gallery">
              {gallery.map((img) => (
                <div key={img.id} className="gallery-item">
                  <img
                    src={img.data_url}
                    alt={img.prompt}
                    style={{ cursor: 'pointer' }}
                    onClick={() => setPreviewItem(img)}
                  />
                  <div className="gallery-item-meta">
                    <div className="gallery-item-prompt" title={img.prompt}>
                      {img.prompt}
                    </div>
                    <div className="gallery-item-footer">
                      <span>
                        {img.size} · {formatImageTime(img.created_at, t.locale)}
                      </span>
                      <div className="gallery-item-actions">
                        <button
                          type="button"
                          className="btn btn-sm btn-ghost"
                          aria-label={t.flux.reusePrompt}
                          title={t.flux.reusePrompt}
                          onClick={() => reuseImage(img)}
                        >
                          <RotateCcw size={12} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          aria-label={t.flux.downloadPng}
                          title={t.flux.downloadPng}
                          onClick={() => downloadImage(img)}
                        >
                          <Download size={12} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-ghost"
                          aria-label={t.flux.deleteImage}
                          title={t.flux.deleteImage}
                          onClick={() => void handleDeleteImage(img.id)}
                        >
                          <Trash2 size={12} />
                        </button>
                      </div>
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>

      {previewItem && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          onClick={() => setPreviewItem(null)}
        >
          <div
            className="image-lightbox"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="image-lightbox-top">
              <span className="image-lightbox-meta">
                {previewItem.model_id} · {previewItem.size} · {previewItem.steps} {t.flux.stepsLabel}
              </span>
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    reuseImage(previewItem);
                    setPreviewItem(null);
                  }}
                >
                  <RotateCcw size={12} />
                  {t.flux.reusePrompt}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => downloadImage(previewItem)}
                >
                  <Download size={12} />
                  {t.flux.downloadPng}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  onClick={() => setPreviewItem(null)}
                >
                  <X size={14} />
                </button>
              </div>
            </div>
            <img src={previewItem.data_url} alt={previewItem.prompt} />
            <div className="image-lightbox-prompt">{previewItem.prompt}</div>
          </div>
        </div>
      )}
    </div>
  );
};
