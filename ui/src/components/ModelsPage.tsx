import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Boxes,
  Check,
  CheckCircle2,
  Cloud,
  File as FileIcon,
  Folder,
  HardDrive,
  Image as ImageIcon,
  KeyRound,
  Loader2,
  MessageSquare,
  Pencil,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Volume2,
  X,
} from 'lucide-react';
import {
  INFERENCE_SERVICE_IDS,
  type AppConfig,
  type DriveBrowseResult,
  type DriveConnectionState,
  type GpuType,
  type InferenceServiceId,
  type ModelEntry,
  type ModelInspectionResult,
  type ModelSource,
  type ServiceRuntimeState,
} from '../types/api';
import type { Translations } from '../i18n/translations';
import { browseDriveModels, inspectDriveModel, inspectHfModel } from '../api/tauri';
import { formatUserError } from '../i18n/errorMessages';
import { formatNumber } from '../lib/format';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';
import { GPU_OPTIONS } from './settings/shared';

const WIZARD_STEPS = ['service', 'source', 'details', 'review'] as const;
type WizardStep = (typeof WIZARD_STEPS)[number];

type FilterId = 'all' | InferenceServiceId;

interface ModelsPageProps {
  config: AppConfig;
  catalog: ModelEntry[];
  services: Record<InferenceServiceId, ServiceRuntimeState>;
  driveState?: DriveConnectionState;
  t: Translations;
  onAddCustomModel: (model: ModelEntry) => Promise<void>;
  onRemoveCustomModel: (modelId: string) => Promise<void>;
  onSelectModelForService: (service: InferenceServiceId, modelId: string, saved?: ModelEntry) => void;
  onOpenDriveSettings: () => void;
  onOpenHfSettings: () => void;
}

function formatBytes(bytes: number | null | undefined, locale: string): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes >= 1024 * 1024 * 1024) {
    return `${formatNumber(bytes / (1024 * 1024 * 1024), locale, 2)} GB`;
  }
  if (bytes >= 1024 * 1024) {
    return `${formatNumber(bytes / (1024 * 1024), locale, 1)} MB`;
  }
  if (bytes >= 1024) {
    return `${formatNumber(bytes / 1024, locale, 0)} KB`;
  }
  return `${bytes} B`;
}

function formatLabel(format: string | null | undefined, t: Translations): string {
  const f = t.models.formats;
  switch (format) {
    case 'transformers_safetensors':
      return f.transformers_safetensors;
    case 'diffusers_safetensors':
      return f.diffusers_safetensors;
    case 'vits_safetensors':
      return f.vits_safetensors;
    case 'piper_onnx':
      return f.piper_onnx;
    default:
      return f.unknown;
  }
}

function rejectionText(inspection: ModelInspectionResult, t: Translations): string {
  const map = t.models.wizard.rejections as Record<string, string | undefined>;
  if (inspection.rejection_code && map[inspection.rejection_code]) {
    return map[inspection.rejection_code]!;
  }
  return inspection.rejection_reason
    ? formatUserError(inspection.rejection_reason, t)
    : t.models.wizard.rejections.unsupported_format;
}

function serviceIcon(service: InferenceServiceId, size = 16): React.ReactNode {
  switch (service) {
    case 'qwen_vl':
      return <MessageSquare size={size} aria-hidden="true" />;
    case 'flux':
      return <ImageIcon size={size} aria-hidden="true" />;
    case 'tts_tr':
      return <Volume2 size={size} aria-hidden="true" />;
  }
}

function modelSourceOf(model: ModelEntry): ModelSource {
  if (
    model.source === 'google_drive' ||
    Boolean(model.drive_path?.trim()) ||
    model.hf_repo.trim().startsWith('drive:')
  ) {
    return 'google_drive';
  }
  return 'hugging_face';
}

function modelLocationDisplay(model: ModelEntry): string {
  if (modelSourceOf(model) === 'google_drive') {
    if (model.drive_path?.trim()) return model.drive_path.trim();
    const rel = model.hf_repo.trim().replace(/^drive:/, '').replace(/^\/+/, '');
    return `/content/drive/MyDrive/${rel}`;
  }
  return model.hf_repo;
}

