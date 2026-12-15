import React from 'react';
import { ArrowRight, Boxes } from 'lucide-react';
import type { AppConfig } from '../../types/api';
import type { Translations } from '../../i18n/translations';

interface ModelsSectionProps {
  config: AppConfig;
  t: Translations;
  onOpenModelsPage?: () => void;
}

/** Concise Settings link card pointing to the dedicated Models page (replaces redundant inline form). */
export const ModelsSection: React.FC<ModelsSectionProps> = ({
  config,
  t,
  onOpenModelsPage,
}) => {
  const count = config.custom_models.length;

  return (
    <div className="card" aria-label={t.settings.customModelsSection}>
      <div className="models-settings-link-row">
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <Boxes size={16} style={{ color: 'var(--accent-hover)' }} aria-hidden="true" />
          <div>
            <h3 style={{ fontSize: 15 }}>{t.settings.customModelsSection}</h3>
            <span style={{ fontSize: 12.5, color: 'var(--text-muted)' }}>
              {count === 0
                ? t.settings.noCustomModels
                : t.settings.modelsCountSummary.replace('{count}', String(count))}
            </span>
          </div>
        </div>

        <button
          type="button"
          className="btn btn-primary"
          data-testid="settings-open-models-btn"
          disabled={!onOpenModelsPage}
          onClick={() => onOpenModelsPage?.()}
        >
          <span>{t.settings.openModelsPage}</span>
          <ArrowRight size={14} aria-hidden="true" />
        </button>
      </div>
    </div>
  );
};
