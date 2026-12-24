import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FilesPage } from './FilesPage';
import { translations } from '../i18n/translations';
import type { AppConfig, LedgerJob, ServiceRuntimeState } from '../types/api';

const filesApi = vi.hoisted(() => ({
  listLocalFiles: vi.fn(),
  listDriveFiles: vi.fn(),
  listVmFiles: vi.fn(),
  startFileTransfer: vi.fn(),
  cancelFileTransfer: vi.fn(),
}));
const insightsApi = vi.hoisted(() => ({
  listJobsLedger: vi.fn(),
  retryJob: vi.fn(),
}));

vi.mock('../api/files', () => filesApi);
vi.mock('../api/insights', () => insightsApi);

const services: Record<string, ServiceRuntimeState> = {
  qwen_vl: { service: 'qwen_vl', status: 'running', session_name: 's' } as ServiceRuntimeState,
  flux: { service: 'flux', status: 'sleeping', session_name: 's' } as ServiceRuntimeState,
  tts_tr: { service: 'tts_tr', status: 'sleeping', session_name: 's' } as ServiceRuntimeState,
  blender: { service: 'blender', status: 'sleeping', session_name: 's' } as ServiceRuntimeState,
};

const config = {
  file_targets: {
    inputs: 'workspace/inputs',
    models: 'workspace/models',
    outputs: 'outputs',
    drive_folder: 'colab-dashboard',
  },
} as AppConfig;

const transferJob = (id: string, status: LedgerJob['status']): LedgerJob => ({
  id,
  kind: 'transfer',
  status,
  service: 'qwen_vl',
  request: {
    direction: status === 'running' ? 'upload' : 'download',
    source_kind: 'local',
    source_path: '/tmp/model.bin',
    target_kind: status === 'running' ? 'vm' : 'local',
    target_path: 'inputs/model.bin',
  },
  effective_params: {},
  stage: status === 'running' ? 'uploading' : 'failed',
  progress: status === 'running' ? 0.4 : null,
  error: status === 'failed' ? 'Worker unreachable' : null,
  created_at: new Date().toISOString(),
  updated_at: new Date().toISOString(),
  retry_of: null,
  request_key: null,
  events: [],
});

