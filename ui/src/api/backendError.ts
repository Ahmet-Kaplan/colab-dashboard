/**
 * Stable machine-readable error codes sent by the Rust backend (`src-tauri/src/errors.rs`).
 * Tauri commands reject with `{ code, message }`; `message` is the original English text.
 * Codes are append-only on the backend; an unrecognised code is treated like `UNKNOWN`.
 */
export const BACKEND_ERROR_CODES = [
  'VM_STOP_FAILED',
  'KILL_ALL_PARTIAL',
  'DUPLICATE_STOP_FAILED',
  'UPDATE_UNVERIFIED',
  'UPDATE_VERIFICATION_FAILED',
  'UPDATE_CHECK_FAILED',
  'UPDATE_DOWNLOAD_FAILED',
  'UPDATE_FILE_INVALID',
  'UPDATE_NO_ASSET',
  'AUTH_REQUIRED',
  'SERVICES_ACTIVE',
  'OAUTH_CANCELLED',
  'OAUTH_TIMEOUT',
  'SERVICE_SLEEPING',
  'ACCOUNT_NOT_FOUND',
  'ALREADY_STOPPED',
  'STOP_FAILED',
  'PORT_RANGE',
  'PORT_IN_USE',
  'WORKER_ERROR',
  'STREAM_ERROR',
  'CONNECTION_REFUSED',
  'TIMEOUT',
  'BIND_FAILED',
  'OAUTH_CONFIG_MISSING',
  'OAUTH_FAILED',
  'CLI_TOKEN_MISSING',
  'MODEL_INVALID',
  'MODEL_NOT_FOUND',
  'UPDATE_INSTALL_FAILED',
  'UPDATE_SOURCE_DIRTY',
  'UPDATE_UP_TO_DATE',
  'BLENDER_MODEL_NOT_ALLOWED',
  'BLENDER_GPU_MISMATCH',
  'DRIVE_NOT_MOUNTED',
  'SKILL_INSTALL_FAILED',
  'SKILL_TARGET_MANAGED_EXTERNALLY',
  'SKILL_LOCALLY_MODIFIED',
  'CLI_SHIM_INSTALL_FAILED',
  'WORKER_TOKEN_DELIVERY_FAILED',
  'HF_TOKEN_REQUIRED',
  'HF_TOKEN_INVALID',
  'HF_TOKEN_SCOPE_INSUFFICIENT',
  'HF_ACCESS_DENIED',
  'HF_REPO_NOT_FOUND',
  'HF_PREFLIGHT_FAILED',
  'JOB_PATH_NOT_ALLOWED',
  'BACKUP_INVALID',
  'EXTERNAL_ENDPOINT_INVALID',
  'UNKNOWN',
] as const;

export type BackendErrorCode = (typeof BACKEND_ERROR_CODES)[number];

/** A rejected Tauri command. `String(err)` and `err.message` both yield the backend's text. */
export class BackendError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'BackendError';
    this.code = code;
  }

  override toString(): string {
    return this.message;
  }
}

function isCodedObject(value: unknown): value is { code: string; message?: unknown } {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as Record<string, unknown>).code === 'string'
  );
}

/**
 * Converts a raw invoke rejection into a {@link BackendError} when it carries a code.
 * Plain strings (Tauri's own errors, older backends, test doubles) pass through unchanged.
 */
export function toBackendError(raw: unknown): unknown {
  if (raw instanceof BackendError || !isCodedObject(raw)) return raw;
  const message = typeof raw.message === 'string' ? raw.message : '';
  return new BackendError(raw.code, message);
}

/** The backend error code carried by `err`, or `null` (plain strings, generic errors). */
export function errorCodeOf(err: unknown): string | null {
  if (err instanceof BackendError) return err.code;
  if (isCodedObject(err)) return err.code;
  return null;
}

/** Human text of any rejection value, never `[object Object]`. */
export function errorText(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (isCodedObject(err)) return typeof err.message === 'string' ? err.message : '';
  return String(err ?? '');
}
