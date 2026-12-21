import React, { useCallback, useEffect, useState } from 'react';
import { Check, Copy, KeyRound, RefreshCw, ShieldAlert, Trash2 } from 'lucide-react';
import type { AppConfig, ApiKeysStatus, RotatedApiKey, ServiceId } from '../../types/api';
import type { Translations } from '../../i18n/translations';
import {
  getApiKeysStatus,
  revokeServiceApiKey,
  rotateRouterApiKey,
  rotateServiceApiKey,
  setServiceApiKeysEnabled,
} from '../../api/apiKeys';
import { formatUserError } from '../../i18n/errorMessages';

const SERVICE_ROWS: ServiceId[] = ['qwen_vl', 'flux', 'tts_tr'];

interface ApiKeysSectionProps {
  draft: AppConfig;
  setDraft: React.Dispatch<React.SetStateAction<AppConfig>>;
  t: Translations;
  onRouterKeyRotated?: (key: string) => Promise<void> | void;
}

function formatTimestamp(ts: number | null | undefined, never: string): string {
  if (!ts) return never;
  try {
    return new Date(ts * 1000).toLocaleString();
  } catch {
    return never;
  }
}

export const ApiKeysSection: React.FC<ApiKeysSectionProps> = ({
  draft,
  setDraft,
  t,
  onRouterKeyRotated,
}) => {
  const [status, setStatus] = useState<ApiKeysStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [fresh, setFresh] = useState<RotatedApiKey | null>(null);
  const [copied, setCopied] = useState(false);

  const refresh = useCallback(async () => {
    try {
      setStatus(await getApiKeysStatus());
    } catch (err) {
      setError(formatUserError(err, t));
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const copyFresh = async () => {
    if (!fresh) return;
    try {
      await navigator.clipboard.writeText(fresh.key);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // ignore clipboard failures
    }
  };

  const handleToggleEnabled = async () => {
    const next = !(draft.service_api_keys?.enabled ?? true);
    setError(null);
    setBusy('toggle');
    try {
      const updated = await setServiceApiKeysEnabled(next);
      setStatus(updated);
      setDraft((prev) => ({
        ...prev,
        service_api_keys: { ...(prev.service_api_keys ?? { enabled: true }), enabled: next },
      }));
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleRotateRouter = async () => {
    setError(null);
    setBusy('router');
    try {
      const rotated = await rotateRouterApiKey();
      setFresh(rotated);
      setDraft((prev) => ({ ...prev, api_key: rotated.key }));
      await onRouterKeyRotated?.(rotated.key);
      await refresh();
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleRotateService = async (service: ServiceId) => {
    setError(null);
    setBusy(service);
    try {
      const rotated = await rotateServiceApiKey(service);
      setFresh(rotated);
      await refresh();
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleRevokeService = async (service: ServiceId) => {
    setError(null);
    setBusy(service);
    try {
      const updated = await revokeServiceApiKey(service);
      setStatus(updated);
      if (fresh?.service === service) setFresh(null);
    } catch (err) {
      setError(formatUserError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const enabled = status?.service_keys_enabled ?? draft.service_api_keys?.enabled ?? true;
  const legacy = status?.legacy;

  return (
    <div className="settings-grid-item">
      <div className="card">
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <KeyRound size={16} color="#38bdf8" />
          <h3 style={{ fontSize: 15 }}>{t.settings.apiKeys.title}</h3>
        </div>

        {status && (
          <div
            className="field"
            data-testid="api-keys-backend"
            style={{ fontSize: 12, color: 'var(--text-muted)' }}
          >
            {status.backend === 'keyring'
              ? t.settings.apiKeys.backendKeychain
              : t.settings.apiKeys.backendFile}
          </div>
        )}

        {error && (
          <div role="alert" style={{ fontSize: 12, color: '#f87171' }}>
            {error}
          </div>
        )}

        {fresh && (
          <div className="field" data-testid="api-keys-fresh-key">
            <label>{t.settings.apiKeys.newKeyWarning}</label>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <input
                className="input"
                readOnly
                data-testid="api-keys-fresh-input"
                aria-label={t.settings.apiKeys.newKeyWarning}
                value={fresh.key}
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12, flex: 1 }}
              />
              <button
                type="button"
                className="btn btn-sm"
                data-testid="api-keys-copy-fresh"
                aria-label={t.settings.copyKey}
                title={t.settings.copyKey}
                onClick={() => void copyFresh()}
              >
                {copied ? <Check size={13} color="#10b981" /> : <Copy size={13} />}
              </button>
            </div>
          </div>
        )}

        <div className="toggle-row">
          <span className="toggle-label" style={{ fontWeight: 500 }}>
            {t.settings.apiKeys.enableLabel}
          </span>
          <button
            type="button"
            role="switch"
            aria-checked={enabled}
            aria-label={t.settings.apiKeys.enableLabel}
            data-testid="api-keys-enabled-toggle"
            className={`switch ${enabled ? 'on' : ''}`}
            disabled={busy !== null}
            onClick={() => void handleToggleEnabled()}
          />
        </div>
        <div style={{ fontSize: 12, color: 'var(--text-muted)', marginBottom: 8 }}>
          {t.settings.apiKeys.enableHint}
        </div>

        <div className="api-key-row" data-testid="api-keys-legacy-row">
          <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: 1 }}>
            <strong style={{ fontSize: 13 }}>{t.settings.apiKeys.legacyLabel}</strong>
            <code style={{ fontSize: 12 }}>{legacy?.masked ?? t.settings.apiKeys.noKey}</code>
            {legacy?.configured && (
              <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                {t.settings.apiKeys.fingerprint}: {legacy.fingerprint} ·{' '}
                {t.settings.apiKeys.created}: {formatTimestamp(legacy.created_at, t.settings.apiKeys.never)}
                {' · '}
                {t.settings.apiKeys.lastUsed}: {formatTimestamp(legacy.last_used_at, t.settings.apiKeys.never)}
              </span>
            )}
          </div>
          <button
            type="button"
            className="btn btn-sm"
            data-testid="api-keys-rotate-router"
            disabled={busy !== null}
            onClick={() => void handleRotateRouter()}
          >
            <RefreshCw size={13} />
            {t.settings.apiKeys.rotate}
          </button>
        </div>

        {SERVICE_ROWS.map((service) => {
          const info = status?.services[service];
          return (
            <div
              key={service}
              className="api-key-row"
              data-testid={`api-keys-service-${service}`}
            >
              <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: 1 }}>
                <strong style={{ fontSize: 13 }}>{t.services[service].title}</strong>
                <code style={{ fontSize: 12 }}>
                  {info?.configured ? info.masked : t.settings.apiKeys.noKey}
                </code>
                {info?.configured ? (
                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    {t.settings.apiKeys.fingerprint}: {info.fingerprint} ·{' '}
                    {t.settings.apiKeys.created}:{' '}
                    {formatTimestamp(info.created_at, t.settings.apiKeys.never)}
                    {' · '}
                    {t.settings.apiKeys.lastUsed}:{' '}
                    {formatTimestamp(info.last_used_at, t.settings.apiKeys.never)}
                  </span>
                ) : (
                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    {t.settings.apiKeys.serviceScoped}
                  </span>
                )}
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`api-keys-rotate-${service}`}
                  disabled={busy !== null}
                  aria-label={`${t.settings.apiKeys.rotate}: ${t.services[service].title}`}
                  title={t.settings.apiKeys.rotate}
                  onClick={() => void handleRotateService(service)}
                >
                  <RefreshCw size={13} />
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid={`api-keys-revoke-${service}`}
                  disabled={busy !== null || !info?.configured}
                  aria-label={`${t.settings.apiKeys.revoke}: ${t.services[service].title}`}
                  title={t.settings.apiKeys.revoke}
                  onClick={() => void handleRevokeService(service)}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            </div>
          );
        })}

        {status && !status.keyring_available && status.backend === 'file' && (
          <div style={{ display: 'flex', gap: 6, fontSize: 11, color: 'var(--text-muted)' }}>
            <ShieldAlert size={12} />
            <span>{t.settings.apiKeys.backendFile}</span>
          </div>
        )}
      </div>
    </div>
  );
};
