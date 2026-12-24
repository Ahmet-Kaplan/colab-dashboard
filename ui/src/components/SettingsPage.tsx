import React, { useEffect, useRef, useState } from 'react';
import {
  Settings2,
  Users,
  Boxes,
  Network,
  Download,
  Cloud,
  Monitor,
  Bell,
  Check,
  Clock,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  RotateCcw,
  Save,
  ShieldAlert,
  Sparkles,
  X,
} from 'lucide-react';
import { tourProgress } from '../tour/guidance';
import type {
  AppConfig,
  ColabAccountSummary,
  DriveConnectionState,
  LanguageCode,
  ModelEntry,
  OAuthPendingInfo,
  ServiceId,
  UpdateCheckResult,
  UpdateProgressEvent,
} from '../types/api';
import { SERVICE_IDS } from '../types/api';
import type { Translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import { testNotification } from '../api/tauri';
import { applyConfigPatch, diffConfig } from '../api/configPatch';
import { DriveCacheSection } from './settings/DriveCacheSection';
import { AccountsSection } from './settings/AccountsSection';
import { ModelsSection } from './settings/ModelsSection';
import { UpdatesSection } from './settings/UpdatesSection';
import { AlertsSection } from './settings/AlertsSection';
import { ApiKeysSection } from './settings/ApiKeysSection';
import { ExternalEndpointsSection } from './settings/ExternalEndpointsSection';
import { ConnectorSection } from './settings/ConnectorSection';
import { NumberField } from './settings/NumberField';

const sections = ['general', 'access', 'accounts', 'models', 'api', 'alerts', 'updates'] as const;
type Section = (typeof sections)[number];
export type SettingsRequest = { section: Section; focusToken?: boolean };
const icons = {
  general: Settings2,
  access: Cloud,
  accounts: Users,
  models: Boxes,
  api: Network,
  alerts: Bell,
  updates: Download,
};

interface SettingsPageProps {
  config: AppConfig;
  openaiBaseUrl?: string;
  anthropicBaseUrl?: string;
  driveState?: DriveConnectionState;
  accounts?: ColabAccountSummary[];
  activeAccountId?: string | null;
  activeVms?: number;
  t: Translations;
  onSaveConfig: (next: AppConfig) => Promise<void>;
  onAddCustomModel?: (model: ModelEntry) => Promise<void>;
  onRemoveCustomModel?: (modelId: string) => Promise<void>;
  onOpenModelsPage?: () => void;
  onOpenDriveCachePage?: () => void;
  onResetAllTours: () => Promise<void>;
  onOpenOnboarding?: () => void;
  onConnectDrive?: () => Promise<DriveConnectionState | void>;
  onConfirmDriveAuth?: () => Promise<DriveConnectionState | void>;
  onSwitchAccount?: (accountId: string) => Promise<void>;
  onSwitchAccountWithStop?: (accountId: string) => Promise<void>;
  onRemoveAccount?: (accountId: string) => Promise<void>;
  onStartAddAccount?: () => Promise<OAuthPendingInfo>;
  onCompleteAddAccount?: (codeOrRedirect?: string | null) => Promise<ColabAccountSummary>;
  onCancelAddAccount?: () => void;
  onImportCliAccount?: () => Promise<ColabAccountSummary>;
  onRefreshAllAccountsUsage?: () => Promise<ColabAccountSummary[]>;
  updateInfo?: UpdateCheckResult | null;
  updateProgress?: UpdateProgressEvent | null;
  onUpdateInfoChange?: (info: UpdateCheckResult | null) => void;
  request?: SettingsRequest | null;
}

function generateRandomApiKey(): string {
  const bytes = new Uint8Array(24);
  crypto.getRandomValues(bytes);
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  return `sk-colab-${hex}`;
}

/**
 * The backend guardrail only enforces limits > 0 (see `evaluate_cu_guardrail`), so a 0, negative
 * or non-numeric limit is effectively "unlimited". Persist it as null so the UI says so.
 */
function normalizeCuLimit(v: number | null | undefined): number | null {
  return v != null && Number.isFinite(v) && v > 0 ? v : null;
}

export const SettingsPage: React.FC<SettingsPageProps> = ({
  config,
  openaiBaseUrl,
  anthropicBaseUrl,
  driveState,
  accounts = [],
  activeAccountId = null,
  activeVms = 0,
  t,
  onSaveConfig,
  onOpenModelsPage,
  onOpenDriveCachePage,
  onResetAllTours,
  onOpenOnboarding,
  onConnectDrive,
  onConfirmDriveAuth,
  onSwitchAccount,
  onSwitchAccountWithStop,
  onRemoveAccount,
  onStartAddAccount,
  onCompleteAddAccount,
  onCancelAddAccount,
  onImportCliAccount,
  onRefreshAllAccountsUsage,
  updateInfo = null,
  updateProgress = null,
  onUpdateInfoChange,
  request = null,
}) => {
  const tourSeen = tourProgress(config.completed_tour_sections ?? []);
  const [draft, setDraft] = useState<AppConfig>(() => structuredClone(config));
  const previousConfig = useRef(config);
  const [section, setSection] = useState<Section>(request?.section ?? 'general');
  const [saving, setSaving] = useState(false);
  const [savedFlag, setSavedFlag] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [showApiKey, setShowApiKey] = useState(false);
  const [copiedKey, setCopiedKey] = useState(false);
  const [copiedUrl, setCopiedUrl] = useState<'openai' | 'anthropic' | null>(null);

  const labels = t.settings.sections;
  const navigate = (next: Section) => {
    setSection(next);
    setShowApiKey(false);
  };
  useEffect(() => {
    if (request) navigate(request.section);
  }, [request]);

  const handleTabKey = (event: React.KeyboardEvent, index: number) => {
    const last = sections.length - 1;
    const target = {
      ArrowLeft: index ? index - 1 : last,
      ArrowRight: index === last ? 0 : index + 1,
      Home: 0,
      End: last,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    navigate(sections[target]);
    document.getElementById('settings-tab-' + sections[target])?.focus();
  };

  useEffect(() => {
    // A Drive connection or account refresh can update one field mid-wizard.
    // Apply only incoming changes, keeping edits on the other steps and tabs.
    const patch = diffConfig(previousConfig.current, config);
    previousConfig.current = config;
    if (Object.keys(patch).length) setDraft((prev) => applyConfigPatch(prev, patch));
  }, [config]);

  const updateServiceTimeout = (serviceId: ServiceId, minutes: number) => {
    setDraft((prev) => ({
      ...prev,
      services: {
        ...prev.services,
        [serviceId]: {
          ...prev.services[serviceId],
          idle_timeout_minutes: minutes,
        },
      },
    }));
  };

  const handleSave = async () => {
    setShowApiKey(false);
    setSaving(true);
    setSaveError(null);
    const dailyLimit = normalizeCuLimit(draft.daily_cu_limit);
    const sessionLimit = normalizeCuLimit(draft.session_cu_limit);
    if (dailyLimit !== draft.daily_cu_limit || sessionLimit !== draft.session_cu_limit) {
      setDraft((p) => ({ ...p, daily_cu_limit: dailyLimit, session_cu_limit: sessionLimit }));
    }
    try {
      await onSaveConfig({
        ...draft,
        daily_cu_limit: dailyLimit,
        session_cu_limit: sessionLimit,
        api_port: Math.max(1024, Math.min(65535, Number(draft.api_port) || 8765)),
        mcp_port: Math.max(1024, Math.min(65535, Number(draft.mcp_port ?? 8766) || 8766)),
        api_key: draft.api_key && draft.api_key.trim() ? draft.api_key.trim() : null,
        hf_token: draft.hf_token && draft.hf_token.trim() ? draft.hf_token.trim() : null,
        // Absent stays absent: a backend that never sent these fields must not get them back.
        ...(draft.drive_client_id === undefined
          ? {}
          : { drive_client_id: draft.drive_client_id?.trim() || null }),
        ...(draft.drive_client_secret === undefined
          ? {}
          : { drive_client_secret: draft.drive_client_secret?.trim() || null }),
      });
      setSavedFlag(true);
      setTimeout(() => setSavedFlag(false), 2000);
    } catch (err) {
      setSaveError(formatUserError(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleCopyApiKey = async () => {
    if (!draft.api_key) return;
    try {
      await navigator.clipboard.writeText(draft.api_key);
      setCopiedKey(true);
      setTimeout(() => setCopiedKey(false), 1600);
    } catch {
      // ignore
    }
  };

  const handleRouterKeyRotated = async (key: string) => {
    setDraft((prev) => ({ ...prev, api_key: key }));
    try {
      await onSaveConfig({ ...config, api_key: key });
    } catch (err) {
      setSaveError(formatUserError(err, t));
    }
  };

  const handleCopyRouterUrl = async (kind: 'openai' | 'anthropic', url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      setCopiedUrl(kind);
      setTimeout(() => setCopiedUrl((prev) => (prev === kind ? null : prev)), 1600);
    } catch {
      // ignore
    }
  };

  const effectivePort = Math.max(1024, Math.min(65535, Number(draft.api_port) || 8765));
  const usePropsUrls = draft.api_port === config.api_port;
  const effectiveOpenaiUrl =
    usePropsUrls && openaiBaseUrl ? openaiBaseUrl : `http://127.0.0.1:${effectivePort}/openai/v1`;
  const effectiveAnthropicUrl =
    usePropsUrls && anthropicBaseUrl
      ? anthropicBaseUrl
      : `http://127.0.0.1:${effectivePort}/anthropic`;

  return (
    <div className="settings-page">
      <div className="section-header">
        <h2>{t.settings.title}</h2>

        <button type="button" className="btn btn-primary" disabled={saving} onClick={handleSave}>
          {savedFlag ? <Check size={15} /> : <Save size={15} />}
          {saving ? t.settings.saving : savedFlag ? t.settings.saved : t.settings.save}
        </button>
      </div>

      {saveError && (
        <div className="service-error-box" role="alert" data-testid="settings-save-error">
          <div>{saveError}</div>
          <div className="service-error-hint">{t.settings.saveErrorHint}</div>
        </div>
      )}

      <div className="settings-tabs" role="tablist" aria-label={t.settings.title}>
        {sections.map((id, index) => {
          const Icon = icons[id];
          return (
            <button
              key={id}
              id={`settings-tab-${id}`}
              type="button"
              role="tab"
              data-tour={id === 'models' ? 'settings-custom-models' : undefined}
              aria-selected={section === id}
              aria-controls={`settings-panel-${id}`}
              tabIndex={section === id ? 0 : -1}
              onClick={() => navigate(id)}
              onKeyDown={(e) => handleTabKey(e, index)}
            >
              <Icon size={16} aria-hidden="true" />
              {labels[id]}
            </button>
          );
        })}
      </div>

      <div
        role="tabpanel"
        id="settings-panel-general"
        aria-labelledby="settings-tab-general"
        hidden={section !== 'general'}
      >
        <div className="settings-grid">
          {/* Per-Service Idle Timeout */}
          <div className="settings-grid-item">
            <div className="card" data-tour="settings-idle">
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <Clock size={16} color="#818cf8" />
                <h3 style={{ fontSize: 15 }}>{t.settings.idleSection}</h3>
              </div>

              {SERVICE_IDS.filter((sid) => draft.services[sid]).map((sid) => (
                <div key={sid} className="toggle-row">
                  <span className="toggle-label" style={{ fontWeight: 500 }}>
                    {t.services[sid].title}
                  </span>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                    <NumberField
                      t={t}
                      min={1}
                      max={240}
                      ariaLabel={`${t.services[sid].title} — ${t.settings.idleSection}`}
                      value={draft.services[sid].idle_timeout_minutes}
                      onCommit={(v) => updateServiceTimeout(sid, v)}
                    />
                    <span style={{ fontSize: 12, color: 'var(--text-muted)', minWidth: 24 }}>
                      {t.settings.minutesUnit}
                    </span>
                  </div>
                </div>
              ))}

              <div className="toggle-row">
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.autoWakeTitle}
                </span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={draft.auto_wake}
                  aria-label={t.settings.autoWakeTitle}
                  className={`switch ${draft.auto_wake ? 'on' : ''}`}
                  onClick={() => setDraft((p) => ({ ...p, auto_wake: !p.auto_wake }))}
                />
              </div>
            </div>
          </div>

          {/* Dedicated Notifications & GPU Retry Card */}
          <div className="settings-grid-item">
            <div className="card" data-testid="settings-notifications-card">
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <Bell size={16} color="#818cf8" />
                <h3 style={{ fontSize: 15 }}>{t.settings.notificationsSectionTitle}</h3>
              </div>

              <div className="toggle-row">
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.notificationsTitle}
                </span>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      void testNotification().catch(() => {});
                    }}
                  >
                    {t.settings.testNotification}
                  </button>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={draft.notifications_enabled !== false}
                    aria-label={t.settings.notificationsTitle}
                    className={`switch ${draft.notifications_enabled !== false ? 'on' : ''}`}
                    onClick={() =>
                      setDraft((p) => ({
                        ...p,
                        notifications_enabled: p.notifications_enabled === false,
                      }))
                    }
                  />
                </span>
              </div>

              <div className="toggle-row">
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.notificationSoundTitle}
                </span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={
                    draft.notifications_enabled !== false && draft.notification_sound !== false
                  }
                  aria-label={t.settings.notificationSoundTitle}
                  className={`switch ${
                    draft.notifications_enabled !== false && draft.notification_sound !== false
                      ? 'on'
                      : ''
                  }`}
                  disabled={draft.notifications_enabled === false}
                  onClick={() =>
                    setDraft((p) => ({
                      ...p,
                      notification_sound: p.notification_sound === false,
                    }))
                  }
                />
              </div>

              <div className="toggle-row">
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.retryRoundsLabel}
                </span>
                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <NumberField
                    t={t}
                    min={0}
                    max={500}
                    title="0 = ∞ (unlimited)"
                    ariaLabel={t.settings.retryRoundsLabel}
                    value={draft.provision_retry_rounds ?? 12}
                    onCommit={(v) => setDraft((p) => ({ ...p, provision_retry_rounds: v }))}
                  />
                </div>
              </div>

              <div className="toggle-row">
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.retryCooldownLabel}
                </span>
                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <NumberField
                    t={t}
                    min={5}
                    max={300}
                    ariaLabel={t.settings.retryCooldownLabel}
                    value={draft.provision_retry_cooldown_secs ?? 30}
                    onCommit={(v) => setDraft((p) => ({ ...p, provision_retry_cooldown_secs: v }))}
                  />
                  <span style={{ fontSize: 12, color: 'var(--text-muted)', minWidth: 24 }}>
                    {t.settings.secondsUnit}
                  </span>
                </div>
              </div>
            </div>
          </div>

          {/* CU Guardrails + Language + Tour Reset */}
          <div className="settings-grid-item">
            <div className="card" data-tour="settings-guardrails">
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <ShieldAlert size={16} color="#f59e0b" />
                <h3 style={{ fontSize: 15 }}>{t.settings.guardrailsSection}</h3>
              </div>

              <div className="row-2">
                <div className="field">
                  <label>{t.settings.dailyCuLimit}</label>
                  <input
                    aria-label={t.settings.dailyCuLimit}
                    className="input"
                    type="number"
                    min={0}
                    step={0.5}
                    value={draft.daily_cu_limit ?? ''}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        daily_cu_limit: e.target.value === '' ? null : Number(e.target.value),
                      }))
                    }
                    placeholder={t.settings.unlimitedPlaceholder}
                  />
                </div>

                <div className="field">
                  <label>{t.settings.sessionCuLimit}</label>
                  <input
                    aria-label={t.settings.sessionCuLimit}
                    className="input"
                    type="number"
                    min={0}
                    step={0.5}
                    value={draft.session_cu_limit ?? ''}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        session_cu_limit: e.target.value === '' ? null : Number(e.target.value),
                      }))
                    }
                    placeholder={t.settings.unlimitedPlaceholder}
                  />
                </div>
              </div>
            </div>
          </div>
          <div className="settings-grid-item">
            <div className="card">
              <div className="settings-card-title">
                <Monitor size={16} />
                <h3>{t.settings.appPreferences}</h3>
              </div>
              <div className="toggle-row" style={{ marginTop: 4 }}>
                <span className="toggle-label" style={{ fontWeight: 500 }}>
                  {t.settings.closeToTrayTitle}
                </span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={draft.close_to_tray}
                  aria-label={t.settings.closeToTrayTitle}
                  className={`switch ${draft.close_to_tray ? 'on' : ''}`}
                  onClick={() => setDraft((p) => ({ ...p, close_to_tray: !p.close_to_tray }))}
                />
              </div>

              <div className="settings-preferences">
                <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                  <span style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                    {t.settings.languageLabel}
                  </span>
                  <div className="lang-switch">
                    <button
                      type="button"
                      className={draft.language === 'tr' ? 'active' : ''}
                      onClick={() => setDraft((p) => ({ ...p, language: 'tr' as LanguageCode }))}
                    >
                      TR
                    </button>
                    <button
                      type="button"
                      className={draft.language === 'en' ? 'active' : ''}
                      onClick={() => setDraft((p) => ({ ...p, language: 'en' as LanguageCode }))}
                    >
                      EN
                    </button>
                  </div>
                </div>

                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <span
                    className="settings-guidance-progress"
                    data-testid="settings-guidance-progress"
                  >
                    {t.tour.progress
                      .replace('{done}', String(tourSeen.done))
                      .replace('{total}', String(tourSeen.total))}
                  </span>
                  {onOpenOnboarding && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      data-testid="settings-setup-check-btn"
                      onClick={onOpenOnboarding}
                    >
                      {t.onboarding.settingsCheckBtn}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void onResetAllTours()}
                  >
                    <RotateCcw size={13} />
                    {t.settings.replayTutorial}
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div
        role="tabpanel"
        id="settings-panel-access"
        aria-labelledby="settings-tab-access"
        hidden={section !== 'access'}
      >
        <DriveCacheSection
          key={activeAccountId}
          draft={draft}
          setDraft={setDraft}
          config={config}
          driveState={driveState}
          accounts={accounts}
          activeAccountId={activeAccountId}
          activeVms={activeVms}
          t={t}
          visible={section === 'access'}
          request={request?.focusToken ? request : null}
          onSave={handleSave}
          saving={saving}
          saved={savedFlag}
          onConnectDrive={onConnectDrive}
          onConfirmDriveAuth={onConfirmDriveAuth}
          onOpenDriveCachePage={onOpenDriveCachePage}
        />
      </div>

      <div
        role="tabpanel"
        id="settings-panel-accounts"
        aria-labelledby="settings-tab-accounts"
        hidden={section !== 'accounts'}
      >
        <AccountsSection
          accounts={accounts}
          activeAccountId={activeAccountId}
          activeVms={activeVms}
          t={t}
          onSwitchAccount={onSwitchAccount}
          onSwitchAccountWithStop={onSwitchAccountWithStop}
          onRemoveAccount={onRemoveAccount}
          onStartAddAccount={onStartAddAccount}
          onCompleteAddAccount={onCompleteAddAccount}
          onCancelAddAccount={onCancelAddAccount}
          onImportCliAccount={onImportCliAccount}
          onRefreshAllAccountsUsage={onRefreshAllAccountsUsage}
        />
      </div>

      <div
        role="tabpanel"
        id="settings-panel-models"
        aria-labelledby="settings-tab-models"
        hidden={section !== 'models'}
      >
        <ModelsSection
          t={t}
          onOpenModelsPage={onOpenModelsPage}
        />
        <div className="settings-grid">
          <div className="settings-grid-item">
            <ExternalEndpointsSection t={t} />
          </div>
        </div>
      </div>

      <div
        role="tabpanel"
        id="settings-panel-api"
        aria-labelledby="settings-tab-api"
        hidden={section !== 'api'}
      >
        {/* Local OpenAI API Server */}
        <div className="settings-grid-item">
          <div className="card">
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              <KeyRound size={16} color="#38bdf8" />
              <h3 style={{ fontSize: 15 }}>{t.settings.apiSection}</h3>
            </div>

            <div className="row-2">
              <div className="field">
                <label>{t.settings.apiPort}</label>
                <NumberField
                  t={t}
                  min={1024}
                  max={65535}
                  ariaLabel={t.settings.apiPort}
                  style={{ width: '100%', textAlign: 'left' }}
                  value={draft.api_port}
                  onCommit={(v) => setDraft((p) => ({ ...p, api_port: v }))}
                />
              </div>

              <div className="field">
                <label>{t.settings.mcpPort}</label>
                <NumberField
                  t={t}
                  min={1024}
                  max={65535}
                  ariaLabel={t.settings.mcpPort}
                  style={{ width: '100%', textAlign: 'left' }}
                  value={draft.mcp_port ?? 8766}
                  onCommit={(v) => setDraft((p) => ({ ...p, mcp_port: v }))}
                />
              </div>
            </div>

            <div className="field">
              <label>{t.settings.routerEndpointsLabel}</label>
              <div className="router-url-list">
                <div className="router-url-row" data-testid="settings-openai-url-row">
                  <span className="router-url-badge">OpenAI</span>
                  <code className="router-url-code">{effectiveOpenaiUrl}</code>
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid="settings-copy-openai-url"
                    onClick={() => void handleCopyRouterUrl('openai', effectiveOpenaiUrl)}
                  >
                    {copiedUrl === 'openai' ? (
                      <Check size={13} color="#10b981" />
                    ) : (
                      <Copy size={13} />
                    )}
                    {copiedUrl === 'openai' ? t.snippets.copied : t.settings.copyKey}
                  </button>
                </div>
                <div className="router-url-row" data-testid="settings-anthropic-url-row">
                  <span className="router-url-badge">Anthropic</span>
                  <code className="router-url-code">{effectiveAnthropicUrl}</code>
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid="settings-copy-anthropic-url"
                    onClick={() => void handleCopyRouterUrl('anthropic', effectiveAnthropicUrl)}
                  >
                    {copiedUrl === 'anthropic' ? (
                      <Check size={13} color="#10b981" />
                    ) : (
                      <Copy size={13} />
                    )}
                    {copiedUrl === 'anthropic' ? t.snippets.copied : t.settings.copyKey}
                  </button>
                </div>
              </div>
            </div>

            <div className="field">
              <label>{t.settings.apiKey}</label>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                <input
                  aria-label={t.settings.apiKey}
                  className="input"
                  type={showApiKey ? 'text' : 'password'}
                  data-testid="settings-api-key-input"
                  value={draft.api_key ?? ''}
                  onChange={(e) => setDraft((p) => ({ ...p, api_key: e.target.value }))}
                  placeholder={t.settings.apiKeyPlaceholder}
                  style={{ fontFamily: 'var(--font-mono)', fontSize: 12, flex: 1, minWidth: 140 }}
                />
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid="settings-toggle-api-key"
                  onClick={() => setShowApiKey((v) => !v)}
                  aria-label={showApiKey ? t.settings.hideKey : t.settings.showKey}
                  title={showApiKey ? t.settings.hideKey : t.settings.showKey}
                >
                  {showApiKey ? <EyeOff size={13} /> : <Eye size={13} />}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setDraft((p) => ({ ...p, api_key: generateRandomApiKey() }))}
                >
                  <Sparkles size={13} />
                  {t.settings.generateKey}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid="settings-copy-api-key"
                  disabled={!draft.api_key}
                  onClick={handleCopyApiKey}
                >
                  {copiedKey ? <Check size={13} color="#10b981" /> : <Copy size={13} />}
                  {copiedKey ? t.snippets.copied : t.settings.copyKey}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  data-testid="settings-clear-api-key"
                  disabled={!draft.api_key}
                  onClick={() => setDraft((p) => ({ ...p, api_key: '' }))}
                  aria-label={t.settings.clearKey}
                  title={t.settings.clearKey}
                >
                  <X size={13} />
                  {t.settings.clearKey}
                </button>
              </div>
            </div>

            <div className="toggle-row">
              <span className="toggle-label" style={{ fontWeight: 500 }}>
                {t.settings.mcpEnabledTitle}
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={draft.mcp_enabled ?? true}
                aria-label={t.settings.mcpEnabledTitle}
                className={`switch ${(draft.mcp_enabled ?? true) ? 'on' : ''}`}
                onClick={() => setDraft((p) => ({ ...p, mcp_enabled: !(p.mcp_enabled ?? true) }))}
              />
            </div>

            <div className="toggle-row">
              <span className="toggle-label" style={{ fontWeight: 500 }}>
                {t.settings.mcpApprovalTitle}
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={draft.mcp_require_approval ?? false}
                aria-label={t.settings.mcpApprovalTitle}
                className={`switch ${(draft.mcp_require_approval ?? false) ? 'on' : ''}`}
                onClick={() =>
                  setDraft((p) => ({
                    ...p,
                    mcp_require_approval: !(p.mcp_require_approval ?? false),
                  }))
                }
              />
            </div>
          </div>
        </div>
        <div className="settings-grid">
          <ApiKeysSection
            draft={draft}
            setDraft={setDraft}
            t={t}
            onRouterKeyRotated={handleRouterKeyRotated}
          />
          <div className="settings-grid-item">
            <ConnectorSection draft={draft} setDraft={setDraft} t={t} />
          </div>
        </div>
      </div>

      <div
        role="tabpanel"
        id="settings-panel-alerts"
        aria-labelledby="settings-tab-alerts"
        hidden={section !== 'alerts'}
      >
        <AlertsSection draft={draft} setDraft={setDraft} t={t} />
      </div>

      <div
        role="tabpanel"
        id="settings-panel-updates"
        aria-labelledby="settings-tab-updates"
        hidden={section !== 'updates'}
      >
        <UpdatesSection
          draft={draft}
          setDraft={setDraft}
          updateInfo={updateInfo}
          updateProgress={updateProgress}
          onUpdateInfoChange={onUpdateInfoChange}
          t={t}
        />
      </div>
    </div>
  );
};
