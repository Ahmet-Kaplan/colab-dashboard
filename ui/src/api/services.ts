import type {
  AppConfig,
  ColabSetupStatus,
  DashboardState,
  DriveBrowseResult,
  DriveCacheInventory,
  DriveCacheSummary,
  DriveConnectionState,
  GpuType,
  LogEntry,
  ModelEntry,
  ModelInspectionResult,
  ServiceId,
  ServiceRuntimeState,
} from '../types/api';
import { SERVICE_IDS } from '../types/api';
import { invoke, isTauriEnv } from './client';
import { applyConfigPatch, type ConfigPatch } from './configPatch';
import { mockAttachMachine } from './machines';
import {
  activeMockServices,
  buildMockDashboard,
  buildMockDriveCacheScope,
  buildMockResources,
  defaultProgress,
  MOCK_CATALOG,
  mockDriveCacheRepos,
  mockState,
  pushMockLog,
  recalcMockUsage,
  removeMockDriveCacheRepo,
} from './mock';

export async function getDashboardState(): Promise<DashboardState> {
  if (!isTauriEnv()) return buildMockDashboard();
  return invoke<DashboardState>('get_dashboard_state');
}

export async function getConfig(): Promise<AppConfig> {
  if (!isTauriEnv()) return structuredClone(mockState.config);
  return invoke<AppConfig>('get_config');
}

function applyMockConfig(config: AppConfig): AppConfig {
  const prevUseDrive = mockState.config.use_drive_cache;
  mockState.config = structuredClone(config);
  mockState.drive.drive_cache_path = mockState.config.drive_cache_path;
  if (!mockState.config.use_drive_cache) {
    mockState.drive.drive_status = 'disabled';
    mockState.drive.drive_auth_url = null;
    mockState.drive.drive_error = null;
  } else if (
    !prevUseDrive ||
    mockState.drive.drive_status === 'disabled' ||
    mockState.drive.drive_status === 'error'
  ) {
    mockState.drive.drive_status = 'configured';
    mockState.drive.drive_auth_url = null;
    mockState.drive.drive_error = null;
  }
  pushMockLog(null, 'info', 'Configuration saved (mock).');
  return structuredClone(mockState.config);
}

/**
 * Replaces the whole backend config. Kept for compatibility: prefer {@link updateConfig}, which
 * cannot overwrite fields changed meanwhile by another writer.
 */
export async function saveConfig(config: AppConfig): Promise<AppConfig> {
  if (!isTauriEnv()) return applyMockConfig(config);
  return invoke<AppConfig>('save_config', { config });
}

/** Applies only the given fields to the latest backend config and returns the result. */
export async function updateConfig(patch: ConfigPatch): Promise<AppConfig> {
  if (!isTauriEnv()) return applyMockConfig(applyConfigPatch(mockState.config, patch));
  return invoke<AppConfig>('update_config', { patch });
}

export async function checkColabSetup(): Promise<ColabSetupStatus> {
  if (!isTauriEnv()) {
    return {
      cli_found: true,
      cli_path: '/usr/local/bin/colab',
      cli_version: 'google-colab-cli 0.8.0 (mock)',
      authenticated: true,
      error: null,
      accounts_count: mockState.accounts.length,
      use_drive_cache: mockState.config.use_drive_cache,
      drive_status: mockState.drive.drive_status,
      drive_cache_path: mockState.config.drive_cache_path,
      onboarding_dismissed: Boolean(mockState.config.onboarding_dismissed),
    };
  }
  return invoke<ColabSetupStatus>('check_colab_setup');
}

export async function connectDrive(): Promise<DriveConnectionState> {
  if (!isTauriEnv()) {
    if (!mockState.config.use_drive_cache) {
      mockState.config.use_drive_cache = true;
    }
    const active = activeMockServices();
    if (active.length === 0) {
      mockState.drive = {
        drive_status: 'configured',
        drive_auth_url: null,
        drive_error: null,
        drive_cache_path: mockState.config.drive_cache_path,
      };
      pushMockLog(null, 'info', 'Google Drive cache configured (mock).');
      return structuredClone(mockState.drive);
    }
    mockState.drive = {
      drive_status: 'auth_required',
      drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?mock_drive=1',
      drive_error: null,
      drive_cache_path: mockState.config.drive_cache_path,
    };
    pushMockLog(null, 'info', 'Google Drive authorization required (mock).');
    return structuredClone(mockState.drive);
  }
  return invoke<DriveConnectionState>('connect_drive');
}

