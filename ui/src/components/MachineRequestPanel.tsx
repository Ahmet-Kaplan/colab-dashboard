import React, { useState } from 'react';
import { AlertTriangle, Check, Loader2, Search, X } from 'lucide-react';
import type { GpuType, LanguageCode, MachineRequestInfo } from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatStatusMessage } from '../i18n/errorMessages';
import { GPU_SPECS, getGpuSpec } from '../lib/gpu';
import { DarkSelect } from './DarkSelect';

interface MachineRequestPanelProps {
  request: MachineRequestInfo | null;
  eligibleGpus: GpuType[] | null;
  t: Translations;
  language: LanguageCode;
  busy: boolean;
  onRequest: (gpu: GpuType, highMem: boolean, retryGpus: GpuType[]) => void;
  onCancel: () => void;
}

function fmtClock(iso: string | null, language: LanguageCode): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleTimeString(language === 'tr' ? 'tr-TR' : 'en-US', {
    hour: '2-digit',
    minute: '2-digit',
  });
}

/**
 * "Request a machine without a model": pick a GPU (and optional fallbacks) and let the app keep
 * asking Colab for capacity. The machine that comes up can then be picked on a service card.
 */
export const MachineRequestPanel: React.FC<MachineRequestPanelProps> = ({
  request,
  eligibleGpus,
  t,
  language,
  busy,
  onRequest,
  onCancel,
}) => {
  const tr = t.machines.request;
  const [gpu, setGpu] = useState<GpuType>('L4');
  const [retryGpus, setRetryGpus] = useState<GpuType[]>([]);
  const allowed = GPU_SPECS.filter(
    (spec) => !eligibleGpus || eligibleGpus.length === 0 || eligibleGpus.includes(spec.id)
  );
  const searching = request?.status === 'searching';
  const ready = request?.status === 'ready';

  if (searching && request) {
    return (
      <div className="machine-request" data-testid="machine-request" role="status">
        <Loader2 size={14} className="spin" aria-hidden="true" />
        <div className="machine-request-text">
          <strong>{tr.searching.replace('{gpu}', request.gpu)}</strong>
          {request.message && (
            <span className="machine-request-detail" title={request.message}>
              {formatStatusMessage(request.message, t)}
            </span>
          )}
        </div>
        <button type="button" className="btn btn-sm btn-danger-soft" disabled={busy} onClick={onCancel}>
          <X size={12} />
          {tr.cancel}
        </button>
      </div>
    );
  }

  if (ready && request) {
    return (
      <div className="machine-request ready" data-testid="machine-request" role="status">
        <Check size={14} aria-hidden="true" />
        <div className="machine-request-text">
          <strong>
            {tr.ready
              .replace('{gpu}', request.provisioned_gpu ?? request.gpu)
              .replace('{name}', request.session_name)}
          </strong>
          <span className="machine-request-detail">
            {tr.readyHint.replace('{time}', fmtClock(request.release_at, language))}
          </span>
        </div>
        <button type="button" className="btn btn-sm" disabled={busy} onClick={onCancel}>
          {tr.dismiss}
        </button>
      </div>
    );
  }

  return (
    <div className="machine-request" data-testid="machine-request">
      <div className="machine-request-text">
        <strong>{tr.title}</strong>
        <span className="machine-request-detail">{tr.hint}</span>
        {request?.status === 'failed' && (
          <span className="machine-request-error" role="alert">
            <AlertTriangle size={12} aria-hidden="true" /> {tr.failed}
            {request.message ? `: ${formatStatusMessage(request.message, t)}` : ''}
          </span>
        )}
        {request?.status === 'cancelled' && (
          <span className="machine-request-detail">{tr.cancelled}</span>
        )}
      </div>
      <div className="machine-request-form">
        <div className="machine-request-gpu">
          <DarkSelect
            value={gpu}
            ariaLabel={tr.gpu}
            options={allowed.map((spec) => ({
              value: spec.id,
              label: spec.id,
              badge: `${spec.vramGb} GB`,
            }))}
            onChange={(val) => {
              const next = val as GpuType;
              setGpu(next);
              setRetryGpus((prev) => prev.filter((g) => g !== next));
            }}
          />
        </div>
        <div className="machine-request-retry" role="group" aria-label={tr.fallbacks}>
          <span className="machine-request-label">{tr.fallbacks}</span>
          {allowed
            .filter((spec) => spec.id !== gpu)
            .map((spec) => {
              const selected = retryGpus.includes(spec.id);
              return (
                <button
                  key={spec.id}
                  type="button"
                  className={`btn btn-sm${selected ? ' btn-primary' : ''}`}
                  aria-pressed={selected}
                  title={`${spec.label} (${spec.vramGb} GB)`}
                  onClick={() =>
                    setRetryGpus((prev) =>
                      selected ? prev.filter((g) => g !== spec.id) : [...prev, spec.id]
                    )
                  }
                >
                  {spec.id}
                </button>
              );
            })}
        </div>
        <button
          type="button"
          className="btn btn-sm btn-success"
          disabled={busy}
          onClick={() => onRequest(gpu, false, retryGpus.filter((g) => getGpuSpec(g).id !== gpu))}
        >
          <Search size={12} />
          {tr.start}
        </button>
      </div>
    </div>
  );
};
