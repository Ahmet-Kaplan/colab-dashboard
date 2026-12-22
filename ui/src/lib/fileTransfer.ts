import type { AppConfig, FileEntryDto, TransferRequest } from '../types/api';

export type SourceKind = 'local' | 'drive' | 'vm';
export type TargetKind = 'vm' | 'local' | 'drive';
export type TargetPreset = 'inputs' | 'models' | 'outputs' | 'custom';

export function formatFileSize(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

export function basename(path: string): string {
  const trimmed = path.replace(/\/+$/, '');
  const idx = trimmed.lastIndexOf('/');
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

export function targetPresetDir(config: AppConfig, preset: TargetPreset): string {
  const targets = config.file_targets;
  switch (preset) {
    case 'inputs':
      return targets?.inputs ?? 'workspace/inputs';
    case 'models':
      return targets?.models ?? 'workspace/models';
    case 'outputs':
      return targets?.outputs ?? 'outputs';
    default:
      return targets?.inputs ?? 'workspace/inputs';
  }
}

/** Splits a configured destination directory into the worker root and relative directory. */
export function splitVmTarget(dir: string, fileName: string): { root: string; path: string } {
  const clean = dir.trim().replace(/^\/+|\/+$/g, '');
  if (!clean) return { root: 'workspace', path: fileName };
  if (clean === 'outputs') return { root: 'outputs', path: fileName };
  if (clean.startsWith('outputs/')) {
    return { root: 'outputs', path: `${clean.slice('outputs/'.length)}/${fileName}` };
  }
  if (clean === 'workspace') return { root: 'workspace', path: fileName };
  if (clean.startsWith('workspace/')) {
    return { root: 'workspace', path: `${clean.slice('workspace/'.length)}/${fileName}` };
  }
  return { root: 'workspace', path: `${clean}/${fileName}` };
}

export interface TransferTargets {
  targetKind: TargetKind;
  targetService: string;
  targetDir: string;
  localDir: string;
  driveFolder: string;
}

export function buildTransferRequest(
  entry: FileEntryDto,
  sourceKind: SourceKind,
  sourceService: string,
  sourceRoot: string,
  targets: TransferTargets
): TransferRequest | string {
  if (entry.kind !== 'file') return 'Only files can be transferred.';
  const { targetKind } = targets;
  if (sourceKind === 'local') {
    if (targetKind !== 'vm') return 'Local files can only be uploaded to a VM.';
    const { root, path } = splitVmTarget(targets.targetDir, entry.name);
    return {
      direction: 'upload',
      source_kind: 'local',
      source_path: entry.path,
      target_kind: 'vm',
      target_path: path,
      service: targets.targetService,
      root,
    };
  }
  if (sourceKind === 'drive') {
    if (targetKind === 'drive') return 'Pick a VM or local destination.';
    if (targetKind === 'vm') {
      const { root, path } = splitVmTarget(targets.targetDir, entry.name);
      return {
        direction: 'upload',
        source_kind: 'drive',
        source_path: entry.path,
        target_kind: 'vm',
        target_path: path,
        service: targets.targetService,
        root,
      };
    }
    return {
      direction: 'download',
      source_kind: 'drive',
      source_path: entry.path,
      target_kind: 'local',
      target_path: targets.localDir,
    };
  }
  // sourceKind === 'vm'
  if (targetKind === 'vm') return 'VM files can be downloaded to local or Drive.';
  if (targetKind === 'local') {
    return {
      direction: 'download',
      source_kind: 'vm',
      source_path: entry.path,
      target_kind: 'local',
      target_path: targets.localDir,
      service: sourceService,
      root: sourceRoot,
    };
  }
  return {
    direction: 'download',
    source_kind: 'vm',
    source_path: entry.path,
    target_kind: 'drive',
    target_path: targets.driveFolder,
    service: sourceService,
    root: sourceRoot,
    name: entry.name,
  };
}

export function supportsTarget(sourceKind: SourceKind, targetKind: TargetKind): boolean {
  if (sourceKind === 'local') return targetKind === 'vm';
  if (sourceKind === 'drive') return targetKind === 'vm' || targetKind === 'local';
  return targetKind === 'local' || targetKind === 'drive';
}
