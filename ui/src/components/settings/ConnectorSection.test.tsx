import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ConnectorSection } from './ConnectorSection';
import { translations } from '../../i18n/translations';
import type { AppConfig, ConnectorStatus } from '../../types/api';

const api = vi.hoisted(() => ({
  getConnectorStatus: vi.fn(),
  exportConnectorNotebook: vi.fn(),
  setConnectorIdToken: vi.fn(),
  verifyConnectorConnection: vi.fn(),
}));
vi.mock('../../api/connector', () => api);

const status: ConnectorStatus = {
  backend: 'connector',
  runtime_url: 'https://runtime.example',
  notebook_url: 'https://colab.example/notebook',
  client_id: 'client-123',
  account_sub: 'sub-1',
  jwks_url: null,
  connector_sha256: 'abcdef1234567890abcdef1234567890',
  token_configured: true,
};

const config: AppConfig = {
  api_port: 8765,
  api_key: null,
  auto_wake: true,
  close_to_tray: true,
  hf_token: null,
  use_drive_cache: false,
  drive_cache_path: '/content/drive/cache',
  daily_cu_limit: null,
  session_cu_limit: null,
  language: 'en',
  tutorial_completed: true,
  tutorial_sha: null,
  completed_tour_sections: [],
  mcp_enabled: true,
  mcp_port: 8766,
  mcp_require_approval: false,
  services: {} as AppConfig['services'],
  custom_models: [],
  backend: 'connector',
  connector_runtime_url: 'https://runtime.example',
  connector_notebook_url: 'https://colab.example/notebook',
  connector_client_id: 'client-123',
  connector_account_sub: 'sub-1',
};

describe('ConnectorSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.getConnectorStatus.mockResolvedValue(status);
    api.exportConnectorNotebook.mockResolvedValue({
      path: '/cfg/connector/colab_connector.ipynb',
      sha256: 'abc',
      connector_sha256: 'abcdef',
    });
    api.setConnectorIdToken.mockResolvedValue(status);
    api.verifyConnectorConnection.mockResolvedValue({
      ok: true,
      connector_sha256: status.connector_sha256,
      sessions: [{ name: 'colabdash-qwen_vl' }],
    });
  });

  it('exports the notebook, stores a token and verifies the connection', async () => {
    const user = userEvent.setup();
    const setDraft = vi.fn();
    render(<ConnectorSection draft={config} setDraft={setDraft} t={translations.en} />);

    await waitFor(() => expect(screen.getByTestId('connector-section')).toHaveTextContent('connector_sha256'));

    await user.click(screen.getByTestId('connector-export-notebook'));
    await waitFor(() => expect(api.exportConnectorNotebook).toHaveBeenCalled());
    expect(screen.getByTestId('connector-exported')).toHaveTextContent('colab_connector.ipynb');

    await user.type(
      screen.getByLabelText(translations.en.connector.tokenLabel),
      'demo-token-value'
    );
    await user.click(screen.getByTestId('connector-token-save'));
    await waitFor(() => expect(api.setConnectorIdToken).toHaveBeenCalledWith('demo-token-value'));

    await user.click(screen.getByTestId('connector-verify'));
    await waitFor(() => expect(api.verifyConnectorConnection).toHaveBeenCalled());
    expect(screen.getByTestId('connector-verified')).toHaveTextContent('1 session');
  });

  it('switches the backend setting in the draft config', async () => {
    const user = userEvent.setup();
    const setDraft = vi.fn();
    render(
      <ConnectorSection
        draft={{ ...config, backend: 'cli' }}
        setDraft={setDraft}
        t={translations.en}
      />
    );
    const select = screen.getByLabelText(translations.en.connector.backend);
    await user.selectOptions(select, 'connector');
    expect(setDraft).toHaveBeenCalled();
  });
});
