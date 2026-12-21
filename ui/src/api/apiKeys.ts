import type { ApiKeyInfo, ApiKeysStatus, RotatedApiKey } from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay } from './mock';

/** API key management (CDX-3). Browser previews use an in-memory mock store. */

const SERVICES = ['qwen_vl', 'flux', 'tts_tr'] as const;

function mask(value: string): string {
  if (value.length <= 10) return '…';
  return `${value.slice(0, 6)}…${value.slice(-4)}`;
}

function mockInfo(value: string | null, createdAt: number | null): ApiKeyInfo {
  return value
    ? {
        configured: true,
        masked: mask(value),
        fingerprint: '000000000000',
        created_at: createdAt,
        last_used_at: null,
      }
    : { configured: false, masked: null, fingerprint: null, created_at: null, last_used_at: null };
}

let mockEnabled = true;
let mockLegacy: string | null = 'demo-router-key-value';
const mockServices: Record<string, string | null> = {
  qwen_vl: null,
  flux: null,
  tts_tr: null,
};

function mockStatus(): ApiKeysStatus {
  const services: Record<string, ApiKeyInfo> = {};
  for (const svc of SERVICES) services[svc] = mockInfo(mockServices[svc] ?? null, Date.now() / 1000);
  return {
    backend: 'file',
    keyring_available: false,
    service_keys_enabled: mockEnabled,
    legacy: mockInfo(mockLegacy, Date.now() / 1000),
    services,
  };
}

function mockRotate(service: string | null): RotatedApiKey {
  const random = Math.random().toString(16).slice(2).padEnd(24, '0');
  const key = service
    ? `demo-${service.replace('_', '-')}-key-${random}`
    : `demo-router-key-${random}`;
  if (service) mockServices[service] = key;
  else mockLegacy = key;
  return {
    key,
    service,
    info: mockInfo(key, Date.now() / 1000),
  };
}

export async function getApiKeysStatus(): Promise<ApiKeysStatus> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return mockStatus();
  }
  return invoke<ApiKeysStatus>('get_api_keys_status');
}

export async function rotateRouterApiKey(): Promise<RotatedApiKey> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return mockRotate(null);
  }
  return invoke<RotatedApiKey>('rotate_router_api_key');
}

export async function rotateServiceApiKey(service: string): Promise<RotatedApiKey> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return mockRotate(service);
  }
  return invoke<RotatedApiKey>('rotate_service_api_key', { service });
}

export async function revokeServiceApiKey(service: string): Promise<ApiKeysStatus> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    mockServices[service] = null;
    return mockStatus();
  }
  return invoke<ApiKeysStatus>('revoke_service_api_key', { service });
}

export async function setServiceApiKeysEnabled(enabled: boolean): Promise<ApiKeysStatus> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    mockEnabled = enabled;
    return mockStatus();
  }
  return invoke<ApiKeysStatus>('set_service_api_keys_enabled', { enabled });
}
