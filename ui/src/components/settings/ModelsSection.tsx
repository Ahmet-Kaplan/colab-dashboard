import React, { useState } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import type { AppConfig, GpuType, InferenceServiceId, ModelEntry } from '../../types/api';
import type { Translations } from '../../i18n/translations';
import { DarkSelect, type DarkSelectOption } from '../DarkSelect';
import { GPU_OPTIONS } from './shared';

interface ModelsSectionProps {
  config: AppConfig;
  serviceOptions: DarkSelectOption[];
  t: Translations;
  onAddCustomModel: (model: ModelEntry) => Promise<void>;
  onRemoveCustomModel: (modelId: string) => Promise<void>;
}

export const ModelsSection: React.FC<ModelsSectionProps> = ({
  config,
  serviceOptions,
  t,
  onAddCustomModel,
  onRemoveCustomModel,
}) => {
  const [cmService, setCmService] = useState<InferenceServiceId>('qwen_vl');
  const [cmName, setCmName] = useState('');
  const [cmRepo, setCmRepo] = useState('');
  const [cmGpu, setCmGpu] = useState<GpuType>('T4');
  const [addingModel, setAddingModel] = useState(false);

  const handleAddModel = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!cmRepo.trim() || !cmName.trim() || addingModel) return;
    setAddingModel(true);
    try {
      const slug = cmRepo
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-|-$/g, '');
      const entry: ModelEntry = {
        id: `custom-${cmService}-${slug}-${Date.now().toString(36)}`,
        service: cmService,
        name: cmName.trim(),
        hf_repo: cmRepo.trim(),
        recommended_gpu: cmGpu,
        vram_gb: cmGpu === 'T4' ? 12 : cmGpu === 'L4' ? 20 : 36,
        description_en: cmRepo.trim(),
        description_tr: cmRepo.trim(),
        supports_vision: cmService === 'qwen_vl',
        supports_voice_clone: cmService === 'tts_tr',
        default_voice: cmService === 'tts_tr' ? 'default_tr' : null,
        default_lora: null,
        requires_hf_token: false,
        custom_allowed: true,
        is_custom: true,
      };
      await onAddCustomModel(entry);
      setCmName('');
      setCmRepo('');
    } catch {
      // The parent already reported the failure; keep the inputs so the user can retry.
    } finally {
      setAddingModel(false);
    }
  };

  return (
    <div className="card" aria-label={t.settings.customModelsSection}>
      <h3 style={{ fontSize: 15 }}>{t.settings.customModelsSection}</h3>

      <form onSubmit={handleAddModel} className="row-3" style={{ alignItems: 'end' }}>
        <div className="field">
          <label>{t.settings.serviceLabel}</label>
          <DarkSelect
            value={cmService}
            options={serviceOptions}
            onChange={(v) => setCmService(v as InferenceServiceId)}
            ariaLabel={t.settings.serviceLabel}
          />
        </div>

        <div className="field">
          <label>{t.settings.modelNameLabel}</label>
          <input
            className="input"
            aria-label={t.settings.modelNameLabel}
            value={cmName}
            onChange={(e) => setCmName(e.target.value)}
            placeholder={t.settings.modelNamePlaceholder}
            required
          />
        </div>

        <div className="field">
          <label>{t.settings.hfRepoLabel}</label>
          <input
            className="input"
            aria-label={t.settings.hfRepoLabel}
            value={cmRepo}
            onChange={(e) => setCmRepo(e.target.value)}
            placeholder="org/model-repo-id"
            required
          />
        </div>

        <div className="field">
          <label>{t.settings.gpuLabel}</label>
          <DarkSelect
            value={cmGpu}
            options={GPU_OPTIONS}
            onChange={(v) => setCmGpu(v as GpuType)}
            ariaLabel={t.settings.gpuLabel}
          />
        </div>

        <div style={{ gridColumn: 'span 2', display: 'flex', justifyContent: 'flex-end' }}>
          <button
            type="submit"
            className="btn btn-primary"
            disabled={addingModel || !cmName.trim() || !cmRepo.trim()}
          >
            <Plus size={14} />
            {t.settings.addModel}
          </button>
        </div>
      </form>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 6 }}>
        {config.custom_models.length === 0 ? (
          <span style={{ fontSize: 12.5, color: 'var(--text-muted)' }}>
            {t.settings.noCustomModels}
          </span>
        ) : (
          config.custom_models.map((m) => (
            <div key={m.id} className="custom-model-row">
              <div>
                <strong style={{ fontSize: 13 }}>{m.name}</strong>
                <div
                  style={{
                    fontSize: 11.5,
                    color: 'var(--text-muted)',
                    fontFamily: 'var(--font-mono)',
                  }}
                >
                  [{m.service}] {m.hf_repo} · {m.recommended_gpu}
                </div>
              </div>
              <button
                type="button"
                className="btn btn-sm btn-danger-soft"
                onClick={() => void onRemoveCustomModel(m.id).catch(() => {})}
              >
                <Trash2 size={13} />
                {t.settings.removeModel}
              </button>
            </div>
          ))
        )}
      </div>
    </div>
  );
};
