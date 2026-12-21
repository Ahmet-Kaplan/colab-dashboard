import { errorCodeOf, errorText, type BackendErrorCode } from '../api/backendError';
import type { Translations } from './translations';

type ErrorKey = Exclude<keyof Translations['errors'], 'httpServer'>;

/** Localized message for each backend error code; `UNKNOWN` falls back to the message text. */
const CODE_MESSAGES: Record<Exclude<BackendErrorCode, 'UNKNOWN'>, ErrorKey> = {
  VM_STOP_FAILED: 'stopMayRun',
  KILL_ALL_PARTIAL: 'killAllPartial',
  DUPLICATE_STOP_FAILED: 'duplicateGuard',
  UPDATE_UNVERIFIED: 'updateUnverified',
  UPDATE_VERIFICATION_FAILED: 'updateVerificationFailed',
  UPDATE_CHECK_FAILED: 'updateCheckFailed',
  UPDATE_DOWNLOAD_FAILED: 'updateDownloadFailed',
  UPDATE_FILE_INVALID: 'updateFileInvalid',
  UPDATE_NO_ASSET: 'updateNoAsset',
  AUTH_REQUIRED: 'authExpired',
  SERVICES_ACTIVE: 'activeVmsBlock',
  OAUTH_CANCELLED: 'oauthCancelled',
  OAUTH_TIMEOUT: 'oauthTimeout',
  SERVICE_SLEEPING: 'serviceSleeping',
  ACCOUNT_NOT_FOUND: 'accountNotFound',
  ALREADY_STOPPED: 'alreadyStopped',
  STOP_FAILED: 'stopFailed',
  PORT_RANGE: 'invalidPort',
  PORT_IN_USE: 'portInUse',
  WORKER_ERROR: 'workerError',
  STREAM_ERROR: 'streamError',
  CONNECTION_REFUSED: 'connectionRefused',
  TIMEOUT: 'timeout',
  BIND_FAILED: 'bindFailed',
  OAUTH_CONFIG_MISSING: 'oauthConfigMissing',
  OAUTH_FAILED: 'oauthFailed',
  CLI_TOKEN_MISSING: 'cliTokenMissing',
  MODEL_INVALID: 'modelInvalid',
  MODEL_NOT_FOUND: 'modelNotFound',
  UPDATE_INSTALL_FAILED: 'updateInstallFailed',
  UPDATE_SOURCE_DIRTY: 'updateSourceDirty',
  UPDATE_UP_TO_DATE: 'updateUpToDate',
  BLENDER_MODEL_NOT_ALLOWED: 'blenderModelNotAllowed',
  BLENDER_GPU_MISMATCH: 'blenderGpuMismatch',
  DRIVE_NOT_MOUNTED: 'driveNotMounted',
  SKILL_INSTALL_FAILED: 'skillInstallFailed',
  SKILL_TARGET_MANAGED_EXTERNALLY: 'skillManagedExternally',
  SKILL_LOCALLY_MODIFIED: 'skillLocallyModified',
  CLI_SHIM_INSTALL_FAILED: 'cliShimInstallFailed',
  WORKER_TOKEN_DELIVERY_FAILED: 'workerTokenDeliveryFailed',
  HF_TOKEN_REQUIRED: 'hfTokenRequired',
  HF_TOKEN_INVALID: 'hfTokenInvalid',
  HF_TOKEN_SCOPE_INSUFFICIENT: 'hfTokenScopeInsufficient',
  HF_ACCESS_DENIED: 'hfAccessDenied',
  HF_REPO_NOT_FOUND: 'hfRepoNotFound',
  HF_PREFLIGHT_FAILED: 'hfPreflightFailed',
  JOB_PATH_NOT_ALLOWED: 'jobPathNotAllowed',
  BACKUP_INVALID: 'backupInvalid',
  EXTERNAL_ENDPOINT_INVALID: 'externalEndpointInvalid',
};

