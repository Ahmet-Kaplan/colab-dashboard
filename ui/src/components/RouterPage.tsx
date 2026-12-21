import React, { useState } from 'react';
import { Eye, EyeOff, KeyRound, RefreshCw, Route } from 'lucide-react';
import type { AppConfig, ModelEntry } from '../types/api';
import type { Translations } from '../i18n/translations';
import { useCopyFeedback } from '../lib/useCopyFeedback';
import { CopyIcon } from './CopyIcon';
import { rotateRouterApiKey } from '../api/apiKeys';
import { formatUserError } from '../i18n/errorMessages';

interface RouterPageProps {
  config: AppConfig;
  openaiBaseUrl: string;
  anthropicBaseUrl: string;
  compatBaseUrl: string;
  catalog: ModelEntry[];
  t: Translations;
  onSaveConfig: (next: AppConfig) => Promise<void>;
}

function generateApiKey(): string {
  const chars = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
  let out = 'sk-colab-';
  for (let i = 0; i < 32; i++) {
    out += chars[Math.floor(Math.random() * chars.length)];
  }
  return out;
}

export const RouterPage: React.FC<RouterPageProps> = ({
  config,
  openaiBaseUrl,
  anthropicBaseUrl,
  compatBaseUrl,
  catalog,
  t,
  onSaveConfig,
}) => {
  const [portDraft, setPortDraft] = useState(String(config.api_port));
  const [apiKeyDraft, setApiKeyDraft] = useState(config.api_key ?? '');
  const [showKey, setShowKey] = useState(false);
  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);
  const { copy, statusFor } = useCopyFeedback(1600);

  const defaultChatModel =
    config.services.qwen_vl.selected_model_id ||
    catalog.find((m) => m.service === 'qwen_vl' && !m.uncensored)?.id ||
    catalog.find((m) => m.service === 'qwen_vl')?.id ||
    'qwen38-27b';

  const copyText = (id: string, value: string) => copy(value, id);

  const handleSave = async () => {
    const parsedPort = Number(portDraft);
    const safePort =
      Number.isInteger(parsedPort) && parsedPort >= 1024 && parsedPort <= 65535
        ? parsedPort
        : config.api_port;
    setPortDraft(String(safePort));
    setSaving(true);
    try {
      await onSaveConfig({
        ...config,
        api_port: safePort,
        api_key: apiKeyDraft.trim() || null,
      });
      setSavedNotice(true);
      setTimeout(() => setSavedNotice(false), 1800);
    } finally {
      setSaving(false);
    }
  };

  const handleRotate = async () => {
    setRotating(true);
    setRotateError(null);
    try {
      const rotated = await rotateRouterApiKey();
      setApiKeyDraft(rotated.key);
      await onSaveConfig({ ...config, api_key: rotated.key });
      setSavedNotice(true);
      setTimeout(() => setSavedNotice(false), 1800);
    } catch (err) {
      setRotateError(formatUserError(err, t));
    } finally {
      setRotating(false);
    }
  };

  const activeKey = config.api_key || 'sk-colab-...';
  const claudeCodeSnippet = `ANTHROPIC_BASE_URL="${anthropicBaseUrl}" \\\nANTHROPIC_AUTH_TOKEN="${activeKey}" \\\nclaude --model ${defaultChatModel}`;
  const codexSnippet = `OPENAI_BASE_URL="${openaiBaseUrl}" \\\nOPENAI_API_KEY="${activeKey}" \\\ncodex --model ${defaultChatModel}`;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
      <div className="section-header">
        <h2>{t.router.title}</h2>
      </div>

      <div className="router-grid">
        <div className="card">
          <div className="router-card-title">
            <Route size={15} />
            <span>{t.topbar.routerEndpoints}</span>
          </div>

          <div className="router-endpoint-list">
            {[
              { id: 'openai', label: t.topbar.openaiRouter, url: openaiBaseUrl },
              { id: 'anthropic', label: t.topbar.anthropicRouter, url: anthropicBaseUrl },
              { id: 'v1', label: t.topbar.compatRouter, url: compatBaseUrl },
            ].map((ep) => (
              <div key={ep.id} className="router-endpoint-row">
                <div className="router-endpoint-meta">
                  <span className="router-endpoint-label">{ep.label}</span>
                  <code className="router-endpoint-url">{ep.url}</code>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  aria-label={`${t.snippets.copy}: ${ep.label}`}
                  title={`${t.snippets.copy}: ${ep.label}`}
                  onClick={() => void copyText(ep.id, ep.url)}
                >
                  <CopyIcon status={statusFor(ep.id)} t={t} />
                </button>
              </div>
            ))}
          </div>
        </div>

        <div className="card">
          <div className="router-card-title">
            <KeyRound size={15} />
            <span>{t.router.authSection}</span>
          </div>

          <div className="field">
            <label>{t.settings.apiPort}</label>
            <input
              aria-label={t.settings.apiPort}
              className="input"
              type="number"
              min={1024}
              max={65535}
              value={portDraft}
              onChange={(e) => setPortDraft(e.target.value)}
            />
          </div>

          <div className="field">
            <label>{t.settings.apiKey}</label>
            <div style={{ display: 'flex', gap: 6 }}>
              <input
                aria-label={t.settings.apiKey}
                className="input"
                type={showKey ? 'text' : 'password'}
                value={apiKeyDraft}
                onChange={(e) => setApiKeyDraft(e.target.value)}
                placeholder="sk-colab-..."
              />
              <button
                type="button"
                className="btn btn-sm"
                aria-label={showKey ? t.settings.hideKey : t.settings.showKey}
                title={showKey ? t.settings.hideKey : t.settings.showKey}
                onClick={() => setShowKey((v) => !v)}
              >
                {showKey ? <EyeOff size={13} /> : <Eye size={13} />}
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => setApiKeyDraft(generateApiKey())}
                aria-label={t.settings.generateKey}
                title={t.settings.generateKey}
              >
                <RefreshCw size={13} />
              </button>
              <button
                type="button"
                className="btn btn-sm"
                aria-label={t.settings.copyKey}
                title={t.settings.copyKey}
                onClick={() => void copyText('key', apiKeyDraft)}
              >
                <CopyIcon status={statusFor('key')} t={t} />
              </button>
            </div>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <button
              type="button"
              className="btn btn-primary"
              disabled={saving}
              onClick={() => void handleSave()}
            >
              {t.settings.save}
            </button>
            <button
              type="button"
              className="btn"
              data-testid="router-rotate-api-key"
              disabled={rotating}
              onClick={() => void handleRotate()}
            >
              <RefreshCw size={13} />
              {t.settings.apiKeys.rotate}
            </button>
            {savedNotice && <span style={{ fontSize: 12, color: '#34d399' }}>{t.settings.saved}</span>}
            {rotateError && (
              <span role="alert" style={{ fontSize: 12, color: '#f87171' }}>
                {rotateError}
              </span>
            )}
          </div>
        </div>
      </div>

      <div className="router-grid">
        <div className="card">
          <div className="router-snippet-top">
            <strong>Claude Code (Anthropic)</strong>
            <button
              type="button"
              className="btn btn-sm"
              aria-label={`${t.snippets.copy}: Claude Code`}
              title={`${t.snippets.copy}: Claude Code`}
              onClick={() => void copyText('claude', claudeCodeSnippet)}
            >
              <CopyIcon status={statusFor('claude')} t={t} />
            </button>
          </div>
          <pre className="code-block">{claudeCodeSnippet}</pre>
        </div>

        <div className="card">
          <div className="router-snippet-top">
            <strong>Codex / OpenAI CLI</strong>
            <button
              type="button"
              className="btn btn-sm"
              aria-label={`${t.snippets.copy}: Codex`}
              title={`${t.snippets.copy}: Codex`}
              onClick={() => void copyText('codex', codexSnippet)}
            >
              <CopyIcon status={statusFor('codex')} t={t} />
            </button>
          </div>
          <pre className="code-block">{codexSnippet}</pre>
        </div>
      </div>
    </div>
  );
};
