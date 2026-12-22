import type {
  ExternalEndpointHealth,
  ExternalEndpointInput,
  ExternalEndpointView,
} from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay } from './mock';

/** External OpenAI-compatible / ComfyUI endpoints (CDX-5). */

let mockEndpoints: ExternalEndpointView[] = [];

function slug(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

function upsertMock(input: ExternalEndpointInput): ExternalEndpointView[] {
  const id = slug(input.id || input.name);
  const existing = mockEndpoints.find((e) => e.id === id);
  const kind = input.kind ?? 'openai';
  const modelId = input.model_id?.trim() || null;
  const model = kind === 'openai' && modelId ? `external:${id}/${modelId}` : null;
  const next: ExternalEndpointView = {
    id,
    name: input.name.trim(),
    kind,
    base_url: input.base_url.trim().replace(/\/+$/, ''),
    model_id: modelId,
    enabled: input.enabled ?? existing?.enabled ?? true,
    health_check_path: input.health_check_path?.trim() || null,
    has_api_key:
      input.api_key === undefined || input.api_key === null
        ? Boolean(existing?.has_api_key)
        : input.api_key.trim().length > 0,
    model,
  };
  mockEndpoints = existing
    ? mockEndpoints.map((e) => (e.id === id ? next : e))
    : [...mockEndpoints, next];
  return mockEndpoints;
}

export async function listExternalEndpoints(): Promise<ExternalEndpointView[]> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return [...mockEndpoints];
  }
  return invoke<ExternalEndpointView[]>('list_external_endpoints');
}

export async function upsertExternalEndpoint(
  input: ExternalEndpointInput
): Promise<ExternalEndpointView[]> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return upsertMock(input);
  }
  return invoke<ExternalEndpointView[]>('upsert_external_endpoint', { input });
}

export async function deleteExternalEndpoint(id: string): Promise<ExternalEndpointView[]> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    mockEndpoints = mockEndpoints.filter((e) => e.id !== id);
    return [...mockEndpoints];
  }
  return invoke<ExternalEndpointView[]>('delete_external_endpoint', { id });
}

export async function checkExternalEndpoint(id: string): Promise<ExternalEndpointHealth> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return { ok: true, status: 200, message: 'HTTP 200' };
  }
  return invoke<ExternalEndpointHealth>('check_external_endpoint', { id });
}
