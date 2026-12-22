import React, { useCallback, useEffect, useState } from 'react';
import {
  AlertCircle,
  CheckCircle2,
  ExternalLink,
  Globe,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
  X,
} from 'lucide-react';
import type {
  ExternalEndpointHealth,
  ExternalEndpointKind,
  ExternalEndpointView,
} from '../../types/api';
import type { Translations } from '../../i18n/translations';
import { formatUserError } from '../../i18n/errorMessages';
import { openExternalUrl } from '../../api/tauri';
import {
  checkExternalEndpoint,
  deleteExternalEndpoint,
  listExternalEndpoints,
  upsertExternalEndpoint,
} from '../../api/externalEndpoints';

interface ExternalEndpointsSectionProps {
  t: Translations;
}

interface FormState {
  id: string | null;
  name: string;
  kind: ExternalEndpointKind;
  base_url: string;
  model_id: string;
  health_check_path: string;
  enabled: boolean;
  api_key: string;
}

const emptyForm = (): FormState => ({
  id: null,
  name: '',
  kind: 'openai',
  base_url: '',
  model_id: '',
  health_check_path: '',
  enabled: true,
  api_key: '',
});

export const ExternalEndpointsSection: React.FC<ExternalEndpointsSectionProps> = ({ t }) => {
  const [endpoints, setEndpoints] = useState<ExternalEndpointView[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [form, setForm] = useState<FormState | null>(null);
  const [health, setHealth] = useState<Record<string, ExternalEndpointHealth>>({});

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setEndpoints((await listExternalEndpoints()) ?? []);
      setError(null);
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const startNew = () => {
    setForm(emptyForm());
    setError(null);
  };

  const startEdit = (ep: ExternalEndpointView) => {
    setForm({
      id: ep.id,
      name: ep.name,
      kind: ep.kind,
      base_url: ep.base_url,
      model_id: ep.model_id ?? '',
      health_check_path: ep.health_check_path ?? '',
      enabled: ep.enabled,
      api_key: '',
    });
    setError(null);
  };

  const submitForm = async () => {
    if (!form) return;
    setBusy('save');
    setError(null);
    try {
      const input = {
        id: form.id,
        name: form.name,
        kind: form.kind,
        base_url: form.base_url,
        model_id: form.model_id.trim() || null,
        enabled: form.enabled,
        health_check_path: form.health_check_path.trim() || null,
        ...(form.api_key.trim() ? { api_key: form.api_key.trim() } : {}),
      };
      setEndpoints((await upsertExternalEndpoint(input)) ?? []);
      setForm(null);
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleDelete = async (id: string) => {
    setBusy(id);
    setError(null);
    try {
      setEndpoints((await deleteExternalEndpoint(id)) ?? []);
      setHealth((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleCheck = async (id: string) => {
    setBusy(`check:${id}`);
    setError(null);
    try {
      const result = await checkExternalEndpoint(id);
      setHealth((prev) => ({ ...prev, [id]: result }));
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleToggle = async (ep: ExternalEndpointView) => {
    setBusy(ep.id);
    setError(null);
    try {
      setEndpoints(
        (await upsertExternalEndpoint({
          id: ep.id,
          name: ep.name,
          kind: ep.kind,
          base_url: ep.base_url,
          model_id: ep.model_id,
          enabled: !ep.enabled,
          health_check_path: ep.health_check_path,
        })) ?? []
      );
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleClearKey = async (ep: ExternalEndpointView) => {
    setBusy(ep.id);
    setError(null);
    try {
      setEndpoints(
        (await upsertExternalEndpoint({
          id: ep.id,
          name: ep.name,
          kind: ep.kind,
          base_url: ep.base_url,
          model_id: ep.model_id,
          enabled: ep.enabled,
          health_check_path: ep.health_check_path,
          api_key: '',
        })) ?? []
      );
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const copy = t.settings.externalEndpoints;
  const updateForm = (patch: Partial<FormState>) =>
    setForm((prev) => (prev ? { ...prev, ...patch } : prev));

  return (
    <div className="card" data-testid="external-endpoints-section">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, justifyContent: 'space-between' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <Globe size={16} color="#38bdf8" />
          <h3 style={{ fontSize: 15 }}>{copy.title}</h3>
        </div>
        <button
          type="button"
          className="btn btn-sm"
          data-testid="external-endpoint-add"
          disabled={busy !== null}
          onClick={startNew}
        >
          <Plus size={13} />
          {copy.add}
        </button>
      </div>
      <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>{copy.hint}</div>

      {error && (
        <div role="alert" style={{ fontSize: 12, color: '#f87171' }}>
          {error}
        </div>
      )}

      {form && (
        <div className="field" data-testid="external-endpoint-form" style={{ marginTop: 8 }}>
          <div className="row-2">
            <div className="field">
              <label>{copy.name}</label>
              <input
                className="input"
                aria-label={copy.name}
                value={form.name}
                onChange={(e) => updateForm({ name: e.target.value })}
              />
            </div>
            <div className="field">
              <label>{copy.kind}</label>
              <select
                className="input"
                aria-label={copy.kind}
                value={form.kind}
                onChange={(e) => updateForm({ kind: e.target.value as ExternalEndpointKind })}
              >
                <option value="openai">OpenAI</option>
                <option value="comfyui">ComfyUI</option>
              </select>
            </div>
          </div>
          <div className="field">
            <label>{copy.baseUrl}</label>
            <input
              className="input"
              aria-label={copy.baseUrl}
              placeholder="http://127.0.0.1:8000/v1"
              value={form.base_url}
              onChange={(e) => updateForm({ base_url: e.target.value })}
            />
          </div>
          <div className="row-2">
            <div className="field">
              <label>{copy.modelId}</label>
              <input
                className="input"
                aria-label={copy.modelId}
                value={form.model_id}
                onChange={(e) => updateForm({ model_id: e.target.value })}
              />
            </div>
            <div className="field">
              <label>{copy.healthPath}</label>
              <input
                className="input"
                aria-label={copy.healthPath}
                value={form.health_check_path}
                onChange={(e) => updateForm({ health_check_path: e.target.value })}
              />
            </div>
          </div>
          <div className="field">
            <label>{copy.apiKey}</label>
            <input
              className="input"
              type="password"
              aria-label={copy.apiKey}
              placeholder={copy.apiKeyHint}
              value={form.api_key}
              onChange={(e) => updateForm({ api_key: e.target.value })}
              style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
            />
          </div>
          <div className="toggle-row">
            <span className="toggle-label" style={{ fontWeight: 500 }}>
              {form.enabled ? copy.enabled : copy.disabled}
            </span>
            <button
              type="button"
              role="switch"
              aria-checked={form.enabled}
              aria-label={copy.enabled}
              className={`switch ${form.enabled ? 'on' : ''}`}
              onClick={() => updateForm({ enabled: !form.enabled })}
            />
          </div>
          <div style={{ display: 'flex', gap: 8 }}>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              data-testid="external-endpoint-save"
              disabled={busy !== null}
              onClick={() => void submitForm()}
            >
              {copy.save}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={busy !== null}
              onClick={() => setForm(null)}
            >
              {copy.cancel}
            </button>
          </div>
        </div>
      )}

      {loading ? null : endpoints.length === 0 ? (
        <div style={{ fontSize: 12, color: 'var(--text-muted)' }} data-testid="external-endpoint-empty">
          {copy.empty}
        </div>
      ) : (
        endpoints.map((ep) => {
          const status = health[ep.id];
          return (
            <div
              key={ep.id}
              data-testid={`external-endpoint-${ep.id}`}
              style={{
                display: 'flex',
                gap: 10,
                alignItems: 'flex-start',
                padding: '8px 0',
                borderTop: '1px solid var(--border)',
              }}
            >
              <div style={{ flex: 1, minWidth: 0 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <strong style={{ fontSize: 13 }}>{ep.name}</strong>
                  <span className="badge">{ep.kind}</span>
                  <span className="badge">{ep.enabled ? copy.enabled : copy.disabled}</span>
                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    {ep.has_api_key ? copy.hasKey : copy.noKey}
                  </span>
                </div>
                <code style={{ fontSize: 12 }}>{ep.base_url}</code>
                {ep.model && (
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    {copy.modelLabel}: {ep.model}
                  </div>
                )}
                {status && (
                  <div
                    data-testid={`external-endpoint-health-${ep.id}`}
                    style={{
                      fontSize: 11,
                      display: 'flex',
                      alignItems: 'center',
                      gap: 4,
                      color: status.ok ? '#34d399' : '#f87171',
                    }}
                  >
                    {status.ok ? <CheckCircle2 size={12} /> : <AlertCircle size={12} />}
                    {status.ok ? copy.statusOk : copy.statusFailed}
                    {status.message ? ` (${status.message})` : ''}
                  </div>
                )}
              </div>
              <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', justifyContent: 'flex-end' }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`external-endpoint-check-${ep.id}`}
                  disabled={busy !== null}
                  aria-label={`${copy.check}: ${ep.name}`}
                  title={copy.check}
                  onClick={() => void handleCheck(ep.id)}
                >
                  <RefreshCw size={13} />
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`external-endpoint-open-${ep.id}`}
                  aria-label={`${copy.open}: ${ep.name}`}
                  title={copy.open}
                  onClick={() => void openExternalUrl(ep.base_url)}
                >
                  <ExternalLink size={13} />
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`external-endpoint-edit-${ep.id}`}
                  aria-label={`${copy.edit}: ${ep.name}`}
                  title={copy.edit}
                  disabled={busy !== null}
                  onClick={() => startEdit(ep)}
                >
                  <Pencil size={13} />
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`external-endpoint-toggle-${ep.id}`}
                  disabled={busy !== null}
                  onClick={() => void handleToggle(ep)}
                >
                  {ep.enabled ? copy.disable : copy.enable}
                </button>
                {ep.has_api_key && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid={`external-endpoint-clear-key-${ep.id}`}
                    disabled={busy !== null}
                    onClick={() => void handleClearKey(ep)}
                  >
                    <X size={13} />
                    {copy.clearKey}
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`external-endpoint-delete-${ep.id}`}
                  aria-label={`${copy.delete}: ${ep.name}`}
                  title={copy.delete}
                  disabled={busy !== null}
                  onClick={() => void handleDelete(ep.id)}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            </div>
          );
        })
      )}
    </div>
  );
};