/** Message prefixes of the Blender/skill/CLI-shim/HF errors (`*_PREFIX` in errors.rs), lower-cased. */
const PREFIX_MESSAGES: ReadonlyArray<readonly [string, ErrorKey]> = [
  ['job log path is not inside the configured job log folders', 'jobPathNotAllowed'],
  ['backup file is invalid', 'backupInvalid'],
  ['external endpoint is invalid', 'externalEndpointInvalid'],
  ['blender model not allowed', 'blenderModelNotAllowed'],
  ['blender gpu mismatch', 'blenderGpuMismatch'],
  ['google drive is not mounted', 'driveNotMounted'],
  ['skill install failed', 'skillInstallFailed'],
  ['skill target is managed externally', 'skillManagedExternally'],
  ['skill was modified locally', 'skillLocallyModified'],
  ['cli shortcut install failed', 'cliShimInstallFailed'],
  ['worker token delivery failed', 'workerTokenDeliveryFailed'],
  ['hugging face token required', 'hfTokenRequired'],
  ['hugging face token is invalid', 'hfTokenInvalid'],
  ['hugging face token lacks gated repository access', 'hfTokenScopeInsufficient'],
  ['hugging face access denied', 'hfAccessDenied'],
  ['hugging face model repository not found', 'hfRepoNotFound'],
  ['hugging face access check failed', 'hfPreflightFailed'],
];

const HF_ERROR_CODES = new Set<string>([
  'HF_TOKEN_REQUIRED',
  'HF_TOKEN_INVALID',
  'HF_TOKEN_SCOPE_INSUFFICIENT',
  'HF_ACCESS_DENIED',
  'HF_REPO_NOT_FOUND',
  'HF_PREFLIGHT_FAILED',
]);

/** Classifies raw Hugging Face Hub errors before the generic 401 Google-auth rule. */
export function classifyRawHfErrorCode(raw: string | null | undefined): BackendErrorCode | null {
  const lower = (raw ?? '').trim().toLowerCase();
  if (!lower) return null;
  if (lower.startsWith('hugging face token required')) return 'HF_TOKEN_REQUIRED';
  if (lower.startsWith('hugging face token is invalid')) return 'HF_TOKEN_INVALID';
  if (lower.startsWith('hugging face token lacks gated repository access')) {
    return 'HF_TOKEN_SCOPE_INSUFFICIENT';
  }
  if (lower.startsWith('hugging face access denied')) return 'HF_ACCESS_DENIED';
  if (lower.startsWith('hugging face model repository not found')) return 'HF_REPO_NOT_FOUND';
  if (lower.startsWith('hugging face access check failed')) return 'HF_PREFLIGHT_FAILED';
  const mentionsHf =
    lower.includes('huggingface.co') ||
    lower.includes('gated repo') ||
    lower.includes('gatedrepo') ||
    lower.includes('repositorynotfound') ||
    lower.includes('hf_hub');
  if (!mentionsHf) return null;
  if (
    lower.includes('invalid username or password') ||
    lower.includes('invalid credentials') ||
    lower.includes('invalid user token')
  ) {
    return 'HF_TOKEN_INVALID';
  }
  if (
    lower.includes('fine-grained') ||
    lower.includes('finegrained') ||
    lower.includes('public gated repositories') ||
    lower.includes('public gated repos') ||
    (lower.includes('token settings') &&
      (lower.includes('gated') || lower.includes('repository') || lower.includes('permission')))
  ) {
    return 'HF_TOKEN_SCOPE_INSUFFICIENT';
  }
  if (
    lower.includes('not in the authorized list') ||
    (lower.includes('gated') && /\b403\b/.test(lower)) ||
    (lower.includes('restricted') && /\b403\b/.test(lower))
  ) {
    return 'HF_ACCESS_DENIED';
  }
  if (
    lower.includes('gated repo') ||
    lower.includes('gatedrepo') ||
    lower.includes('cannot access gated') ||
    (lower.includes('access to model') && lower.includes('restricted'))
  ) {
    return lower.includes('please log in') || lower.includes('must be authenticated')
      ? 'HF_TOKEN_REQUIRED'
      : 'HF_ACCESS_DENIED';
  }
  if (
    lower.includes('repository not found') ||
    lower.includes('repositorynotfound') ||
    /\b404\b/.test(lower)
  ) {
    return 'HF_REPO_NOT_FOUND';
  }
  if (/\b401\b/.test(lower)) return 'HF_TOKEN_INVALID';
  if (/\b403\b/.test(lower)) return 'HF_ACCESS_DENIED';
  return null;
}