describe('FilesPage', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    filesApi.listLocalFiles.mockResolvedValue({
      entries: [
        { name: 'model.bin', path: '/tmp/model.bin', size: 1024, mtime: null, kind: 'file' },
        { name: 'sub', path: '/tmp/sub', size: null, mtime: null, kind: 'dir' },
      ],
      truncated: false,
    });
    filesApi.startFileTransfer.mockResolvedValue(transferJob('new', 'running'));
    filesApi.cancelFileTransfer.mockResolvedValue(null);
    insightsApi.listJobsLedger.mockResolvedValue([]);
    insightsApi.retryJob.mockResolvedValue(transferJob('retry', 'running'));
  });

  it('lists local files and uploads a selected file to the configured VM target', async () => {
    const user = userEvent.setup();
    render(<FilesPage config={config} services={services} t={translations.en} />);

    await user.type(screen.getByLabelText(translations.en.files.localPath), '/tmp');
    await user.click(screen.getByTestId('files-load'));
    await waitFor(() => expect(screen.getByTestId('files-entry-model.bin')).toBeInTheDocument());
    expect(screen.getByTestId('files-entry-sub')).toBeInTheDocument();

    await user.click(screen.getByLabelText('model.bin'));
    await user.click(screen.getByTestId('files-transfer-selected'));

    await waitFor(() => expect(filesApi.startFileTransfer).toHaveBeenCalledTimes(1));
    expect(filesApi.startFileTransfer).toHaveBeenCalledWith(
      expect.objectContaining({
        direction: 'upload',
        source_kind: 'local',
        source_path: '/tmp/model.bin',
        target_kind: 'vm',
        target_path: 'inputs/model.bin',
        service: 'qwen_vl',
        root: 'workspace',
      })
    );
  });

  it('shows the transfer queue, retries failed transfers and cancels running ones', async () => {
    const user = userEvent.setup();
    insightsApi.listJobsLedger.mockResolvedValue([
      transferJob('failed-1', 'failed'),
      transferJob('run-1', 'running'),
    ]);
    render(<FilesPage config={config} services={services} t={translations.en} />);

    await waitFor(() => expect(screen.getByTestId('files-queue-row-failed-1')).toBeInTheDocument());
    expect(screen.getByTestId('files-queue-row-failed-1')).toHaveTextContent('Worker unreachable');

    await user.click(screen.getByTestId('files-retry-failed-1'));
    await waitFor(() => expect(insightsApi.retryJob).toHaveBeenCalledWith('failed-1'));

    await user.click(screen.getByTestId('files-cancel-run-1'));
    await waitFor(() => expect(filesApi.cancelFileTransfer).toHaveBeenCalledWith('run-1'));
  });

  it('downloads a VM file to a Drive folder', async () => {
    const user = userEvent.setup();
    filesApi.listVmFiles.mockResolvedValue({
      entries: [
        { name: 'output.png', path: 'output.png', size: 500, mtime: null, kind: 'file' },
      ],
      truncated: false,
    });
    render(<FilesPage config={config} services={services} t={translations.en} />);

    await user.click(screen.getByTestId('files-source-vm'));
    await user.click(screen.getByTestId('files-load'));
    await waitFor(() => expect(screen.getByTestId('files-entry-output.png')).toBeInTheDocument());

    await user.click(screen.getByTestId('files-target-drive'));
    await user.click(screen.getByLabelText('output.png'));
    await user.click(screen.getByTestId('files-transfer-selected'));

    await waitFor(() => expect(filesApi.startFileTransfer).toHaveBeenCalledTimes(1));
    expect(filesApi.startFileTransfer).toHaveBeenCalledWith(
      expect.objectContaining({
        direction: 'download',
        source_kind: 'vm',
        source_path: 'output.png',
        target_kind: 'drive',
        target_path: 'colab-dashboard',
        service: 'qwen_vl',
        root: 'workspace',
        name: 'output.png',
      })
    );
  });

  it('navigates into folders and offers a quick save-to-Drive action for VM files', async () => {
    const user = userEvent.setup();
    filesApi.listLocalFiles.mockResolvedValue({
      entries: [{ name: 'sub', path: '/tmp/sub', size: null, mtime: null, kind: 'dir' }],
      truncated: false,
    });
    filesApi.listVmFiles.mockResolvedValue({
      entries: [{ name: 'out.png', path: 'output.png', size: 10, mtime: null, kind: 'file' }],
      truncated: false,
    });
    render(<FilesPage config={config} services={services} t={translations.en} />);

    await user.type(screen.getByLabelText(translations.en.files.localPath), '/tmp');
    await user.click(screen.getByTestId('files-load'));
    await waitFor(() => expect(screen.getByTestId('files-open-sub')).toBeInTheDocument());
    await user.click(screen.getByTestId('files-open-sub'));
    await waitFor(() => expect(filesApi.listLocalFiles).toHaveBeenLastCalledWith('/tmp/sub'));

    await user.click(screen.getByTestId('files-source-vm'));
    await user.click(screen.getByTestId('files-load'));
    await waitFor(() => expect(screen.getByTestId('files-save-drive-out.png')).toBeInTheDocument());
    await user.click(screen.getByTestId('files-save-drive-out.png'));
    await waitFor(() => expect(filesApi.startFileTransfer).toHaveBeenCalledTimes(1));
    expect(filesApi.startFileTransfer).toHaveBeenCalledWith(
      expect.objectContaining({
        direction: 'download',
        source_kind: 'vm',
        source_path: 'output.png',
        target_kind: 'drive',
        target_path: 'colab-dashboard',
        service: 'qwen_vl',
      })
    );
  });
})
