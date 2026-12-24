import React, { useCallback, useEffect, useState } from 'react';
import { CheckCircle2, KeyRound, Plug, RefreshCw } from 'lucide-react';
import type { AppConfig, ConnectorStatus } from '../../types/api';
import type { Translations } from '../../i18n/translations';
import { formatUserError } from '../../i18n/errorMessages';
import {
  exportConnectorNotebook,
  getConnectorStatus,
  setConnectorIdToken,
  verifyConnectorConnection,
} from '../../api/connector';

interface ConnectorSectionProps {
  draft: AppConfig;
  setDraft: React.Dispatch<React.SetStateAction<AppConfig>>;
  t: Translations;
}

export const ConnectorSection: React.FC<ConnectorSectionProps> = ({ draft, setDraft, t }) => {
  const copy = t.connector;
  const [status, setStatus] = useState<ConnectorStatus | null>(null);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [exported, setExported] = useState<string | null>(null);
  const [verification, setVerification] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await getConnectorStatus());
    } catch (err) {
      setError(formatUserError(err, t));
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const backend = draft.backend ?? 'cli';
  const update = (patch: Partial<AppConfig>) => setDraft((prev) => ({ ...prev, ...patch }));

  const handleSaveToken = async () => {
    setBusy('token');
    setError(null);
    try {
      const updated = await setConnectorIdToken(token.trim());
      setStatus(updated);
      setToken('');
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleExport = async () => {
    setBusy('export');
    setError(null);
    setExported(null);
    try {
      const info = await exportConnectorNotebook();
      setExported(copy.exported.replace('{path}', info.path));
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleVerify = async () => {
    setBusy('verify');
    setError(null);
    setVerification(null);
    try {
      const result = await verifyConnectorConnection();
      setVerification(
        `${copy.verified} · ${copy.sessions.replace('{count}', String(result.sessions.length))} · ${result.connector_sha256.slice(0, 12)}…`
      );
      await refresh();
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const tokenConfigured = status?.token_configured ?? false;

  return (
    <div className="card" data-testid="connector-section">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <Plug size={16} color="#38bdf8" />
        <h3 style={{ fontSize: 15 }}>{copy.title}</h3>
      </div>
      <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>{copy.hint}</div>
      {!status && <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>{copy.loading}</div>}
      {error && (
        <div role="alert" style={{ fontSize: 12, color: '#f87171' }}>
          {error}
        </div>
      )}

      <div className="row-2">
        <div className="field">
          <label>{copy.backend}</label>
          <select
            className="input"
            aria-label={copy.backend}
            value={backend}
            onChange={(e) => update({ backend: e.target.value as 'cli' | 'connector' })}
          >
            <option value="cli">{copy.backendCli}</option>
            <option value="connector">{copy.backendConnector}</option>
          </select>
        </div>
        <div className="field">
          <label>{copy.tokenLabel}</label>
          <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
            <input
              className="input"
              type="password"
              aria-label={copy.tokenLabel}
              placeholder={copy.tokenPlaceholder}
              value={token}
              onChange={(e) => setToken(e.target.value)}
              style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
            />
            <button
              type="button"
              className="btn btn-sm"
              data-testid="connector-token-save"
              disabled={busy !== null || !token.trim()}
              onClick={() => void handleSaveToken()}
            >
              <KeyRound size={13} />
              {copy.tokenSave}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              data-testid="connector-token-clear"
              disabled={busy !== null || !tokenConfigured}
              onClick={() => {
                setToken('');
                void setConnectorIdToken('').then(setStatus).catch((err) => setError(formatUserError(err, t)));
              }}
            >
              {copy.tokenClear}
            </button>
          </div>
          <span style={{ fontSize: 11, color: tokenConfigured ? '#34d399' : 'var(--text-muted)' }}>
            {tokenConfigured ? copy.tokenSet : copy.tokenMissing}
          </span>
        </div>
      </div>

      {backend === 'connector' && (
        <>
          <div className="row-2">
            <div className="field">
              <label>{copy.runtimeUrl}</label>
              <input
                className="input"
                aria-label={copy.runtimeUrl}
                value={draft.connector_runtime_url ?? ''}
                onChange={(e) => update({ connector_runtime_url: e.target.value })}
              />
            </div>
            <div className="field">
              <label>{copy.notebookUrl}</label>
              <input
                className="input"
                aria-label={copy.notebookUrl}
                value={draft.connector_notebook_url ?? ''}
                onChange={(e) => update({ connector_notebook_url: e.target.value })}
              />
            </div>
          </div>
          <div className="row-2">
            <div className="field">
              <label>{copy.clientId}</label>
              <input
                className="input"
                aria-label={copy.clientId}
                value={draft.connector_client_id ?? ''}
                onChange={(e) => update({ connector_client_id: e.target.value })}
              />
            </div>
            <div className="field">
              <label>{copy.accountSub}</label>
              <input
                className="input"
                aria-label={copy.accountSub}
                value={draft.connector_account_sub ?? ''}
                onChange={(e) => update({ connector_account_sub: e.target.value })}
              />
            </div>
          </div>
          <div className="field">
            <label>{copy.jwksUrl}</label>
            <input
              className="input"
              aria-label={copy.jwksUrl}
              value={draft.connector_jwks_url ?? ''}
              onChange={(e) => update({ connector_jwks_url: e.target.value })}
            />
            <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>{copy.saveHint}</span>
          </div>
        </>
      )}

      <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
        <button
          type="button"
          className="btn btn-sm"
          data-testid="connector-export-notebook"
          disabled={busy !== null}
          onClick={() => void handleExport()}
        >
          <RefreshCw size={13} />
          {copy.exportNotebook}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          data-testid="connector-verify"
          disabled={busy !== null}
          onClick={() => void handleVerify()}
        >
          <CheckCircle2 size={13} />
          {busy === 'verify' ? copy.verifying : copy.verify}
        </button>
        {exported && (
          <span data-testid="connector-exported" style={{ fontSize: 11, color: '#34d399' }}>
            {exported}
          </span>
        )}
        {verification && (
          <span data-testid="connector-verified" style={{ fontSize: 11, color: '#34d399' }}>
            {verification}
          </span>
        )}
      </div>
      {status && (
        <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
          connector_sha256: {status.connector_sha256.slice(0, 16)}…
        </div>
      )}
    </div>
  );
};