/** Builds a safe canonical `https://huggingface.co/<owner>/<repo>` URL, or `null` if invalid. */
export function safeHfModelUrl(hfRepo: string | null | undefined): string | null {
  const trimmed = (hfRepo ?? '').trim();
  if (!/^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/.test(trimmed)) return null;
  const [owner, name] = trimmed.split('/');
  if (owner === '.' || owner === '..' || name === '.' || name === '..') return null;
  return `https://huggingface.co/${owner}/${name}`;
}

export function isHfErrorCode(code: string | null | undefined): boolean {
  return Boolean(code && HF_ERROR_CODES.has(code));
}

/** Localized message for a backend error code, or `null` for `UNKNOWN` / unrecognised codes. */
export function messageForErrorCode(code: string | null | undefined, t: Translations): string | null {
  if (!code || !Object.prototype.hasOwnProperty.call(CODE_MESSAGES, code)) return null;
  return t.errors[CODE_MESSAGES[code as keyof typeof CODE_MESSAGES]];
}

function stripSensitiveDetails(raw: string): string {
  return raw
    .replace(/Bearer\s+[A-Za-z0-9._~+/-]+/gi, 'Bearer [redacted]')
    .replace(/\b(?:sk-colab-|hf_|ya29\.)[A-Za-z0-9_-]{6,}/g, '[redacted]')
    // Linux/macOS home dirs and Windows profiles (raw or JSON-escaped backslashes).
    .replace(/(?:\/(?:home|Users)\/[^\s:'"]+|\b[A-Z]:\\{1,2}Users\\{1,2}[^\s:'"]+)/gi, '<local-path>')
    .replace(/\s+/g, ' ')
    .replace(/^(?:[A-Za-z]*Error|error):\s*/, '')
    .trim();
}

/**
 * Converts raw backend/network errors into concise, localized user-facing messages
 * while stripping local filesystem paths and credentials from fallback details.
 */
export function formatUserError(err: unknown, t: Translations): string {
  // Backend errors carry a stable code (see `api/backendError.ts`); map it first so wording
  // changes in the English message cannot change the category. Messages without a known code
  // (fetch/HTTP errors, Tauri's own errors, `UNKNOWN`) use the English matching below.
  const driveError = errorText(err).trim().toLowerCase();
  if (driveError.startsWith('drive api disabled')) return t.settings.driveApiDisabled;
  if (driveError.startsWith('drive account permission denied')) return t.settings.driveForbidden;
  if (driveError.startsWith('drive login already pending')) return t.settings.driveConsentPending;
  if (driveError.startsWith('drive consent denied') || driveError.startsWith('google drive oauth error')) {
    if (/invalid_scope|invalid_client|unauthorized_client|redirect_uri_mismatch/.test(driveError)) {
      return t.settings.driveOAuthClientError;
    }
    return t.settings.driveConsentDenied;
  }
  if (driveError.startsWith('google drive access was not granted')) return t.settings.driveConsentDenied;
  if (driveError.startsWith('google drive was authorized for') || driveError.startsWith('active account changed during drive')) return t.settings.driveWrongAccount;
  if (driveError.startsWith('could not verify the google drive account') || driveError.startsWith('drive account verification network')) return t.settings.driveVerifyFailed;
  if (driveError.startsWith('drive account authorization expired') || driveError.startsWith('google drive authorization has expired')) return t.settings.driveSessionExpired;
  if (driveError.includes('waiting for google drive browser authorization') || driveError.startsWith('drive callback invalid')) return t.settings.driveNoCallback;
  const byCode = messageForErrorCode(errorCodeOf(err), t);
  if (byCode) return byCode;
  const raw = errorText(err);
  const trimmed = raw.trim();
  if (!trimmed) return t.errors.generic;

  const lower = trimmed.toLowerCase();
  // Stop/provision failures first: their details can mention auth or timeouts, but the
  // important news is that a VM may still be running.
  if (lower.startsWith('failed to stop colab vm')) return t.errors.stopMayRun;
  if (lower.startsWith('kill all vms could not stop')) return t.errors.killAllPartial;
  if (lower.startsWith('could not stop existing session')) return t.errors.duplicateGuard;
  // Messages that end in tool output or OS errors (which may say "401" or "timed out") are
  // matched by their own prefix first; mirrors `ErrorCode::classify` in errors.rs.
  if (
    [
      'oauth authorization denied',
      'oauth authorization code or redirect url is empty',
      'invalid oauth redirect url',
      'oauth redirect url did not contain',
      'oauth state mismatch',
      'oauth loopback callback did not include',
      'oauth completion cancelled before',
      'no oauth account flow is currently pending',
      'failed to bind local oauth callback listener',
      'failed to read oauth callback port',
    ].some((p) => lower.startsWith(p))
  ) {
    return t.errors.oauthFailed;
  }
  for (const [prefix, key] of PREFIX_MESSAGES) {
    if (lower.startsWith(prefix)) return t.errors[key];
  }
  const rawHfCode = classifyRawHfErrorCode(trimmed);
  if (rawHfCode) {
    const hfMsg = messageForErrorCode(rawHfCode, t);
    if (hfMsg) return hfMsg;
  }
  if (lower.startsWith('failed to bind ')) {
    return lower.includes('port is already in use') ? t.errors.portInUse : t.errors.bindFailed;
  }
  if (lower.startsWith('oauth client config')) return t.errors.oauthConfigMissing;
  if (lower.startsWith('no existing google-colab-cli oauth token')) return t.errors.cliTokenMissing;
  if (lower.startsWith('model `id` and `hf_repo` are required')) return t.errors.modelInvalid;
  if (lower.startsWith('custom model `')) return t.errors.modelNotFound;
  if (lower.startsWith('local repository at ')) return t.errors.updateSourceDirty;
  if (lower.startsWith('already on the latest version')) return t.errors.updateUpToDate;
  if (
    [
      'package installation failed',
      'failed launching pkexec',
      'failed moving verified update',
      'failed to restrict updates directory',
      'updates directory ',
      'refusing release asset with unsafe',
      'refusing update target with unsafe',
      'git fetch failed',
      'git pull --ff-only failed',
      'build failed during self-update',
    ].some((p) => lower.startsWith(p))
  ) {
    return t.errors.updateInstallFailed;
  }
  // Updater integrity errors. These must precede the generic GitHub Releases check because the
  // "no checksum" message points users at the GitHub Releases page.
  if (
    lower.includes('publishes no sha-256 checksum') ||
    lower.includes('has no signed checksum file') ||
    lower.includes('is missing the signature') ||
    lower.includes('checksum file has no sha-256 entry') ||
    lower.includes('malformed sha-256 entry') ||
    lower.includes('malformed update signature')
  ) {
    return t.errors.updateUnverified;
  }
  if (
    lower.includes('failed sha-256 verification') ||
    lower.includes('checksum mismatch between') ||
    lower.includes('signature verification failed') ||
    lower.includes('refusing to download update from untrusted location') ||
    lower.includes('does not carry the release version')
  ) {
    return t.errors.updateVerificationFailed;
  }
  if (
    lower.includes('github releases') ||
    lower.includes('github release json')
  ) {
    return t.errors.updateCheckFailed;
  }
  if (
    lower.startsWith('failed to download update') ||
    lower.startsWith('download interrupted') ||
    lower.startsWith('failed to build download client')
  ) {
    return t.errors.updateDownloadFailed;
  }
  if (lower.includes('downloaded update file is empty') || lower.includes('downloaded file size mismatch')) {
    return t.errors.updateFileInvalid;
  }
  if (lower.startsWith('no downloadable release asset')) return t.errors.updateNoAsset;
  // Bounded so ports like `:18401` or fields like `idle_timeout_minutes` do not match.
  if (lower.includes('invalid_grant') || lower.includes('token expired') || /\b401\b/.test(lower)) {
    return t.errors.authExpired;
  }
  if (
    lower.includes('while services are active') ||
    lower.includes('stop active services first')
  ) {
    return t.errors.activeVmsBlock;
  }
  if (lower.includes('oauth') && lower.includes('cancel')) {
    return t.errors.oauthCancelled;
  }
  if (lower.includes('timed out waiting for oauth') || lower.includes('oauth') && lower.includes('timed out')) {
    return t.errors.oauthTimeout;
  }
  if (lower.includes('service_sleeping') || (lower.includes('sleeping') && lower.includes('auto_wake'))) {
    return t.errors.serviceSleeping;
  }
  if (/account\s+`?[^`\s]*`?\s+not found/.test(lower)) {
    return t.errors.accountNotFound;
  }
  if (lower.includes('no longer assigned')) {
    return t.errors.alreadyStopped;
  }
  if (
    lower.includes('unassign failed') ||
    lower.includes('unexpected unassign output') ||
    lower.includes('refusing to unassign')
  ) {
    return t.errors.stopFailed;
  }
  if (lower.includes('ports must be between')) {
    return t.errors.invalidPort;
  }
  if (/\bworker returned error\b/.test(lower)) {
    return t.errors.workerError;
  }
  if (lower.includes('upstream streaming error')) {
    return t.errors.streamError;
  }
  if (lower.includes('econnrefused') || lower.includes('connection refused') || lower.includes('failed to fetch')) {
    return t.errors.connectionRefused;
  }
  if (lower.includes('timed out') || /(?<!_)timeout(?!_)/.test(lower)) {
    return t.errors.timeout;
  }

  const http = /^HTTP (\d{3})\b:?\s*([\s\S]*)$/i.exec(trimmed);
  if (http) {
    const status = Number(http[1]);
    if (status === 429) return t.errors.rateLimited;
    if (status >= 500) return t.errors.httpServer.replace('{status}', String(status));
    const detail = extractJsonErrorMessage(http[2]);
    if (detail) return truncate(stripSensitiveDetails(detail));
  }

  const sanitized = stripSensitiveDetails(trimmed);
  if (!sanitized || lower.includes('stack backtrace') || lower.includes('traceback (most recent call last)')) {
    return t.errors.generic;
  }
  return truncate(sanitized);
}

/**
 * Backend *status* text (service `error_message`, `drive_error`, machine load-probe errors) is
 * already a human description, often with an appended "still running and consuming CU" warning.
 * Unlike {@link formatUserError} it is not collapsed into a generic category or cut at 180 chars,
 * which would drop that warning; it is only stripped of local paths and credentials.
 */
export function formatStatusMessage(raw: unknown, t: Translations): string {
  const text = errorText(raw);
  const lower = text.toLowerCase();
  if (!text.trim() || lower.includes('stack backtrace') || lower.includes('traceback (most recent call last)')) {
    return t.errors.generic;
  }
  const sanitized = stripSensitiveDetails(text);
  if (!sanitized) return t.errors.generic;
  return sanitized.length > 600 ? `${sanitized.slice(0, 597)}...` : sanitized;
}

/**
 * Error text stored on an MCP activity record: the default rejection and approval-timeout texts
 * are localized; anything else (a reason the user typed, a tool failure) is shown sanitized.
 */
export function formatMcpRecordError(raw: string, t: Translations): string {
  const lower = raw.trim().toLowerCase();
  if (lower === 'rejected by user') return t.mcp.rejectedByUser;
  if (lower.startsWith('approval timed out after')) return t.mcp.approvalTimedOut;
  return formatStatusMessage(raw, t);
}

/**
 * Localizes the watchdog's CU guardrail reason (`Daily|Session CU limit exceeded (a / b CU)`);
 * any other text is shown sanitized.
 */
export function formatGuardrailReason(raw: string, t: Translations): string {
  const m = /^(Daily|Session) CU limit exceeded \(([\d.]+) \/ ([\d.]+) CU\)$/.exec(raw.trim());
  if (!m) return formatStatusMessage(raw, t);
  const template = m[1] === 'Daily' ? t.topbar.guardrailDaily : t.topbar.guardrailSession;
  return template.replace('{spent}', m[2]).replace('{limit}', m[3]);
}

const RUNNING_VM_CODES = new Set<string>(['VM_STOP_FAILED', 'KILL_ALL_PARTIAL', 'DUPLICATE_STOP_FAILED']);

/**
 * True when a backend status message warns that a Colab VM may still be running (and billing).
 * `code` is the payload's `error_code` when the backend sent one.
 */
export function mentionsRunningVm(raw: string | null | undefined, code?: string | null): boolean {
  if (code && RUNNING_VM_CODES.has(code)) return true;
  return /still running|burning cu|consuming (?:cu|compute)|retry stop|stop to terminate/i.test(raw ?? '');
}

export interface ServiceErrorPresentation {
  code: string | null;
  message: string;
  hint: string | null;
  showHfSettings: boolean;
  showHfModelLink: boolean;
  showAccountSettings: boolean;
  showGpuFallback: boolean;
}

/**
 * Resolves concise, localized, actionable presentation for a service's runtime error.
 * Avoids raw URL/traceback dumps and suppresses irrelevant GPU/retry hints on HF or auth errors.
 */
export function presentServiceError(
  raw: string | null | undefined,
  code: string | null | undefined,
  t: Translations
): ServiceErrorPresentation {
  const effectiveCode =
    code && code !== 'UNKNOWN' ? code : classifyRawHfErrorCode(raw);

  if (effectiveCode && isHfErrorCode(effectiveCode)) {
    const localized = messageForErrorCode(effectiveCode, t) ?? formatStatusMessage(raw, t);
    return {
      code: effectiveCode,
      message: localized,
      hint: null,
      showHfSettings: effectiveCode !== 'HF_PREFLIGHT_FAILED',
      showHfModelLink:
        effectiveCode === 'HF_TOKEN_REQUIRED' ||
        effectiveCode === 'HF_TOKEN_SCOPE_INSUFFICIENT' ||
        effectiveCode === 'HF_ACCESS_DENIED' ||
        effectiveCode === 'HF_REPO_NOT_FOUND',
      showAccountSettings: false,
      showGpuFallback: false,
    };
  }

  if (effectiveCode === 'AUTH_REQUIRED') {
    return {
      code: effectiveCode,
      message: messageForErrorCode(effectiveCode, t) ?? formatStatusMessage(raw, t),
      hint: null,
      showHfSettings: false,
      showHfModelLink: false,
      showAccountSettings: true,
      showGpuFallback: false,
    };
  }

  const runningVm = mentionsRunningVm(raw, effectiveCode);
  return {
    code: effectiveCode ?? null,
    message: formatStatusMessage(raw, t),
    hint: runningVm ? t.services.errorHintRunning : t.services.errorHint,
    showHfSettings: false,
    showHfModelLink: false,
    showAccountSettings: false,
    showGpuFallback: !runningVm && /503|service unavailable|capacity/i.test(raw ?? ''),
  };
}

function truncate(text: string): string {
  return text.length > 180 ? `${text.slice(0, 177)}...` : text;
}

/** Pulls a human-readable message out of `{"error":{"message":..}}`, `{"error":".."}` or `{"detail":".."}` bodies. */
function extractJsonErrorMessage(body: string): string | null {
  try {
    const parsed: unknown = JSON.parse(body);
    if (!parsed || typeof parsed !== 'object') return null;
    const obj = parsed as Record<string, unknown>;
    const err = obj.error;
    if (typeof err === 'string' && err.trim()) return err.trim();
    if (err && typeof err === 'object') {
      const msg = (err as Record<string, unknown>).message;
      if (typeof msg === 'string' && msg.trim()) return msg.trim();
    }
    if (typeof obj.detail === 'string' && obj.detail.trim()) return obj.detail.trim();
  } catch {
    // Not JSON; fall back to the sanitized raw text.
  }
  return null;
}