export async function confirmDriveAuth(): Promise<DriveConnectionState> {
  if (!isTauriEnv()) {
    if (mockState.drive.drive_status !== 'auth_required') {
      throw new Error('No Google Drive authorization is currently pending.');
    }
    mockState.drive = {
      drive_status: 'mounted',
      drive_auth_url: null,
      drive_error: null,
      drive_cache_path: mockState.config.drive_cache_path,
    };
    pushMockLog(null, 'info', 'Google Drive mounted (mock).');
    return structuredClone(mockState.drive);
  }
  return invoke<DriveConnectionState>('confirm_drive_auth');
}

export async function cancelDesktopDriveAuth(): Promise<boolean> {
  return isTauriEnv() ? invoke<boolean>('cancel_desktop_drive_auth') : false;
}

export async function setupPersistentDrive(): Promise<DriveConnectionState> {
  if (!isTauriEnv()) {
    mockState.drive.drive_persistent_configured = true;
    return structuredClone(mockState.drive);
  }
  return invoke<DriveConnectionState>('setup_persistent_drive');
}

export async function clearPersistentDrive(): Promise<DriveConnectionState> {
  if (!isTauriEnv()) {
    mockState.drive.drive_persistent_configured = false;
    return structuredClone(mockState.drive);
  }
  return invoke<DriveConnectionState>('clear_persistent_drive');
}