export const ModelsPage: React.FC<ModelsPageProps> = ({
  config,
  catalog,
  services,
  t,
  onAddCustomModel,
  onRemoveCustomModel,
  onSelectModelForService,
  onOpenDriveSettings,
  onOpenHfSettings,
}) => {
  const m = t.models;
  const w = t.models.wizard;

  const [filter, setFilter] = useState<FilterId>('all');
  const [wizardOpen, setWizardOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [step, setStep] = useState<WizardStep>('service');

  // Wizard fields
  const [service, setService] = useState<InferenceServiceId>('qwen_vl');
  const [source, setSource] = useState<ModelSource>('hugging_face');
  const [hfRepo, setHfRepo] = useState('');
  const [drivePath, setDrivePath] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [recommendedGpu, setRecommendedGpu] = useState<GpuType>('L4');
  const [vramGb, setVramGb] = useState('16');
  const [supportsVision, setSupportsVision] = useState(false);
  const [supportsImageRef, setSupportsImageRef] = useState(false);
  const [defaultVoice, setDefaultVoice] = useState('');
  const [requiresHfToken, setRequiresHfToken] = useState(false);
  const [selectOnSave, setSelectOnSave] = useState(true);

  // Validation state
  const [validating, setValidating] = useState(false);
  const [inspection, setInspection] = useState<ModelInspectionResult | null>(null);
  const [inspectionError, setInspectionError] = useState<string | null>(null);
  const [validatedInputKey, setValidatedInputKey] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  // Drive browser state
  const [browseSubpath, setBrowseSubpath] = useState('');
  const [browseResult, setBrowseResult] = useState<DriveBrowseResult | null>(null);
  const [browseLoading, setBrowseLoading] = useState(false);
  const [browseError, setBrowseError] = useState<string | null>(null);
  const browseRequestId = useRef(0);

  const currentInputKey = `${service}|${source}|${
    source === 'hugging_face' ? hfRepo.trim() : drivePath.trim()
  }`;
  const isValidatedCurrent =
    inspection != null && inspection.valid && validatedInputKey === currentInputKey;

  const customModels = useMemo(
    () =>
      config.custom_models.filter((entry) =>
        (INFERENCE_SERVICE_IDS as readonly string[]).includes(entry.service)
      ),
    [config.custom_models]
  );

  const filteredCustomModels = useMemo(
    () => (filter === 'all' ? customModels : customModels.filter((item) => item.service === filter)),
    [customModels, filter]
  );

  const catalogByService = useMemo(() => {
    const grouped: Record<InferenceServiceId, ModelEntry[]> = {
      qwen_vl: [],
      flux: [],
      tts_tr: [],
    };
    for (const entry of catalog) {
      if ((INFERENCE_SERVICE_IDS as readonly string[]).includes(entry.service)) {
        grouped[entry.service as InferenceServiceId].push(entry);
      }
    }
    return grouped;
  }, [catalog]);

  const loadDriveFolder = useCallback(
    async (subpath: string) => {
      const reqId = ++browseRequestId.current;
      setBrowseLoading(true);
      setBrowseError(null);
      try {
        const res = await browseDriveModels(subpath);
        if (reqId !== browseRequestId.current) return;
        setBrowseResult(res);
        setBrowseSubpath(res.current_subpath);
      } catch (err) {
        if (reqId !== browseRequestId.current) return;
        setBrowseError(formatUserError(err, t));
      } finally {
        if (reqId === browseRequestId.current) {
          setBrowseLoading(false);
        }
      }
    },
    [t]
  );

  useEffect(() => {
    if (wizardOpen && step === 'source' && source === 'google_drive' && browseResult === null && !browseLoading) {
      void loadDriveFolder(browseSubpath);
    }
  }, [wizardOpen, step, source, browseResult, browseLoading, browseSubpath, loadDriveFolder]);

  const resetWizard = (nextOpen = false) => {
    setWizardOpen(nextOpen);
    setEditingId(null);
    setStep('service');
    setService('qwen_vl');
    setSource('hugging_face');
    setHfRepo('');
    setDrivePath('');
    setDisplayName('');
    setRecommendedGpu('L4');
    setVramGb('16');
    setSupportsVision(false);
    setSupportsImageRef(false);
    setDefaultVoice('');
    setRequiresHfToken(false);
    setSelectOnSave(true);
    setInspection(null);
    setInspectionError(null);
    setValidatedInputKey(null);
    setBrowseSubpath('');
    setBrowseResult(null);
    setBrowseError(null);
  };

  const openAddWizard = () => {
    resetWizard(true);
  };

  const openEditWizard = (entry: ModelEntry) => {
    const src = modelSourceOf(entry);
    const svc = entry.service as InferenceServiceId;
    const loc = src === 'google_drive' ? modelLocationDisplay(entry) : entry.hf_repo;
    setWizardOpen(true);
    setEditingId(entry.id);
    setStep('details');
    setService(svc);
    setSource(src);
    setHfRepo(src === 'hugging_face' ? entry.hf_repo : '');
    setDrivePath(src === 'google_drive' ? loc : '');
    setDisplayName(entry.name);
    setRecommendedGpu(entry.recommended_gpu);
    setVramGb(String(entry.vram_gb || (svc === 'flux' ? 24 : svc === 'tts_tr' ? 4 : 16)));
    setSupportsVision(Boolean(entry.supports_vision));
    setSupportsImageRef(Boolean(entry.supports_image_reference));
    setDefaultVoice(entry.default_voice ?? '');
    setRequiresHfToken(Boolean(entry.requires_hf_token));
    setSelectOnSave(config.services[svc]?.selected_model_id === entry.id);
    const syntheticInspection: ModelInspectionResult = {
      source: src,
      service: svc,
      valid: true,
      normalized_ref: entry.hf_repo,
      drive_path: src === 'google_drive' ? loc : null,
      detected_format: entry.model_format ?? null,
      suggested_name: entry.name,
      recommended_gpu: entry.recommended_gpu,
      estimated_vram_gb: entry.vram_gb,
      total_size_bytes: null,
      file_count: 0,
      supports_vision: Boolean(entry.supports_vision),
      requires_hf_token: Boolean(entry.requires_hf_token),
      rejection_code: null,
      rejection_reason: null,
      sample_files: [],
    };
    setInspection(syntheticInspection);
    setInspectionError(null);
    setValidatedInputKey(`${svc}|${src}|${loc}`);
    setBrowseResult(null);
    setBrowseError(null);
  };

  const handleSelectService = (next: InferenceServiceId) => {
    if (next === service) return;
    setService(next);
    setInspection(null);
    setInspectionError(null);
    setValidatedInputKey(null);
    setRecommendedGpu(next === 'flux' ? 'A100' : next === 'tts_tr' ? 'T4' : 'L4');
    setVramGb(next === 'flux' ? '24' : next === 'tts_tr' ? '4' : '16');
  };

  const handleSelectSource = (next: ModelSource) => {
    if (next === source) return;
    setSource(next);
    setInspection(null);
    setInspectionError(null);
    setValidatedInputKey(null);
    if (next === 'google_drive') {
      setRequiresHfToken(false);
    }
  };

  const runValidation = async (overridePath?: string) => {
    const rawTarget =
      overridePath !== undefined
        ? overridePath.trim()
        : source === 'hugging_face'
          ? hfRepo.trim()
          : drivePath.trim();
    if (!rawTarget || validating) return;

    if (overridePath !== undefined) {
      if (source === 'google_drive') setDrivePath(rawTarget);
      else setHfRepo(rawTarget);
    }

    setValidating(true);
    setInspectionError(null);
    try {
      const res =
        source === 'hugging_face'
          ? await inspectHfModel(service, rawTarget)
          : await inspectDriveModel(service, rawTarget);
      setInspection(res);
      if (res.valid) {
        const finalTarget =
          source === 'google_drive' ? (res.drive_path ?? rawTarget) : res.normalized_ref;
        if (source === 'google_drive') setDrivePath(finalTarget);
        else setHfRepo(finalTarget);
        setValidatedInputKey(`${service}|${source}|${finalTarget}`);
        if (!editingId || !displayName.trim()) {
          setDisplayName(res.suggested_name);
        }
        setRecommendedGpu(res.recommended_gpu);
        setVramGb(String(res.estimated_vram_gb));
        if (service === 'qwen_vl') setSupportsVision(res.supports_vision);
        if (source === 'hugging_face') setRequiresHfToken(res.requires_hf_token);
      } else {
        setValidatedInputKey(null);
      }
    } catch (err) {
      setInspection(null);
      setValidatedInputKey(null);
      setInspectionError(formatUserError(err, t));
    } finally {
      setValidating(false);
    }
  };

  const canReachStep = (target: WizardStep): boolean => {
    if (target === 'service' || target === 'source') return true;
    if (target === 'details') return isValidatedCurrent;
    return isValidatedCurrent && displayName.trim().length > 0;
  };

  const moveStep = (target: WizardStep) => {
    if (!canReachStep(target)) return;
    setStep(target);
    document.getElementById(`models-wizard-tab-${target}`)?.focus();
  };

  const handleStepKey = (event: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
    const last = WIZARD_STEPS.length - 1;
    let nextIdx: number | null = null;
    if (event.key === 'ArrowLeft') nextIdx = index === 0 ? last : index - 1;
    else if (event.key === 'ArrowRight') nextIdx = index === last ? 0 : index + 1;
    else if (event.key === 'Home') nextIdx = 0;
    else if (event.key === 'End') nextIdx = last;
    if (nextIdx === null) return;
    event.preventDefault();
    const target = WIZARD_STEPS[nextIdx];
    if (canReachStep(target)) moveStep(target);
  };

  const handleSaveModel = async () => {
    if (!isValidatedCurrent || !inspection || !displayName.trim() || saving) return;
    setSaving(true);
    try {
      const normalizedRef = inspection.normalized_ref;
      const slug = normalizedRef
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-|-$/g, '')
        .slice(0, 40);
      const id = editingId ?? `custom-${service}-${slug || 'model'}-${Date.now().toString(36)}`;
      const parsedVram = Number.parseFloat(vramGb);
      const safeVram =
        Number.isFinite(parsedVram) && parsedVram > 0 ? parsedVram : inspection.estimated_vram_gb;
      const driveVmPath =
        source === 'google_drive' ? (inspection.drive_path ?? drivePath.trim()) : null;

      const entry: ModelEntry = {
        id,
        service,
        name: displayName.trim(),
        hf_repo: normalizedRef,
        source,
        drive_path: driveVmPath,
        model_format: inspection.detected_format ?? null,
        recommended_gpu: recommendedGpu,
        vram_gb: safeVram,
        description_en: driveVmPath ?? normalizedRef,
        description_tr: driveVmPath ?? normalizedRef,
        supports_vision: service === 'qwen_vl' ? supportsVision : false,
        supports_voice_clone: false,
        supports_image_reference: service === 'flux' ? supportsImageRef : false,
        max_reference_images: service === 'flux' && supportsImageRef ? 4 : 0,
        default_voice:
          service === 'tts_tr' && defaultVoice.trim() ? defaultVoice.trim() : null,
        default_lora: null,
        requires_hf_token: source === 'hugging_face' ? requiresHfToken : false,
        custom_allowed: true,
        is_custom: true,
      };

      await onAddCustomModel(entry);
      if (selectOnSave) {
        onSelectModelForService(service, entry.id, entry);
      }
      resetWizard(false);
    } catch {
      // Parent toast surfaces the sanitized error; keep wizard inputs intact for retry.
    } finally {
      setSaving(false);
    }
  };

  const stepIndex = WIZARD_STEPS.indexOf(step);
  const stepLabels: Record<WizardStep, string> = {
    service: w.stepService,
    source: w.stepSource,
    details: w.stepDetails,
    review: w.stepReview,
  };

  const breadcrumbs = browseSubpath ? browseSubpath.split('/').filter(Boolean) : [];

  return (
    <div className="models-page" data-testid="models-page">
      <div className="section-header">
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <Boxes size={20} style={{ color: 'var(--accent-hover)' }} aria-hidden="true" />
          <h2>{m.title}</h2>
        </div>

        <button
          type="button"
          className={wizardOpen ? 'btn' : 'btn btn-primary'}
          data-testid="models-toggle-wizard"
          onClick={() => (wizardOpen ? resetWizard(false) : openAddWizard())}
        >
          {wizardOpen ? (
            <>
              <X size={14} aria-hidden="true" />
              {m.closeWizard}
            </>
          ) : (
            <>
              <Plus size={14} aria-hidden="true" />
              {m.addModel}
            </>
          )}
        </button>
      </div>

      {/* Add / Edit Custom Model Wizard */}
      {wizardOpen && (
        <section
          className="card models-wizard-card"
          aria-label={editingId ? m.editModel : m.addModel}
          data-testid="models-wizard"
        >
          <div className="access-steps" role="tablist" aria-label={w.stepsLabel}>
            {WIZARD_STEPS.map((id, idx) => {
              const selected = step === id;
              const reachable = canReachStep(id);
              const completed = idx < stepIndex && reachable;
              return (
                <React.Fragment key={id}>
                  {idx > 0 && <i aria-hidden="true" />}
                  <button
                    type="button"
                    role="tab"
                    id={`models-wizard-tab-${id}`}
                    aria-selected={selected}
                    aria-controls={`models-wizard-panel-${id}`}
                    tabIndex={selected ? 0 : -1}
                    disabled={!reachable}
                    onClick={() => moveStep(id)}
                    onKeyDown={(e) => handleStepKey(e, idx)}
                  >
                    <span>{completed ? <Check size={13} aria-hidden="true" /> : idx + 1}</span>
                    {stepLabels[id]}
                  </button>
                </React.Fragment>
              );
            })}
          </div>

          <div className="access-content">
            {/* Step 1: Service & Source */}
            <div
              role="tabpanel"
              id="models-wizard-panel-service"
              aria-labelledby="models-wizard-tab-service"
              hidden={step !== 'service'}
            >
              <div className="field">
                <label>{w.chooseService}</label>
                <div className="models-choice-grid" role="group" aria-label={w.chooseService}>
                  {INFERENCE_SERVICE_IDS.map((sid) => {
                    const active = service === sid;
                    return (
                      <button
                        key={sid}
                        type="button"
                        className={`models-choice-card ${active ? 'selected' : ''}`}
                        aria-pressed={active}
                        data-testid={`wizard-service-${sid}`}
                        onClick={() => handleSelectService(sid)}
                      >
                        <span className="models-choice-icon">{serviceIcon(sid, 17)}</span>
                        <span className="models-choice-title">{t.services[sid].title}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="field">
                <label>{w.chooseSource}</label>
                <div className="models-choice-grid models-choice-grid-2" role="group" aria-label={w.chooseSource}>
                  <button
                    type="button"
                    className={`models-choice-card ${source === 'hugging_face' ? 'selected' : ''}`}
                    aria-pressed={source === 'hugging_face'}
                    data-testid="wizard-source-hugging_face"
                    onClick={() => handleSelectSource('hugging_face')}
                  >
                    <span className="models-choice-icon">
                      <Cloud size={17} aria-hidden="true" />
                    </span>
                    <span className="models-choice-title">{m.sourceHf}</span>
                  </button>

                  <button
                    type="button"
                    className={`models-choice-card ${source === 'google_drive' ? 'selected' : ''}`}
                    aria-pressed={source === 'google_drive'}
                    data-testid="wizard-source-google_drive"
                    onClick={() => handleSelectSource('google_drive')}
                  >
                    <span className="models-choice-icon">
                      <HardDrive size={17} aria-hidden="true" />
                    </span>
                    <span className="models-choice-title">{m.sourceDrive}</span>
                  </button>
                </div>
              </div>

              <div className="models-format-hint" data-testid="wizard-format-hint">
                <ShieldCheck size={14} aria-hidden="true" />
                <span>{m.formatHints[service]}</span>
              </div>
            </div>

            {/* Step 2: Location & Validation */}
            <div
              role="tabpanel"
              id="models-wizard-panel-source"
              aria-labelledby="models-wizard-tab-source"
              hidden={step !== 'source'}
            >
              {source === 'hugging_face' ? (
                <div className="field">
                  <label htmlFor="models-hf-repo-input">{w.hfRepoLabel}</label>
                  <div className="models-validate-row">
                    <input
                      id="models-hf-repo-input"
                      className="input mono"
                      value={hfRepo}
                      onChange={(e) => {
                        setHfRepo(e.target.value);
                        setInspectionError(null);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          void runValidation();
                        }
                      }}
                      placeholder={w.hfRepoPlaceholder}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      className="btn btn-primary"
                      data-testid="wizard-validate-btn"
                      disabled={validating || !hfRepo.trim()}
                      onClick={() => void runValidation()}
                    >
                      {validating ? (
                        <>
                          <Loader2 size={14} className="spin" aria-hidden="true" />
                          {w.validating}
                        </>
                      ) : (
                        w.validate
                      )}
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  {/* Actual user Google Drive file browser */}
                  <div className="drive-browser" role="region" aria-label={w.driveBrowseLabel}>
                    <div className="drive-browser-bar">
                      <div className="drive-breadcrumbs" aria-label={w.driveBrowseLabel}>
                        <button
                          type="button"
                          className="drive-crumb"
                          onClick={() => void loadDriveFolder('')}
                          disabled={browseLoading}
                        >
                          {w.driveRoot}
                        </button>
                        {breadcrumbs.map((seg, idx) => {
                          const target = breadcrumbs.slice(0, idx + 1).join('/');
                          return (
                            <React.Fragment key={target}>
                              <span className="drive-crumb-sep" aria-hidden="true">/</span>
                              <button
                                type="button"
                                className="drive-crumb"
                                onClick={() => void loadDriveFolder(target)}
                                disabled={browseLoading}
                              >
                                {seg}
                              </button>
                            </React.Fragment>
                          );
                        })}
                      </div>

                      <div className="drive-browser-actions">
                        {breadcrumbs.length > 0 && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            aria-label={w.driveUp}
                            disabled={browseLoading}
                            onClick={() =>
                              void loadDriveFolder(breadcrumbs.slice(0, -1).join('/'))
                            }
                          >
                            <ArrowUp size={13} aria-hidden="true" />
                            {w.driveUp}
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn btn-sm"
                          aria-label={w.driveRefresh}
                          disabled={browseLoading}
                          onClick={() => void loadDriveFolder(browseSubpath)}
                        >
                          <RefreshCw size={13} className={browseLoading ? 'spin' : ''} aria-hidden="true" />
                          {w.driveRefresh}
                        </button>
                        {browseSubpath && browseResult?.desktop_auth_configured && (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            disabled={validating}
                            onClick={() =>
                              void runValidation(`/content/drive/MyDrive/${browseSubpath}`)
                            }
                          >
                            {w.driveSelectCurrent}
                          </button>
                        )}
                      </div>
                    </div>

                    {browseLoading ? (
                      <div className="drive-browser-empty">
                        <Loader2 size={14} className="spin" aria-hidden="true" />
                        <span>{w.driveLoading}</span>
                      </div>
                    ) : browseError ? (
                      <div className="drive-browser-empty" role="alert">
                        <AlertTriangle size={14} aria-hidden="true" />
                        <span>{browseError}</span>
                      </div>
                    ) : browseResult && (!browseResult.rclone_installed || !browseResult.desktop_auth_configured) ? (
                      <div className="drive-browser-connect" role="status">
                        <span>
                          {!browseResult.rclone_installed
                            ? w.driveRcloneMissing
                            : w.driveNotConnected}
                        </span>
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          onClick={onOpenDriveSettings}
                        >
                          {w.openDriveSettings}
                        </button>
                      </div>
                    ) : browseResult && browseResult.entries.length === 0 ? (
                      <div className="drive-browser-empty">{w.driveEmptyFolder}</div>
                    ) : (
                      <ul className="drive-browser-list">
                        {(browseResult?.entries ?? []).map((entry) => {
                          const entryRel = browseSubpath
                            ? `${browseSubpath}/${entry.name}`
                            : entry.name;
                          const entryVmPath = `/content/drive/MyDrive/${entryRel}`;
                          const isOnnxFile =
                            !entry.is_dir &&
                            service === 'tts_tr' &&
                            entry.name.toLowerCase().endsWith('.onnx');
                          return (
                            <li key={entryRel} className="drive-browser-row">
                              {entry.is_dir ? (
                                <button
                                  type="button"
                                  className="drive-entry-name"
                                  onClick={() => void loadDriveFolder(entryRel)}
                                >
                                  <Folder size={14} aria-hidden="true" />
                                  <span>{entry.name}</span>
                                </button>
                              ) : (
                                <span className="drive-entry-name is-file">
                                  <FileIcon size={14} aria-hidden="true" />
                                  <span>{entry.name}</span>
                                </span>
                              )}
                              <div className="drive-entry-meta">
                                {!entry.is_dir && entry.size_bytes != null && (
                                  <span className="drive-entry-size">
                                    {formatBytes(entry.size_bytes, t.locale)}
                                  </span>
                                )}
                                {entry.is_dir && (
                                  <button
                                    type="button"
                                    className="btn btn-sm"
                                    disabled={validating}
                                    onClick={() => void runValidation(entryVmPath)}
                                  >
                                    {w.driveSelectFolder}
                                  </button>
                                )}
                                {isOnnxFile && (
                                  <button
                                    type="button"
                                    className="btn btn-sm"
                                    disabled={validating}
                                    onClick={() => void runValidation(entryVmPath)}
                                  >
                                    {w.driveSelectFile}
                                  </button>
                                )}
                              </div>
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>

                  <div className="field">
                    <label htmlFor="models-drive-path-input">{w.drivePathLabel}</label>
                    <div className="models-validate-row">
                      <input
                        id="models-drive-path-input"
                        className="input mono"
                        value={drivePath}
                        onChange={(e) => {
                          setDrivePath(e.target.value);
                          setInspectionError(null);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            void runValidation();
                          }
                        }}
                        placeholder={w.drivePathPlaceholder}
                        autoComplete="off"
                      />
                      <button
                        type="button"
                        className="btn btn-primary"
                        data-testid="wizard-validate-btn"
                        disabled={validating || !drivePath.trim()}
                        onClick={() => void runValidation()}
                      >
                        {validating ? (
                          <>
                            <Loader2 size={14} className="spin" aria-hidden="true" />
                            {w.validating}
                          </>
                        ) : (
                          w.validate
                        )}
                      </button>
                    </div>
                  </div>
                </>
              )}

              {/* Validation feedback */}
              {inspectionError && (
                <div className="model-validation-box invalid" role="alert">
                  <AlertTriangle size={15} aria-hidden="true" />
                  <span>{inspectionError}</span>
                </div>
              )}

              {inspection && (
                <div
                  className={`model-validation-box ${inspection.valid ? 'valid' : 'invalid'}`}
                  role={inspection.valid ? 'status' : 'alert'}
                  data-testid="wizard-validation-result"
                >
                  {inspection.valid ? (
                    <CheckCircle2 size={16} aria-hidden="true" />
                  ) : (
                    <AlertTriangle size={16} aria-hidden="true" />
                  )}
                  <div className="model-validation-body">
                    <div className="model-validation-headline">
                      <span>
                        {inspection.valid ? w.validatedOk : rejectionText(inspection, t)}
                      </span>
                      {inspection.valid && (
                        <span className="compact-tags">
                          <span className="meta-tag">{formatLabel(inspection.detected_format, t)}</span>
                          <span className="meta-tag ok">{w.safetyBadge}</span>
                          {inspection.file_count > 0 && (
                            <span className="meta-tag">
                              {w.filesMatched.replace('{count}', String(inspection.file_count))}
                            </span>
                          )}
                          {inspection.total_size_bytes != null && inspection.total_size_bytes > 0 && (
                            <span className="meta-tag">
                              {formatBytes(inspection.total_size_bytes, t.locale)}
                            </span>
                          )}
                        </span>
                      )}
                    </div>

                    {inspection.sample_files.length > 0 && (
                      <div className="model-sample-files">
                        {inspection.sample_files.join(' · ')}
                      </div>
                    )}

                    {inspection.valid && inspection.requires_hf_token && (
                      <div className="model-validation-action">
                        <KeyRound size={13} aria-hidden="true" />
                        <span>{w.gatedNotice}</span>
                        <button type="button" className="btn btn-sm" onClick={onOpenHfSettings}>
                          {w.openHfSettings}
                        </button>
                      </div>
                    )}

                    {!inspection.valid && inspection.rejection_code === 'hf_auth_required' && (
                      <div className="model-validation-action">
                        <button type="button" className="btn btn-sm" onClick={onOpenHfSettings}>
                          {w.openHfSettings}
                        </button>
                      </div>
                    )}

                    {!inspection.valid && inspection.rejection_code === 'drive_not_connected' && (
                      <div className="model-validation-action">
                        <button type="button" className="btn btn-sm" onClick={onOpenDriveSettings}>
                          {w.openDriveSettings}
                        </button>
                      </div>
                    )}
                  </div>
                </div>
              )}
            </div>

            {/* Step 3: Details & Hardware */}
            <div
              role="tabpanel"
              id="models-wizard-panel-details"
              aria-labelledby="models-wizard-tab-details"
              hidden={step !== 'details'}
            >
              <div className="field">
                <label htmlFor="models-display-name-input">{w.displayName}</label>
                <input
                  id="models-display-name-input"
                  className="input"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder={w.displayNamePlaceholder}
                  required
                />
              </div>

              <div className="row-2">
                <div className="field">
                  <label>{w.recommendedGpu}</label>
                  <DarkSelect
                    value={recommendedGpu}
                    options={GPU_OPTIONS}
                    onChange={(v) => setRecommendedGpu(v as GpuType)}
                    ariaLabel={w.recommendedGpu}
                  />
                </div>

                <div className="field">
                  <label htmlFor="models-vram-input">{w.estimatedVram}</label>
                  <input
                    id="models-vram-input"
                    type="number"
                    min={1}
                    max={96}
                    step={0.5}
                    className="input"
                    value={vramGb}
                    onChange={(e) => setVramGb(e.target.value)}
                  />
                </div>
              </div>

              {service === 'qwen_vl' && (
                <div className="models-switch-row">
                  <label htmlFor="models-vision-switch">{w.supportsVision}</label>
                  <button
                    id="models-vision-switch"
                    type="button"
                    role="switch"
                    aria-checked={supportsVision}
                    className={`switch ${supportsVision ? 'on' : ''}`}
                    onClick={() => setSupportsVision((prev) => !prev)}
                  />
                </div>
              )}

              {service === 'flux' && (
                <div className="models-switch-row">
                  <label htmlFor="models-imgref-switch">{w.supportsImageReference}</label>
                  <button
                    id="models-imgref-switch"
                    type="button"
                    role="switch"
                    aria-checked={supportsImageRef}
                    className={`switch ${supportsImageRef ? 'on' : ''}`}
                    onClick={() => setSupportsImageRef((prev) => !prev)}
                  />
                </div>
              )}

              {service === 'tts_tr' && (
                <div className="field">
                  <label htmlFor="models-default-voice-input">{w.defaultVoice}</label>
                  <input
                    id="models-default-voice-input"
                    className="input"
                    value={defaultVoice}
                    onChange={(e) => setDefaultVoice(e.target.value)}
                    placeholder={w.defaultVoicePlaceholder}
                  />
                </div>
              )}

              {source === 'hugging_face' && (
                <div className="models-switch-row">
                  <label htmlFor="models-hf-token-switch">{w.requiresHfToken}</label>
                  <button
                    id="models-hf-token-switch"
                    type="button"
                    role="switch"
                    aria-checked={requiresHfToken}
                    className={`switch ${requiresHfToken ? 'on' : ''}`}
                    onClick={() => setRequiresHfToken((prev) => !prev)}
                  />
                </div>
              )}
            </div>

            {/* Step 4: Review & Save */}
            <div
              role="tabpanel"
              id="models-wizard-panel-review"
              aria-labelledby="models-wizard-tab-review"
              hidden={step !== 'review'}
            >
              <div className="access-summary">
                <div>
                  <div>
                    <strong>{w.reviewService} · {w.reviewSource}</strong>
                    <p>
                      {t.services[service].title} ·{' '}
                      {source === 'google_drive' ? m.sourceDrive : m.sourceHf}
                    </p>
                  </div>
                  <button type="button" className="btn btn-sm" onClick={() => moveStep('service')}>
                    <Pencil size={13} aria-hidden="true" />
                    {w.editStep}
                  </button>
                </div>

                <div>
                  <div>
                    <strong>{w.reviewLocation}</strong>
                    <p className="mono">
                      {source === 'google_drive'
                        ? (inspection?.drive_path ?? drivePath)
                        : (inspection?.normalized_ref ?? hfRepo)}
                    </p>
                  </div>
                  <button type="button" className="btn btn-sm" onClick={() => moveStep('source')}>
                    <Pencil size={13} aria-hidden="true" />
                    {w.editStep}
                  </button>
                </div>

                <div>
                  <div>
                    <strong>{w.reviewFormat}</strong>
                    <p>{formatLabel(inspection?.detected_format, t)}</p>
                  </div>
                </div>

                <div>
                  <div>
                    <strong>{displayName.trim()}</strong>
                    <p>
                      {w.reviewHardware}: {recommendedGpu} · ~{vramGb} GB VRAM
                    </p>
                  </div>
                  <button type="button" className="btn btn-sm" onClick={() => moveStep('details')}>
                    <Pencil size={13} aria-hidden="true" />
                    {w.editStep}
                  </button>
                </div>
              </div>

              <label className="models-checkbox-row">
                <input
                  type="checkbox"
                  checked={selectOnSave}
                  onChange={(e) => setSelectOnSave(e.target.checked)}
                />
                <span>{w.selectOnSave}</span>
              </label>
            </div>
          </div>

          <div className="access-footer">
            {stepIndex > 0 && (
              <button
                type="button"
                className="btn"
                onClick={() => moveStep(WIZARD_STEPS[stepIndex - 1])}
              >
                <ArrowLeft size={14} aria-hidden="true" />
                {w.back}
              </button>
            )}

            {step !== 'review' ? (
              <button
                type="button"
                className="btn btn-primary"
                data-testid="wizard-next-btn"
                disabled={!canReachStep(WIZARD_STEPS[stepIndex + 1])}
                onClick={() => moveStep(WIZARD_STEPS[stepIndex + 1])}
              >
                {w.next}
                <ArrowRight size={14} aria-hidden="true" />
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary"
                data-testid="wizard-save-btn"
                disabled={saving || !isValidatedCurrent || !displayName.trim()}
                onClick={() => void handleSaveModel()}
              >
                {saving ? (
                  <>
                    <Loader2 size={14} className="spin" aria-hidden="true" />
                    {w.saving}
                  </>
                ) : (
                  w.save
                )}
              </button>
            )}
          </div>
        </section>
      )}

      {/* Active Service Selection Strip */}
      <section className="card" aria-label={m.activeModelsTitle}>
        <h3 style={{ fontSize: 15 }}>{m.activeModelsTitle}</h3>
        <div className="models-service-strip">
          {INFERENCE_SERVICE_IDS.map((sid) => {
            const svcModels = catalogByService[sid];
            const selectedId = config.services[sid]?.selected_model_id ?? '';
            const status = services[sid]?.status ?? 'sleeping';
            const locked = status === 'running' || status === 'starting' || status === 'stopping';
            const options: DarkSelectOption[] = svcModels.map((entry) => ({
              value: entry.id,
              label: entry.name,
              badge:
                modelSourceOf(entry) === 'google_drive'
                  ? `${m.sourceDrive} · ${entry.recommended_gpu}`
                  : entry.recommended_gpu,
            }));
            return (
              <div key={sid} className="models-service-slot" data-testid={`models-service-slot-${sid}`}>
                <div className="models-service-slot-head">
                  {serviceIcon(sid, 15)}
                  <span>{t.services[sid].title}</span>
                </div>
                <DarkSelect
                  value={selectedId}
                  options={options}
                  disabled={locked || options.length === 0}
                  ariaLabel={t.services[sid].title}
                  onChange={(val) => onSelectModelForService(sid, val)}
                />
              </div>
            );
          })}
        </div>
      </section>

      {/* Custom Models Management List */}
      <section className="card" aria-label={m.customModelsTitle}>
        <div className="models-list-header">
          <h3 style={{ fontSize: 15 }}>{m.customModelsTitle}</h3>
          <div className="models-filter-tabs" role="tablist" aria-label={m.customModelsTitle}>
            {(['all', ...INFERENCE_SERVICE_IDS] as FilterId[]).map((fid) => {
              const count =
                fid === 'all'
                  ? customModels.length
                  : customModels.filter((item) => item.service === fid).length;
              const label = fid === 'all' ? m.filterAll : t.services[fid].title;
              return (
                <button
                  key={fid}
                  type="button"
                  role="tab"
                  aria-selected={filter === fid}
                  className={`models-filter-btn ${filter === fid ? 'active' : ''}`}
                  onClick={() => setFilter(fid)}
                >
                  <span>{label}</span>
                  <span className="models-filter-count">{count}</span>
                </button>
              );
            })}
          </div>
        </div>

        {filteredCustomModels.length === 0 ? (
          <div className="models-empty-state" data-testid="models-empty-state">
            <span>{m.emptyTitle}</span>
            {!wizardOpen && (
              <button type="button" className="btn btn-primary" onClick={openAddWizard}>
                <Plus size={14} aria-hidden="true" />
                {m.emptyAction}
              </button>
            )}
          </div>
        ) : (
          <div className="models-list" data-testid="models-custom-list">
            {filteredCustomModels.map((entry) => {
              const svc = entry.service as InferenceServiceId;
              const src = modelSourceOf(entry);
              const isSelected = config.services[svc]?.selected_model_id === entry.id;
              const status = services[svc]?.status ?? 'sleeping';
              const locked = status === 'running' || status === 'starting' || status === 'stopping';
              return (
                <div
                  key={entry.id}
                  className={`custom-model-row models-item-row ${isSelected ? 'is-selected' : ''}`}
                  data-testid={`custom-model-row-${entry.id}`}
                >
                  <div className="models-item-main">
                    <div className="models-item-title-row">
                      <strong>{entry.name}</strong>
                      <span className="compact-tags">
                        {isSelected && <span className="meta-tag ok">{m.activeBadge}</span>}
                        <span className="meta-tag">{t.services[svc].title}</span>
                        <span className="meta-tag">
                          {src === 'google_drive' ? m.sourceDrive : m.sourceHf}
                        </span>
                        {entry.model_format && (
                          <span className="meta-tag">{formatLabel(entry.model_format, t)}</span>
                        )}
                        <span className="meta-tag">
                          {entry.recommended_gpu} · ~{entry.vram_gb}GB
                        </span>
                      </span>
                    </div>
                    <div className="models-item-path mono">{modelLocationDisplay(entry)}</div>
                  </div>

                  <div className="models-item-actions">
                    {!isSelected && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        disabled={locked}
                        onClick={() => onSelectModelForService(svc, entry.id)}
                      >
                        <Check size={13} aria-hidden="true" />
                        {m.useModel}
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => openEditWizard(entry)}
                    >
                      <Pencil size={13} aria-hidden="true" />
                      {m.editAction}
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm btn-danger-soft"
                      onClick={() => void onRemoveCustomModel(entry.id).catch(() => {})}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                      {m.removeAction}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
};
