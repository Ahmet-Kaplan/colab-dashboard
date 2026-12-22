import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ExternalEndpointsSection } from './ExternalEndpointsSection';
import { translations } from '../../i18n/translations';
import type { ExternalEndpointView } from '../../types/api';

const api = vi.hoisted(() => ({
  listExternalEndpoints: vi.fn<() => Promise<ExternalEndpointView[]>>(),
  upsertExternalEndpoint: vi.fn(),
  deleteExternalEndpoint: vi.fn(),
  checkExternalEndpoint: vi.fn(),
}));

vi.mock('../../api/externalEndpoints', () => api);

const endpoint: ExternalEndpointView = {
  id: 'local-vllm',
  name: 'Local vLLM',
  kind: 'openai',
  base_url: 'http://127.0.0.1:8000/v1',
  model_id: 'llama-3',
  enabled: true,
  health_check_path: null,
  has_api_key: true,
  model: 'external:local-vllm/llama-3',
};

describe('ExternalEndpointsSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.listExternalEndpoints.mockResolvedValue([endpoint]);
    api.checkExternalEndpoint.mockResolvedValue({ ok: true, status: 200, message: 'HTTP 200' });
    api.deleteExternalEndpoint.mockResolvedValue([]);
  });

  it('lists endpoints, checks status and deletes a source', async () => {
    const user = userEvent.setup();
    render(<ExternalEndpointsSection t={translations.en} />);

    await waitFor(() =>
      expect(screen.getByTestId('external-endpoint-local-vllm')).toHaveTextContent('Local vLLM')
    );
    expect(screen.getByTestId('external-endpoint-local-vllm')).toHaveTextContent(
      'external:local-vllm/llama-3'
    );

    await user.click(screen.getByTestId('external-endpoint-check-local-vllm'));
    await waitFor(() =>
      expect(screen.getByTestId('external-endpoint-health-local-vllm')).toHaveTextContent('HTTP 200')
    );

    await user.click(screen.getByTestId('external-endpoint-delete-local-vllm'));
    await waitFor(() => expect(api.deleteExternalEndpoint).toHaveBeenCalledWith('local-vllm'));
    expect(screen.getByTestId('external-endpoint-empty')).toBeInTheDocument();
  });

  it('adds an OpenAI-compatible endpoint through the form', async () => {
    const user = userEvent.setup();
    const created: ExternalEndpointView = {
      id: 'home-server',
      name: 'Home server',
      kind: 'openai',
      base_url: 'http://192.168.1.5:8000/v1',
      model_id: 'qwen',
      enabled: true,
      health_check_path: null,
      has_api_key: true,
      model: 'external:home-server/qwen',
    };
    api.upsertExternalEndpoint.mockResolvedValue([endpoint, created]);
    render(<ExternalEndpointsSection t={translations.en} />);

    await waitFor(() => expect(api.listExternalEndpoints).toHaveBeenCalled());
    await user.click(screen.getByTestId('external-endpoint-add'));
    await user.type(screen.getByLabelText(translations.en.settings.externalEndpoints.name), 'Home server');
    await user.type(
      screen.getByLabelText(translations.en.settings.externalEndpoints.baseUrl),
      'http://192.168.1.5:8000/v1'
    );
    await user.type(
      screen.getByLabelText(translations.en.settings.externalEndpoints.modelId),
      'qwen'
    );
    await user.type(
      screen.getByLabelText(translations.en.settings.externalEndpoints.apiKey),
      'demo-external-key'
    );
    await user.click(screen.getByTestId('external-endpoint-save'));

    await waitFor(() =>
      expect(api.upsertExternalEndpoint).toHaveBeenCalledWith(
        expect.objectContaining({
          id: null,
          name: 'Home server',
          kind: 'openai',
          base_url: 'http://192.168.1.5:8000/v1',
          model_id: 'qwen',
          api_key: 'demo-external-key',
        })
      )
    );
    expect(screen.getByTestId('external-endpoint-home-server')).toBeInTheDocument();
  });
});