export async function inspectDriveCache(): Promise<DriveCacheSummary> {
  if (!isTauriEnv()) {
    return {
      drive_cache_path: mockState.config.drive_cache_path,
      remote_subpath: mockState.config.drive_cache_path.replace(/^\/content\/drive\/MyDrive\//, ''),
      desktop_auth_configured: Boolean(mockState.drive.drive_persistent_configured),
      exists: Boolean(mockState.drive.drive_persistent_configured) && mockDriveCacheRepos.length > 0,
      total_bytes: mockState.drive.drive_persistent_configured
        ? mockDriveCacheRepos.reduce((sum, r) => sum + r.bytes, 0)
        : 0,
      file_count: mockState.drive.drive_persistent_configured
        ? mockDriveCacheRepos.reduce((sum, r) => sum + r.files.length, 0)
        : 0,
      drive_used_gb: mockState.drive.drive_persistent_configured ? 42.5 : null,
      drive_total_gb: mockState.drive.drive_persistent_configured ? 100.0 : null,
      entries: mockState.drive.drive_persistent_configured
        ? mockDriveCacheRepos.map((r) => ({
            name: r.slug,
            is_dir: true,
            size_bytes: r.bytes,
            mod_time: r.files[0]?.modified ?? null,
          }))
        : [],
    };
  }
  return invoke<DriveCacheSummary>('inspect_drive_cache');
}

export async function getDriveCacheInventory(): Promise<DriveCacheInventory> {
  if (!isTauriEnv()) {
    const configured = Boolean(mockState.drive.drive_persistent_configured);
    const repos = configured ? structuredClone(mockDriveCacheRepos) : [];
    const totalBytes = repos.reduce((sum, repo) => sum + repo.bytes, 0);
    const fileCount = repos.reduce((sum, repo) => sum + repo.files.length, 0);
    const cacheGb = totalBytes / 1024 ** 3;
    const baseUsedGb = 18.7;
    return {
      scope: buildMockDriveCacheScope(),
      summary: {
        drive_cache_path: mockState.config.drive_cache_path,
        remote_subpath: mockState.config.drive_cache_path.replace(
          /^\/content\/drive\/MyDrive\//,
          ''
        ),
        desktop_auth_configured: configured,
        exists: configured && repos.length > 0,
        total_bytes: totalBytes,
        file_count: fileCount,
        drive_used_gb: configured ? Number((baseUsedGb + cacheGb).toFixed(2)) : null,
        drive_total_gb: configured ? 100.0 : null,
        entries: repos.map((r) => ({
          name: r.slug,
          is_dir: true,
          size_bytes: r.bytes,
          mod_time: r.files[0]?.modified ?? null,
        })),
      },
      repos,
    };
  }
  return invoke<DriveCacheInventory>('drive_cache_inventory');
}

export async function trashDriveCacheRepo(slug: string, scope: string): Promise<void> {
  if (!isTauriEnv()) {
    const expectedScope = buildMockDriveCacheScope();
    if (scope !== expectedScope) {
      throw new Error('Drive cache scope changed; refresh and try again.');
    }
    const target = mockDriveCacheRepos.find((r) => r.slug === slug);
    if (!target) {
      throw new Error(`Cached repository '${slug}' was not found.`);
    }
    if (!target.removable) {
      throw new Error(`Cached repository '${slug}' cannot be moved to Trash.`);
    }
    removeMockDriveCacheRepo(slug);
    pushMockLog(null, 'info', `Moved cached repository ${target.repo_id} to Drive Trash (mock).`);
    return;
  }
  await invoke<void>('trash_drive_cache_repo', { slug, scope });
}

export async function startService(service: ServiceId): Promise<DashboardState> {
  if (!isTauriEnv()) {
    const cfg = mockState.config.services[service];
    mockState.services[service] = {
      ...mockState.services[service],
      status: 'starting',
      active_model_id: cfg.selected_model_id,
      session_name: `colabdash-${service}`,
      error_message: null,
      tunnel_connected: false,
      progress: {
        stage: 'provisioning_vm',
        stage_index: 1,
        stage_total: 8,
        percent: 12,
        detail: `Allocating ${cfg.gpu}`,
        last_log_line: `colab new -s colabdash-${service} --gpu ${cfg.gpu}`,
        updated_at: new Date().toISOString(),
      },
    };
    recalcMockUsage();
    if (mockState.config.use_drive_cache && mockState.drive.drive_status !== 'mounted') {
      mockState.drive = {
        drive_status: 'mounting',
        drive_auth_url: null,
        drive_error: null,
        drive_cache_path: mockState.config.drive_cache_path,
      };
    }
    pushMockLog(service, 'info', `Provisioning Colab ${cfg.gpu} session for ${cfg.selected_model_id}`);
    setTimeout(() => {
      if (mockState.services[service].status !== 'starting') return;
      if (mockState.config.use_drive_cache) {
        mockState.drive = {
          drive_status: 'mounted',
          drive_auth_url: null,
          drive_error: null,
          drive_cache_path: mockState.config.drive_cache_path,
        };
      }
      mockState.services[service].progress = {
        stage: 'downloading_model',
        stage_index: 5,
        stage_total: 8,
        percent: 62,
        detail: 'model-00002-of-00003.safetensors',
        last_log_line: 'Downloading weights: 62%',
        updated_at: new Date().toISOString(),
      };
      pushMockLog(service, 'info', 'Downloading weights: 62%');
    }, 700);
    setTimeout(() => {
      if (mockState.services[service].status !== 'starting') return;
      const now = new Date().toISOString();
      mockState.services[service] = {
        ...mockState.services[service],
        status: 'running',
        started_at: now,
        last_activity_at: now,
        tunnel_connected: true,
        resources: buildMockResources(cfg.gpu, cfg.high_mem),
        blender_meta:
          service === 'blender'
            ? {
                blender_version: cfg.selected_model_id.includes('4.5') ? '4.5.17' : '5.2.5',
                cycles_device: cfg.gpu === 'T4' ? 'CUDA' : 'OPTIX',
                drive_mounted: true,
                drive_sync_pending: false,
                drive_sync_state: 'synced',
                dirty_scene: false,
                busy: false,
                daemon_state: 'ready',
              }
            : null,
        progress: {
          stage: 'ready',
          stage_index: 8,
          stage_total: 8,
          percent: 100,
          detail: null,
          last_log_line: `Ready on 127.0.0.1:${cfg.local_port}`,
          updated_at: now,
        },
      };
      recalcMockUsage();
      pushMockLog(service, 'info', `Service ${service} ready on 127.0.0.1:${cfg.local_port}`);
    }, 1600);
    return buildMockDashboard();
  }
  return invoke<DashboardState>('start_service', { service });
}

/** Starts `service` on a machine that is already running instead of requesting a new VM. */
export async function startServiceOnMachine(
  service: ServiceId,
  machineId: string,
  modelId?: string | null
): Promise<DashboardState> {
  if (!isTauriEnv()) {
    const next = await startService(service);
    mockAttachMachine(machineId, service);
    return next;
  }
  return invoke<DashboardState>('start_service_on_machine', {
    service,
    machineId,
    modelId: modelId ?? null,
  });
}

/** Allows `gpu` as a fallback for the start in progress only; returns the GPUs approved so. */
export async function approveFallbackGpu(service: ServiceId, gpu: GpuType): Promise<GpuType[]> {
  if (!isTauriEnv()) {
    const list = (mockOnceRetryGpus[service] ??= []);
    if (!list.includes(gpu)) list.push(gpu);
    return [...list];
  }
  return invoke<GpuType[]>('approve_fallback_gpu', { service, gpu });
}

const mockOnceRetryGpus: Partial<Record<ServiceId, GpuType[]>> = {};

export async function startServiceWithOptions(
  service: ServiceId,
  options?: {
    modelId?: string | null;
    gpu?: GpuType | null;
    highMem?: boolean | null;
  }
): Promise<ServiceRuntimeState> {
  if (!isTauriEnv()) {
    const cfg = mockState.config.services[service];
    const targetModel = options?.modelId ?? cfg.selected_model_id;
    const targetGpu = options?.gpu ?? cfg.gpu;
    await startService(service);
    mockState.services[service] = {
      ...mockState.services[service],
      active_model_id: targetModel,
      progress: {
        ...mockState.services[service].progress!,
        detail: `Allocating ${targetGpu}`,
      },
    };
    return structuredClone(mockState.services[service]);
  }
  return invoke<ServiceRuntimeState>('start_service_with_options', {
    service,
    modelId: options?.modelId ?? null,
    gpu: options?.gpu ?? null,
    highMem: options?.highMem ?? null,
  });
}

export async function stopService(service: ServiceId): Promise<DashboardState> {
  if (!isTauriEnv()) {
    mockState.services[service] = {
      ...mockState.services[service],
      status: 'sleeping',
      active_model_id: null,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
      resources: null,
      progress: defaultProgress(),
    };
    recalcMockUsage();
    if (activeMockServices().length === 0) {
      mockState.drive = {
        drive_status: mockState.config.use_drive_cache ? 'configured' : 'disabled',
        drive_auth_url: null,
        drive_error: null,
        drive_cache_path: mockState.config.drive_cache_path,
      };
    }
    pushMockLog(service, 'warn', `Stopped Colab session colabdash-${service}`);
    return buildMockDashboard();
  }
  return invoke<DashboardState>('stop_service', { service });
}

export async function stopServices(services: ServiceId[]): Promise<DashboardState> {
  if (!isTauriEnv()) {
    for (const service of services) {
      if (!mockState.services[service]) continue;
      mockState.services[service] = {
        ...mockState.services[service],
        status: 'sleeping',
        active_model_id: null,
        started_at: null,
        last_activity_at: null,
        error_message: null,
        tunnel_connected: false,
        resources: null,
        blender_meta: null,
        progress: defaultProgress(),
      };
      pushMockLog(service, 'warn', `Stopped Colab session colabdash-${service}`);
    }
    recalcMockUsage();
    if (activeMockServices().length === 0) {
      mockState.drive = {
        drive_status: mockState.config.use_drive_cache ? 'configured' : 'disabled',
        drive_auth_url: null,
        drive_error: null,
        drive_cache_path: mockState.config.drive_cache_path,
      };
    }
    return buildMockDashboard();
  }
  return invoke<DashboardState>('stop_services', { services });
}

export async function killAllVms(): Promise<DashboardState> {
  if (!isTauriEnv()) {
    SERVICE_IDS.forEach((id) => {
      mockState.services[id].status = 'sleeping';
      mockState.services[id].active_model_id = null;
      mockState.services[id].started_at = null;
      mockState.services[id].last_activity_at = null;
      mockState.services[id].tunnel_connected = false;
      mockState.services[id].error_message = null;
      mockState.services[id].resources = null;
      mockState.services[id].blender_meta = null;
      mockState.services[id].progress = defaultProgress();
    });
    mockState.drive = {
      drive_status: mockState.config.use_drive_cache ? 'configured' : 'disabled',
      drive_auth_url: null,
      drive_error: null,
      drive_cache_path: mockState.config.drive_cache_path,
    };
    recalcMockUsage();
    pushMockLog(null, 'warn', 'Stopped all active Colab VMs.');
    return buildMockDashboard();
  }
  return invoke<DashboardState>('kill_all_vms');
}

export async function getLogs(service?: ServiceId | null, limit = 300): Promise<LogEntry[]> {
  if (!isTauriEnv()) {
    const filtered = service
      ? mockState.logs.filter((l) => l.service === service)
      : mockState.logs;
    return filtered.slice(-limit);
  }
  return invoke<LogEntry[]>('get_logs', { service: service ?? null, limit });
}

export async function clearLogs(service?: ServiceId | null): Promise<void> {
  if (!isTauriEnv()) {
    mockState.logs = service ? mockState.logs.filter((l) => l.service !== service) : [];
    return;
  }
  await invoke<void>('clear_logs', { service: service ?? null });
}

export async function addCustomModel(model: ModelEntry): Promise<ModelEntry[]> {
  if (!isTauriEnv()) {
    const normalized: ModelEntry = { ...model, is_custom: true };
    const idx = mockState.config.custom_models.findIndex((m) => m.id === normalized.id);
    if (idx >= 0) {
      mockState.config.custom_models[idx] = normalized;
    } else {
      mockState.config.custom_models.push(normalized);
    }
    pushMockLog(model.service, 'info', `Added custom model: ${model.hf_repo}`);
    return [...MOCK_CATALOG, ...mockState.config.custom_models];
  }
  return invoke<ModelEntry[]>('add_custom_model', { model });
}

export async function removeCustomModel(modelId: string): Promise<ModelEntry[]> {
  if (!isTauriEnv()) {
    mockState.config.custom_models = mockState.config.custom_models.filter((m) => m.id !== modelId);
    for (const sid of SERVICE_IDS) {
      if (mockState.config.services[sid]?.selected_model_id === modelId) {
        const fallback = MOCK_CATALOG.find((m) => m.service === sid);
        if (fallback) mockState.config.services[sid].selected_model_id = fallback.id;
      }
    }
    pushMockLog(null, 'info', `Removed custom model: ${modelId}`);
    return [...MOCK_CATALOG, ...mockState.config.custom_models];
  }
  return invoke<ModelEntry[]>('remove_custom_model', { modelId });
}

export async function inspectHfModel(
  service: ServiceId,
  repo: string
): Promise<ModelInspectionResult> {
  if (!isTauriEnv()) {
    const trimmed = repo.trim();
    const parts = trimmed.split('/');
    const validId =
      parts.length === 2 &&
      parts.every((p) => /^[A-Za-z0-9._-]+$/.test(p) && p !== '.' && p !== '..');
    if (!validId) {
      return {
        source: 'hugging_face',
        service,
        valid: false,
        normalized_ref: trimmed,
        drive_path: null,
        detected_format: null,
        suggested_name: trimmed || 'Custom Model',
        recommended_gpu: service === 'flux' ? 'A100' : service === 'tts_tr' ? 'T4' : 'L4',
        estimated_vram_gb: service === 'flux' ? 24 : service === 'tts_tr' ? 4 : 16,
        total_size_bytes: null,
        file_count: 0,
        supports_vision: false,
        requires_hf_token: false,
        rejection_code: 'invalid_hf_repo',
        rejection_reason: `\`${trimmed}\` is not a valid Hugging Face repository id.`,
        sample_files: [],
      };
    }
    const fmt =
      service === 'flux'
        ? 'diffusers_safetensors'
        : service === 'tts_tr'
          ? 'vits_safetensors'
          : 'transformers_safetensors';
    return {
      source: 'hugging_face',
      service,
      valid: true,
      normalized_ref: trimmed,
      drive_path: null,
      detected_format: fmt,
      suggested_name: parts[1],
      recommended_gpu: service === 'flux' ? 'A100' : service === 'tts_tr' ? 'T4' : 'L4',
      estimated_vram_gb: service === 'flux' ? 24 : service === 'tts_tr' ? 4 : 16,
      total_size_bytes: service === 'tts_tr' ? 180_000_000 : 12_000_000_000,
      file_count: 4,
      supports_vision: service === 'qwen_vl' && /vl|vision/i.test(trimmed),
      requires_hf_token: false,
      rejection_code: null,
      rejection_reason: null,
      sample_files:
        service === 'flux'
          ? ['model_index.json', 'transformer/diffusion_pytorch_model.safetensors']
          : ['config.json', 'model.safetensors'],
    };
  }
  return invoke<ModelInspectionResult>('inspect_hf_model', { service, repo });
}

export async function browseDriveModels(subpath?: string | null): Promise<DriveBrowseResult> {
  if (!isTauriEnv()) {
    const clean = (subpath ?? '').trim().replace(/^\/+|\/+$/g, '');
    const entries =
      clean === ''
        ? [
            { name: 'models', is_dir: true, size_bytes: null, mod_time: '2026-11-28T10:00:00Z' },
            { name: 'voices', is_dir: true, size_bytes: null, mod_time: '2026-11-28T10:00:00Z' },
          ]
        : clean === 'models'
          ? [
              { name: 'qwen-custom-vl', is_dir: true, size_bytes: null, mod_time: '2026-11-28T10:00:00Z' },
              { name: 'flux-custom', is_dir: true, size_bytes: null, mod_time: '2026-11-28T10:00:00Z' },
            ]
          : clean === 'voices'
            ? [
                { name: 'tr_TR-custom.onnx', is_dir: false, size_bytes: 63_000_000, mod_time: '2026-11-28T10:00:00Z' },
                { name: 'tr_TR-custom.onnx.json', is_dir: false, size_bytes: 4_096, mod_time: '2026-11-28T10:00:00Z' },
              ]
            : [];
    return {
      current_subpath: clean,
      vm_path: clean ? `/content/drive/MyDrive/${clean}` : '/content/drive/MyDrive',
      desktop_auth_configured: Boolean(mockState.drive.drive_persistent_configured ?? true),
      exists: true,
      entries,
    };
  }
  return invoke<DriveBrowseResult>('browse_drive_models', { subpath: subpath ?? null });
}

export async function inspectDriveModel(
  service: ServiceId,
  path: string
): Promise<ModelInspectionResult> {
  if (!isTauriEnv()) {
    const clean = path
      .trim()
      .replace(/^\/content\/drive\/MyDrive\/?/, '')
      .replace(/^drive:/, '')
      .replace(/^\/+|\/+$/g, '');
    if (!clean || clean.includes('..')) {
      return {
        source: 'google_drive',
        service,
        valid: false,
        normalized_ref: path.trim(),
        drive_path: null,
        detected_format: null,
        suggested_name: 'Custom Model',
        recommended_gpu: 'L4',
        estimated_vram_gb: 16,
        total_size_bytes: null,
        file_count: 0,
        supports_vision: false,
        requires_hf_token: false,
        rejection_code: 'invalid_drive_path',
        rejection_reason: 'Google Drive model path must point to a subfolder or file inside MyDrive.',
        sample_files: [],
      };
    }
    const isOnnx = clean.toLowerCase().endsWith('.onnx');
    const fmt =
      service === 'flux'
        ? 'diffusers_safetensors'
        : service === 'tts_tr'
          ? isOnnx
            ? 'piper_onnx'
            : 'vits_safetensors'
          : 'transformers_safetensors';
    const last = clean.split('/').pop() ?? clean;
    return {
      source: 'google_drive',
      service,
      valid: true,
      normalized_ref: `drive:${clean}`,
      drive_path: `/content/drive/MyDrive/${clean}`,
      detected_format: fmt,
      suggested_name: last.replace(/\.onnx$/i, ''),
      recommended_gpu: service === 'flux' ? 'A100' : service === 'tts_tr' ? 'T4' : 'L4',
      estimated_vram_gb: service === 'flux' ? 24 : service === 'tts_tr' ? 2 : 16,
      total_size_bytes: service === 'tts_tr' ? 63_004_096 : 10_000_000_000,
      file_count: 2,
      supports_vision: service === 'qwen_vl' && /vl|vision/i.test(clean),
      requires_hf_token: false,
      rejection_code: null,
      rejection_reason: null,
      sample_files:
        fmt === 'piper_onnx'
          ? [last, `${last}.json`]
          : fmt === 'diffusers_safetensors'
            ? ['model_index.json', 'transformer/diffusion_pytorch_model.safetensors']
            : ['config.json', 'model.safetensors'],
    };
  }
  return invoke<ModelInspectionResult>('inspect_drive_model', { service, path });
}

export async function getCatalog(): Promise<ModelEntry[]> {
  if (!isTauriEnv()) {
    return [...MOCK_CATALOG, ...mockState.config.custom_models];
  }
  return invoke<ModelEntry[]>('get_catalog');
}
