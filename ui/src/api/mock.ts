import type {
  AppConfig,
  ColabAccountSummary,
  DashboardState,
  DriveCacheRepoEntry,
  DriveConnectionState,
  GpuType,
  LogEntry,
  LogLevel,
  ModelEntry,
  OAuthPendingInfo,
  ServiceBootProgress,
  ServiceId,
  ServiceRuntimeState,
  UsageSnapshot,
  VmResources,
} from '../types/api';

export function defaultProgress(): ServiceBootProgress {
  return {
    stage: 'idle',
    stage_index: 0,
    stage_total: 8,
    percent: null,
    detail: null,
    last_log_line: null,
    updated_at: null,
  };
}

export const MOCK_CATALOG: ModelEntry[] = [
  {
    id: 'qwen38-27b',
    service: 'qwen_vl',
    name: 'Qwen3.8 27B (Official, Vision)',
    hf_repo: 'Qwen/Qwen3.8-27B',
    recommended_gpu: 'A100',
    vram_gb: 20,
    description_en: 'Official Qwen3.8 27B multimodal model (4-bit on A100, BF16 on H100).',
    description_tr: 'Resmi Qwen3.8 27B gorsel-dil modeli (A100 4-bit, H100 BF16).',
    supports_vision: true,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    uncensored: false,
    custom_allowed: true,
    is_custom: false,
    is_default: true,
  },
  {
    id: 'krea-2-turbo-standard',
    service: 'flux',
    name: 'Krea 2 Turbo (Standard, A100)',
    hf_repo: 'unsloth/Krea-2-Turbo',
    recommended_gpu: 'A100',
    vram_gb: 34,
    description_en: '8-step Krea 2 Turbo as released, without an adapter.',
    description_tr: 'LoRA olmadan, yayimlandigi haliyle 8 adimli Krea 2 Turbo.',
    supports_vision: false,
    supports_voice_clone: false,
    supports_image_reference: true,
    max_reference_images: 4,
    default_voice: null,
    default_lora: 'none',
    requires_hf_token: false,
    uncensored: false,
    custom_allowed: true,
    is_custom: false,
    is_default: true,
  },
  {
    id: 'z-image-turbo',
    service: 'flux',
    name: 'Z-Image-Turbo (Fast 8-Step Photorealism)',
    hf_repo: 'Tongyi-MAI/Z-Image-Turbo',
    recommended_gpu: 'L4',
    vram_gb: 16,
    description_en: 'Fast 8-step Apache-2.0 photorealistic image generator for L4/A100.',
    description_tr: 'L4/A100 icin hizli 8 adimli Apache-2.0 fotogerçekci gorsel uretici.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'flux-2-dev-bnb-4bit',
    service: 'flux',
    name: 'FLUX.2-dev (4-bit NF4, Ungated)',
    hf_repo: 'diffusers/FLUX.2-dev-bnb-4bit',
    recommended_gpu: 'A100',
    vram_gb: 24,
    description_en: 'Pre-quantized 4-bit FLUX.2-dev with safety checker disabled.',
    description_tr: 'Guvenlik filtresi kapali on-kuantize 4-bit FLUX.2-dev.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'flux-2-klein-4b',
    service: 'flux',
    name: 'FLUX.2-klein-4B (Fast 4-Step)',
    hf_repo: 'black-forest-labs/FLUX.2-klein-4B',
    recommended_gpu: 'T4',
    vram_gb: 13,
    description_en: 'Lightweight 4-step FLUX.2 model for T4/L4 GPUs.',
    description_tr: 'T4/L4 GPU icin hafif 4 adimli FLUX.2 modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'flux-1-dev-bnb-4bit',
    service: 'flux',
    name: 'FLUX.1-dev (4-bit NF4 Legacy)',
    hf_repo: 'diffusers/FLUX.1-dev-bnb-4bit',
    recommended_gpu: 'T4',
    vram_gb: 12,
    description_en: 'Legacy 4-bit NF4 FLUX.1-dev fallback for T4 GPUs.',
    description_tr: 'T4 GPU icin klasik 4-bit NF4 FLUX.1-dev yedek modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'chatterbox-multilingual-tr',
    service: 'tts_tr',
    name: 'Chatterbox Multilingual (23 Languages + Voice Clone)',
    hf_repo: 'ResembleAI/chatterbox',
    recommended_gpu: 'T4',
    vram_gb: 4,
    description_en: 'MIT-licensed multilingual TTS supporting 23 languages with zero-shot voice cloning.',
    description_tr: 'MIT lisanslı, 23 dili destekleyen ve ses klonlamalı TTS modeli.',
    supports_vision: false,
    supports_voice_clone: true,
    default_voice: 'default',
    default_language: 'tr',
    supported_languages: ['tr', 'en', 'ar', 'da', 'de', 'el', 'es', 'fi', 'fr', 'he', 'hi', 'it', 'ja', 'ko', 'ms', 'nl', 'no', 'pl', 'pt', 'ru', 'sv', 'sw', 'zh'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'coqui-xtts-v2-tr',
    service: 'tts_tr',
    name: 'Coqui XTTS-v2 (17 Languages + Voice Clone)',
    hf_repo: 'coqui/XTTS-v2',
    recommended_gpu: 'T4',
    vram_gb: 4,
    description_en: 'Multilingual speech synthesis across 17 languages with 6-second voice cloning.',
    description_tr: '17 dilde 6 saniyelik referans ses ile konuşma sentezi.',
    supports_vision: false,
    supports_voice_clone: true,
    default_voice: 'Claribel Dervla',
    default_language: 'tr',
    supported_languages: ['tr', 'en', 'es', 'fr', 'de', 'it', 'pt', 'pl', 'ru', 'nl', 'cs', 'ar', 'zh', 'hu', 'ko', 'ja', 'hi'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'kokoro-82m',
    service: 'tts_tr',
    name: 'Kokoro-82M (Fast Multilingual Neural TTS)',
    hf_repo: 'hexgrad/Kokoro-82M',
    recommended_gpu: 'T4',
    vram_gb: 2,
    description_en: 'Apache-2.0 ultra-fast 82M neural TTS across English (US/UK), Spanish, French, Hindi, Italian, and Portuguese.',
    description_tr: 'Apache-2.0 lisanslı, 82M parametreli ultra hızlı çok dilli sinirsel TTS modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: 'af_heart',
    default_language: 'en',
    supported_languages: ['en', 'en-gb', 'es', 'fr', 'hi', 'it', 'pt'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'qwen3-tts-1.7b',
    service: 'tts_tr',
    name: 'Qwen3-TTS 1.7B CustomVoice (10 Languages)',
    hf_repo: 'Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice',
    recommended_gpu: 'T4',
    vram_gb: 6,
    description_en: 'Apache-2.0 Qwen3-TTS 1.7B multilingual model with 9 preset speakers across 10 languages.',
    description_tr: 'Apache-2.0 lisanslı, 10 dilde 9 hazır konuşmacı sunan Qwen3-TTS 1.7B modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: 'Ryan',
    default_language: 'en',
    supported_languages: ['en', 'zh', 'de', 'es', 'fr', 'it', 'ja', 'ko', 'pt', 'ru'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'f5-tts-v1-base',
    service: 'tts_tr',
    name: 'F5-TTS v1 Base (EN/ZH + Voice Clone)',
    hf_repo: 'SWivid/F5-TTS',
    recommended_gpu: 'T4',
    vram_gb: 4,
    description_en: 'Official English and Chinese flow-matching zero-shot voice cloning model.',
    description_tr: 'İngilizce ve Çince sıfır-örnekli ses klonlama sunan resmî F5-TTS v1 Base modeli.',
    supports_vision: false,
    supports_voice_clone: true,
    default_voice: 'default',
    default_language: 'en',
    supported_languages: ['en', 'zh'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'f5-tts-turkish',
    service: 'tts_tr',
    name: 'F5-TTS Turkish (Fine-Tuned + Voice Clone)',
    hf_repo: 'marduk-ra/F5-TTS-Turkish',
    recommended_gpu: 'T4',
    vram_gb: 4,
    description_en: 'Turkish zero-shot voice cloning model.',
    description_tr: 'Türkçe ses klonlama modeli.',
    supports_vision: false,
    supports_voice_clone: true,
    default_voice: 'default',
    default_language: 'tr',
    supported_languages: ['tr'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'mms-tts-tur',
    service: 'tts_tr',
    name: 'Meta MMS-TTS (28 Languages, Fast VITS)',
    hf_repo: 'facebook/mms-tts-tur',
    recommended_gpu: 'T4',
    vram_gb: 1,
    description_en: 'Lightweight multilingual Meta VITS neural TTS across 28 languages.',
    description_tr: '28 dilde hafif Meta VITS sinirsel TTS modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: 'mms-tur',
    default_language: 'tr',
    supported_languages: ['tr', 'en', 'ar', 'az', 'bg', 'ca', 'de', 'el', 'es', 'fa', 'fi', 'fr', 'he', 'hi', 'hu', 'id', 'ko', 'ms', 'nl', 'pl', 'pt', 'ro', 'ru', 'sv', 'sw', 'th', 'uk', 'vi'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'piper-tr-dfki',
    service: 'tts_tr',
    name: 'Piper Neural ONNX (29 Languages)',
    hf_repo: 'rhasspy/piper-voices',
    recommended_gpu: 'T4',
    vram_gb: 1,
    description_en: 'Real-time ONNX neural voices spanning 29 languages.',
    description_tr: '29 dilde gerçek zamanlı ONNX sinirsel ses modeli.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: 'tr_TR-dfki-medium',
    default_language: 'tr',
    supported_languages: ['tr', 'en', 'ar', 'bg', 'ca', 'cs', 'da', 'de', 'el', 'es', 'fa', 'fi', 'fr', 'hu', 'it', 'nl', 'no', 'pl', 'pt', 'ro', 'ru', 'sk', 'sl', 'sr', 'sv', 'sw', 'uk', 'vi', 'zh'],
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
    is_default: false,
  },
  {
    id: 'blender-5.2-lts',
    service: 'blender',
    name: 'Blender 5.2 LTS',
    hf_repo: 'blender/5.2.5',
    recommended_gpu: 'L4',
    vram_gb: 8,
    description_en: 'Headless Blender 5.2.5 LTS with GPU Cycles (OptiX/CUDA).',
    description_tr: 'GPU Cycles (OptiX/CUDA) destekli başsız Blender 5.2.5 LTS.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: false,
    is_custom: false,
    is_default: true,
  },
  {
    id: 'blender-4.5-lts',
    service: 'blender',
    name: 'Blender 4.5 LTS',
    hf_repo: 'blender/4.5.17',
    recommended_gpu: 'L4',
    vram_gb: 8,
    description_en: 'Headless Blender 4.5.17 LTS backup build with GPU Cycles.',
    description_tr: 'GPU Cycles destekli başsız Blender 4.5.17 LTS yedek sürümü.',
    supports_vision: false,
    supports_voice_clone: false,
    default_voice: null,
    default_lora: null,
    requires_hf_token: false,
    custom_allowed: false,
    is_custom: false,
    is_default: false,
  },
];

let mockLogSeq = 2;
let mockAccountSeq = 3;
let mockPendingOAuth: OAuthPendingInfo | null = null;

export function getMockPendingOAuth(): OAuthPendingInfo | null {
  return mockPendingOAuth;
}

export function setMockPendingOAuth(info: OAuthPendingInfo | null): void {
  mockPendingOAuth = info;
}

export function nextMockAccountSeq(): number {
  return mockAccountSeq++;
}

export function buildMockResources(gpu: GpuType, highMem: boolean): VmResources {
  switch (gpu) {
    case 'A100':
      return {
        gpu_name: 'NVIDIA A100-SXM4-80GB',
        gpu_model: 'NVIDIA A100-SXM4-80GB',
        vram_used_mb: 22528,
        vram_total_mb: 81920,
        vram_used_gb: 22.0,
        vram_total_gb: 80.0,
        ram_used_mb: 16384,
        ram_total_mb: highMem ? 171008 : 85504,
        ram_used_gb: 16.0,
        ram_total_gb: highMem ? 167.0 : 83.5,
        disk_used_gb: 42.5,
        disk_total_gb: 235.7,
        cpu_cores: 12,
      };
    case 'H100':
      return {
        gpu_name: 'NVIDIA H100 80GB HBM3',
        gpu_model: 'NVIDIA H100 80GB HBM3',
        vram_used_mb: 24576,
        vram_total_mb: 81920,
        vram_used_gb: 24.0,
        vram_total_gb: 80.0,
        ram_used_mb: 32768,
        ram_total_mb: 171008,
        ram_used_gb: 32.0,
        ram_total_gb: 167.0,
        disk_used_gb: 55.0,
        disk_total_gb: 235.7,
        cpu_cores: 26,
      };
    case 'G4':
      return {
        gpu_name: 'NVIDIA RTX PRO 6000 (G4)',
        gpu_model: 'NVIDIA RTX PRO 6000 (G4)',
        vram_used_mb: 24576,
        vram_total_mb: 98304,
        vram_used_gb: 24.0,
        vram_total_gb: 96.0,
        ram_used_mb: 32768,
        ram_total_mb: 171008,
        ram_used_gb: 32.0,
        ram_total_gb: 167.0,
        disk_used_gb: 55.0,
        disk_total_gb: 235.7,
        cpu_cores: 24,
      };
    case 'L4':
      return {
        gpu_name: 'NVIDIA L4',
        gpu_model: 'NVIDIA L4',
        vram_used_mb: 6144,
        vram_total_mb: 24576,
        vram_used_gb: 6.0,
        vram_total_gb: 24.0,
        ram_used_mb: 12288,
        ram_total_mb: highMem ? 108544 : 54272,
        ram_used_gb: 12.0,
        ram_total_gb: highMem ? 106.0 : 53.0,
        disk_used_gb: 42.0,
        disk_total_gb: 235.7,
        cpu_cores: 12,
      };
    case 'T4':
    default:
      return {
        gpu_name: 'NVIDIA Tesla T4',
        gpu_model: 'NVIDIA Tesla T4',
        vram_used_mb: 4096,
        vram_total_mb: 15360,
        vram_used_gb: 4.0,
        vram_total_gb: 15.0,
        ram_used_mb: 8192,
        ram_total_mb: highMem ? 26624 : 13312,
        ram_used_gb: 8.0,
        ram_total_gb: highMem ? 26.0 : 13.0,
        disk_used_gb: 38.4,
        disk_total_gb: 112.6,
        cpu_cores: highMem ? 4 : 2,
      };
  }
}

export function makeMockUsage(
  accountId: string | null,
  balanceCu = 98.4,
  dailySpent = 1.6
): UsageSnapshot {
  const now = new Date().toISOString();
  return {
    balance_cu: balanceCu,
    usage_rate_per_hour: 0.0,
    active_assignments: 0,
    daily_cu_spent: dailySpent,
    session_cu_spent: 0.0,
    daily_date: now.slice(0, 10),
    last_updated_at: now,
    last_refreshed_at: now,
    account_id: accountId,
    guardrail_triggered: false,
    guardrail_reason: null,
    raw_output: 'Mock Colab Usage',
  };
}

export const mockState: {
  config: AppConfig;
  services: Record<ServiceId, ServiceRuntimeState>;
  usage: UsageSnapshot;
  drive: DriveConnectionState;
  accounts: ColabAccountSummary[];
  active_account_id: string | null;
  logs: LogEntry[];
} = {
  config: {
    api_port: 8765,
    api_key: null,
    auto_wake: true,
    close_to_tray: true,
    notifications_enabled: true,
    notification_sound: true,
    provision_retry_rounds: 12,
    provision_retry_cooldown_secs: 30,
    fast_gpu_fallback: true,
    hf_token: null,
    use_drive_cache: false,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    drive_client_id: null,
    drive_client_secret: null,
    daily_cu_limit: 50,
    session_cu_limit: 20,
    language: 'tr',
    tutorial_completed: false,
    onboarding_dismissed: false,
    tutorial_sha: null,
    completed_tour_sections: [],
    mcp_enabled: true,
    mcp_port: 8766,
    mcp_require_approval: false,
    services: {
      qwen_vl: {
        selected_model_id: 'qwen38-27b',
        gpu: 'A100',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18001,
      },
      flux: {
        selected_model_id: 'krea-2-turbo-standard',
        gpu: 'A100',
        high_mem: false,
        idle_timeout_minutes: 10,
        local_port: 18002,
      },
      tts_tr: {
        selected_model_id: 'coqui-xtts-v2-tr',
        gpu: 'T4',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18003,
      },
      blender: {
        selected_model_id: 'blender-5.2-lts',
        gpu: 'L4',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18004,
        retry_gpus: ['T4'],
        mount_drive: null,
      },
    },
    custom_models: [],
  },
  services: {
    qwen_vl: {
      service: 'qwen_vl',
      status: 'sleeping',
      session_name: 'colabdash-qwen_vl',
      active_model_id: null,
      fallback_from_model_id: null,
      local_port: 18001,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
      progress: defaultProgress(),
      resources: null,
    },
    flux: {
      service: 'flux',
      status: 'sleeping',
      session_name: 'colabdash-flux',
      active_model_id: null,
      fallback_from_model_id: null,
      local_port: 18002,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
      progress: defaultProgress(),
      resources: null,
    },
    tts_tr: {
      service: 'tts_tr',
      status: 'sleeping',
      session_name: 'colabdash-tts_tr',
      active_model_id: null,
      fallback_from_model_id: null,
      local_port: 18003,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
      progress: defaultProgress(),
      resources: null,
    },
    blender: {
      service: 'blender',
      status: 'sleeping',
      session_name: 'colabdash-blender',
      active_model_id: null,
      fallback_from_model_id: null,
      local_port: 18004,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
      progress: defaultProgress(),
      resources: null,
    },
  },
  usage: makeMockUsage('acc-mock-1', 98.4, 1.6),
  drive: {
    drive_status: 'disabled',
    drive_auth_url: null,
    drive_error: null,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    drive_account_email: 'primary@example.com',
    drive_used_gb: null,
    drive_total_gb: null,
    drive_cache_used_gb: null,
    drive_persistent_configured: false,
  },
  accounts: [
    {
      id: 'acc-mock-1',
      email: 'primary@example.com',
      label: 'Primary Mock Account',
      added_at: new Date().toISOString(),
      is_active: true,
      usage: makeMockUsage('acc-mock-1', 98.4, 1.6),
    },
    {
      id: 'acc-mock-2',
      email: 'backup@example.com',
      label: 'Backup Mock Account',
      added_at: new Date().toISOString(),
      is_active: false,
      usage: makeMockUsage('acc-mock-2', 45.0, 0.0),
    },
  ],
  active_account_id: 'acc-mock-1',
  logs: [
    {
      id: 1,
      timestamp: new Date().toISOString(),
      service: null,
      level: 'info',
      message: 'Browser preview mode active (window.__TAURI_INTERNALS__ not detected).',
    },
  ],
};

export function pushMockLog(service: ServiceId | null, level: LogLevel, message: string) {
  mockState.logs.push({
    id: mockLogSeq++,
    timestamp: new Date().toISOString(),
    service,
    level,
    message,
  });
  if (mockState.logs.length > 500) mockState.logs.shift();
}

export function recalcMockUsage() {
  const active = Object.values(mockState.services).filter(
    (s) => s.status === 'running' || s.status === 'starting'
  ).length;
  mockState.usage.active_assignments = active;
  mockState.usage.usage_rate_per_hour = Number((active * 1.96).toFixed(2));
}

export function activeMockServices(): string[] {
  return Object.values(mockState.services)
    .filter((s) => s.status === 'running' || s.status === 'starting' || s.status === 'stopping')
    .map((s) => s.service);
}

export function syncActiveMockAccountUsage() {
  if (!mockState.active_account_id) return;
  const active = mockState.accounts.find((a) => a.id === mockState.active_account_id);
  if (active) {
    active.usage = structuredClone(mockState.usage);
  }
}

export function buildMockDashboard(): DashboardState {
  const port = mockState.config.api_port;
  return {
    config: structuredClone(mockState.config),
    services: structuredClone(mockState.services),
    usage: structuredClone(mockState.usage),
    catalog: [...MOCK_CATALOG, ...mockState.config.custom_models],
    api_base_url: `http://127.0.0.1:${port}/v1`,
    openai_base_url: `http://127.0.0.1:${port}/openai/v1`,
    anthropic_base_url: `http://127.0.0.1:${port}/anthropic`,
    drive_status: mockState.drive.drive_status,
    drive_auth_url: mockState.drive.drive_auth_url,
    drive_error: mockState.drive.drive_error,
    drive_cache_path: mockState.drive.drive_cache_path,
    drive_account_email: mockState.drive.drive_account_email ?? null,
    drive_used_gb: mockState.drive.drive_used_gb ?? null,
    drive_total_gb: mockState.drive.drive_total_gb ?? null,
    drive_cache_used_gb: mockState.drive.drive_cache_used_gb ?? null,
    drive_persistent_configured: mockState.drive.drive_persistent_configured ?? false,
    accounts: structuredClone(mockState.accounts),
    active_account_id: mockState.active_account_id,
  };
}

export const mockDelay = (ms: number) => new Promise((r) => setTimeout(r, ms));

function initialMockDriveCacheRepos(): DriveCacheRepoEntry[] {
  return [
    {
      slug: 'models--Qwen--Qwen3.8-27B',
      repo_id: 'Qwen/Qwen3.8-27B',
      bytes: 16_420_000_000,
      status: 'verified',
      removable: true,
      files: [
        {
          path: 'config.json',
          bytes: 2_412,
          modified: '2026-12-10T11:20:00Z',
        },
        {
          path: 'model-00001-of-00002.safetensors',
          bytes: 8_310_000_000,
          modified: '2026-12-10T11:24:18Z',
        },
        {
          path: 'model-00002-of-00002.safetensors',
          bytes: 8_109_997_588,
          modified: '2026-12-10T11:28:42Z',
        },
      ],
    },
    {
      slug: 'models--unsloth--Krea-2-Turbo',
      repo_id: 'unsloth/Krea-2-Turbo',
      bytes: 4_850_000_000,
      status: 'partial',
      removable: false,
      files: [
        {
          path: 'model_index.json',
          bytes: 1_120,
          modified: '2026-12-14T18:05:10Z',
        },
        {
          path: 'transformer/diffusion_pytorch_model.safetensors.incomplete',
          bytes: 4_849_998_880,
          modified: '2026-12-14T18:14:55Z',
        },
      ],
    },
    {
      slug: 'models--coqui--XTTS-v2',
      repo_id: 'coqui/XTTS-v2',
      bytes: 1_870_000_000,
      status: 'mismatch',
      removable: false,
      files: [
        {
          path: 'config.json',
          bytes: 4_390,
          modified: '2026-12-08T09:12:00Z',
        },
        {
          path: 'model.pth',
          bytes: 1_869_995_610,
          modified: '2026-12-08T09:15:30Z',
        },
      ],
    },
    {
      slug: 'models--custom--pinned-reference',
      repo_id: 'custom/pinned-reference',
      bytes: 640_000_000,
      status: 'unverified',
      removable: false,
      files: [
        {
          path: 'weights.safetensors',
          bytes: 640_000_000,
          modified: null,
        },
      ],
    },
  ];
}

export let mockDriveCacheRepos: DriveCacheRepoEntry[] = initialMockDriveCacheRepos();

export function resetMockDriveCacheRepos(): void {
  mockDriveCacheRepos = initialMockDriveCacheRepos();
}

export function removeMockDriveCacheRepo(slug: string): void {
  mockDriveCacheRepos = mockDriveCacheRepos.filter((r) => r.slug !== slug);
}

export function buildMockDriveCacheScope(): string {
  const account = mockState.active_account_id ?? 'default';
  const path = mockState.config.drive_cache_path;
  return `mock:${account}:${path}`;
}
