import React from 'react';
import { ArrowRight, Boxes } from 'lucide-react';
import type { Translations } from '../../i18n/translations';

interface ModelsSectionProps {
  t: Translations;
  onOpenModelsPage?: () => void;
}

/** Concise Settings link card pointing to the dedicated Models page (replaces redundant inline form). */
export const ModelsSection: React.FC<ModelsSectionProps> = ({
  t,
  onOpenModelsPage,
}) => {
  return (
    <div className="card" aria-label={t.models.title}>
      <div className="models-settings-link-row">
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <Boxes size={16} style={{ color: 'var(--accent-hover)' }} aria-hidden="true" />
          <strong>{t.models.sourceHf} · {t.models.sourceDrive}</strong>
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
