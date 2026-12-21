import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiKeysSection } from './ApiKeysSection';
import { translations } from '../../i18n/translations';
import type { ApiKeysStatus, AppConfig, RotatedApiKey } from '../../types/api';

const api = vi.hoisted(() => ({
  getApiKeysStatus: vi.fn<() => Promise<ApiKeysStatus>>(),
  rotateRouterApiKey: vi.fn<() => Promise<RotatedApiKey>>(),
  rotateServiceApiKey: vi.fn<(service: string) => Promise<RotatedApiKey>>(),
  revokeServiceApiKey: vi.fn<(service: string) => Promise<ApiKeysStatus>>(),
  setServiceApiKeysEnabled: vi.fn<(enabled: boolean) => Promise<ApiKeysStatus>>(),
}));

vi.mock('../../api/apiKeys', () => api);

const baseStatus = (overrides: Partial<ApiKeysStatus> = {}): ApiKeysStatus => ({
  backend: 'file',
  keyring_available: false,
  service_keys_enabled: true,
  legacy: {
    configured: true,
    masked: 'sk-col…4321',
    fingerprint: 'abcdef123456',
    created_at: 1700000000,
    last_used_at: null,
  },
  services: {
    qwen_vl: {
      configured: false,
      masked: null,
      fingerprint: null,
      created_at: null,
      last_used_at: null,
    },
    flux: {
      configured: true,
      masked: 'sk-col…9876',
      fingerprint: '123456abcdef',
      created_at: 1700000001,
      last_used_at: 1700000002,
    },
    tts_tr: {
      configured: false,
      masked: null,
      fingerprint: null,
      created_at: null,
      last_used_at: null,
    },
  },
  ...overrides,
});

const baseConfig: AppConfig = {
  api_port: 8765,
  api_key: 'sk-router-key-1234',
  auto_wake: true,
  close_to_tray: true,
  hf_token: null,
  use_drive_cache: false,
  drive_cache_path: '/content/drive/MyDrive/cache',
  daily_cu_limit: null,
  session_cu_limit: null,
  language: 'en',
  tutorial_completed: true,
  tutorial_sha: null,
  completed_tour_sections: [],
  mcp_enabled: true,
  mcp_port: 8766,
  mcp_require_approval: false,
  service_api_keys: { enabled: true },
  services: {
    qwen_vl: {
      selected_model_id: 'm',
      gpu: 'T4',
      high_mem: false,
      idle_timeout_minutes: 15,
      local_port: 18001,
    },
    flux: {
      selected_model_id: 'm',
      gpu: 'T4',
      high_mem: false,
      idle_timeout_minutes: 15,
      local_port: 18002,
    },
    tts_tr: {
      selected_model_id: 'm',
      gpu: 'T4',
      high_mem: false,
      idle_timeout_minutes: 15,
      local_port: 18003,
    },
    blender: {
      selected_model_id: 'm',
      gpu: 'T4',
      high_mem: false,
      idle_timeout_minutes: 15,
      local_port: 18004,
    },
  },
  custom_models: [],
};

describe('ApiKeysSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.getApiKeysStatus.mockResolvedValue(baseStatus());
  });

  it('shows masked keys, backend notice and rotates the router key once', async () => {
    const user = userEvent.setup();
    const onRouterKeyRotated = vi.fn();
    const setDraft = vi.fn();
    const rotated: RotatedApiKey = {
      key: 'sk-router-key-new-9999',
      service: null,
      info: {
        configured: true,
        masked: 'sk-rou…9999',
        fingerprint: '999999999999',
        created_at: 1700000010,
        last_used_at: null,
      },
    };
    api.rotateRouterApiKey.mockResolvedValue(rotated);
    api.getApiKeysStatus
      .mockResolvedValueOnce(baseStatus())
      .mockResolvedValue(baseStatus({ legacy: rotated.info }));

    render(
      <ApiKeysSection
        draft={baseConfig}
        setDraft={setDraft}
        t={translations.en}
        onRouterKeyRotated={onRouterKeyRotated}
      />
    );

    await waitFor(() => expect(screen.getByTestId('api-keys-legacy-row')).toHaveTextContent('sk-col…4321'));
    expect(screen.getByTestId('api-keys-backend')).toHaveTextContent(
      translations.en.settings.apiKeys.backendFile
    );
    expect(screen.getByTestId('api-keys-service-flux')).toHaveTextContent('sk-col…9876');

    await user.click(screen.getByTestId('api-keys-rotate-router'));
    await waitFor(() => expect(api.rotateRouterApiKey).toHaveBeenCalledTimes(1));
    expect((screen.getByTestId('api-keys-fresh-input') as HTMLInputElement).value).toBe(
      'sk-router-key-new-9999'
    );
    expect(onRouterKeyRotated).toHaveBeenCalledWith('sk-router-key-new-9999');
    expect(setDraft).toHaveBeenCalled();

    // Revoking a service calls the API and clears its row.
    api.revokeServiceApiKey.mockResolvedValue(
      baseStatus({
        services: {
          ...baseStatus().services,
          flux: {
            configured: false,
            masked: null,
            fingerprint: null,
            created_at: null,
            last_used_at: null,
          },
        },
      })
    );
    await user.click(screen.getByTestId('api-keys-revoke-flux'));
    await waitFor(() => expect(api.revokeServiceApiKey).toHaveBeenCalledWith('flux'));
    expect(screen.getByTestId('api-keys-service-flux')).toHaveTextContent(
      translations.en.settings.apiKeys.noKey
    );
  });

  it('toggles per-service key acceptance through the dedicated IPC', async () => {
    const user = userEvent.setup();
    const setDraft = vi.fn();
    api.setServiceApiKeysEnabled.mockResolvedValue(baseStatus({ service_keys_enabled: false }));

    render(
      <ApiKeysSection draft={baseConfig} setDraft={setDraft} t={translations.en} />
    );

    await waitFor(() =>
      expect(screen.getByTestId('api-keys-enabled-toggle')).toHaveAttribute('aria-checked', 'true')
    );
    await user.click(screen.getByTestId('api-keys-enabled-toggle'));
    await waitFor(() => expect(api.setServiceApiKeysEnabled).toHaveBeenCalledWith(false));
    expect(setDraft).toHaveBeenCalled();
    expect(screen.getByTestId('api-keys-enabled-toggle')).toHaveAttribute('aria-checked', 'false');
  });
});
