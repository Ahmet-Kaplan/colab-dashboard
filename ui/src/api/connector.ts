import type {
  ConnectorNotebookInfo,
  ConnectorStatus,
  ConnectorVerification,
} from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay } from './mock';

let mockToken = false;

function mockStatus(): ConnectorStatus {
  return {
    backend: 'cli',
    runtime_url: null,
    notebook_url: null,
    client_id: null,
    account_sub: null,
    jwks_url: null,
    connector_sha256: '0'.repeat(64),
    token_configured: mockToken,
  };
}

export async function getConnectorStatus(): Promise<ConnectorStatus> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return mockStatus();
  }
  return invoke<ConnectorStatus>('get_connector_status');
}

export async function exportConnectorNotebook(): Promise<ConnectorNotebookInfo> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return {
      path: '/tmp/colab-dashboard/connector/colab_connector.ipynb',
      sha256: '0'.repeat(64),
      connector_sha256: '0'.repeat(64),
    };
  }
  return invoke<ConnectorNotebookInfo>('export_connector_notebook');
}

export async function setConnectorIdToken(token: string): Promise<ConnectorStatus> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    mockToken = token.trim().length > 0;
    return mockStatus();
  }
  return invoke<ConnectorStatus>('set_connector_id_token', { token });
}

export async function verifyConnectorConnection(): Promise<ConnectorVerification> {
  if (!isTauriEnv()) {
    await mockDelay(5);
    return { ok: true, connector_sha256: '0'.repeat(64), sessions: [] };
  }
  return invoke<ConnectorVerification>('verify_connector_connection');
}
