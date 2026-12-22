import type { FileListDto, LedgerJob, TransferRequest } from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockDelay } from './mock';

/** File center IPC (CDX-2): listing local/Drive/VM files and starting/cancelling transfers. */

const mockLocal: FileListDto = {
  entries: [
    { name: 'dataset.csv', path: '/tmp/dataset.csv', size: 20480, mtime: null, kind: 'file' },
    { name: 'model.bin', path: '/tmp/model.bin', size: 1_048_576, mtime: null, kind: 'file' },
  ],
  truncated: false,
};

const mockVm: FileListDto = {
  entries: [
    { name: 'output.png', path: 'output.png', size: 55_000, mtime: null, kind: 'file' },
  ],
  truncated: false,
};

const mockDrive: FileListDto = {
  entries: [
    {
      name: 'weights.safetensors',
      path: 'models/weights.safetensors',
      size: 2_000_000,
      mtime: null,
      kind: 'file',
    },
  ],
  truncated: false,
};

export async function listLocalFiles(dir: string): Promise<FileListDto> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    return dir.trim() ? mockLocal : { entries: [], truncated: false };
  }
  return invoke<FileListDto>('list_local_files', { dir });
}

export async function listDriveFiles(path: string): Promise<FileListDto> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    return path.trim() ? mockDrive : { entries: [], truncated: false };
  }
  return invoke<FileListDto>('list_drive_files', { path });
}

export async function listVmFiles(
  service: string,
  root: string,
  prefix: string
): Promise<FileListDto> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    return service ? mockVm : { entries: [], truncated: false };
  }
  return invoke<FileListDto>('list_vm_files', { service, root, prefix });
}

export async function startFileTransfer(request: TransferRequest): Promise<LedgerJob> {
  if (!isTauriEnv()) {
    await mockDelay(60);
    const now = new Date().toISOString();
    return {
      id: `mock-transfer-${Date.now()}`,
      kind: 'transfer',
      status: 'succeeded',
      service: request.service ?? null,
      request,
      effective_params: {},
      stage: 'finished',
      progress: 1,
      error: null,
      created_at: now,
      updated_at: now,
      retry_of: null,
      request_key: null,
      events: [{ seq: 1, ts: now, stage: 'finished', message: 'Transfer finished.' }],
    };
  }
  return invoke<LedgerJob>('start_file_transfer', { request });
}

export async function cancelFileTransfer(jobId: string): Promise<LedgerJob | null> {
  if (!isTauriEnv()) {
    await mockDelay(30);
    return null;
  }
  return invoke<LedgerJob | null>('cancel_file_transfer', { jobId });
}
