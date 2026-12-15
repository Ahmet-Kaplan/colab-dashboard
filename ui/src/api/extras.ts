import type {
  AppConfig,
  AudioPlaybackCapabilities,
  ChatThread,
  DiagnosticExport,
  DiagnosticFormat,
  ImageHistoryEntry,
  McpCallRecord,
  McpConnectionInfo,
  SavedDiagnosticFile,
  SaveImageRequest,
  ServiceId,
  UpdateCheckResult,
  UpdateInstallResult,
} from '../types/api';
import { invoke, isTauriEnv } from './client';
import { mockState } from './mock';

export async function completeTutorial(): Promise<AppConfig> {
  if (!isTauriEnv()) {
    mockState.config.tutorial_completed = true;
    return structuredClone(mockState.config);
  }
  return invoke<AppConfig>('complete_tutorial');
}

export async function dismissOnboarding(dismissed = true): Promise<AppConfig> {
  if (!isTauriEnv()) {
    mockState.config.onboarding_dismissed = dismissed;
    return structuredClone(mockState.config);
  }
  return invoke<AppConfig>('dismiss_onboarding', { dismissed });
}

export async function syncTutorialSha(sha: string): Promise<AppConfig> {
  if (!isTauriEnv()) {
    if (mockState.config.tutorial_sha !== sha) {
      mockState.config.tutorial_sha = sha;
      mockState.config.completed_tour_sections = [];
      mockState.config.tutorial_completed = false;
    }
    return structuredClone(mockState.config);
  }
  return invoke<AppConfig>('sync_tutorial_sha', { sha });
}

export async function completeTourSection(section: string, sha: string): Promise<AppConfig> {
  if (!isTauriEnv()) {
    const cur = mockState.config.completed_tour_sections ?? [];
    if (!cur.includes(section)) cur.push(section);
    mockState.config.completed_tour_sections = cur;
    mockState.config.tutorial_sha = sha;
    return structuredClone(mockState.config);
  }
  return invoke<AppConfig>('complete_tour_section', { section, sha });
}

export async function resetTutorials(sha: string): Promise<AppConfig> {
  if (!isTauriEnv()) {
    mockState.config.completed_tour_sections = [];
    mockState.config.tutorial_completed = false;
    mockState.config.tutorial_sha = sha;
    return structuredClone(mockState.config);
  }
  return invoke<AppConfig>('reset_tutorials', { sha });
}

export async function exportDiagnostics(
  format: DiagnosticFormat,
  service?: ServiceId | null
): Promise<DiagnosticExport> {
  if (!isTauriEnv()) {
    const ext = format === 'markdown' ? 'md' : format;
    const lines = mockState.logs
      .filter((l) => !service || l.service === service)
      .map((l) => `[${l.timestamp}] [${l.level}] [${l.service ?? 'system'}] ${l.message}`)
      .join('\n');
    const content =
      format === 'json'
        ? JSON.stringify({ services: mockState.services, logs: mockState.logs }, null, 2)
        : format === 'markdown'
        ? `### Colab Dashboard Diagnostics (Mock)\n\n\`\`\`log\n${lines}\n\`\`\`\n`
        : lines;
    return {
      filename: `colab-dashboard-diagnostics.${ext}`,
      content,
      redacted_count: 0,
    };
  }
  return invoke<DiagnosticExport>('export_diagnostics', {
    format,
    service: service ?? null,
  });
}

export async function saveDiagnosticsFile(
  format: DiagnosticFormat,
  service?: ServiceId | null
): Promise<SavedDiagnosticFile> {
  if (!isTauriEnv()) {
    const exp = await exportDiagnostics(format, service);
    return {
      path: `<DOWNLOADS>/${exp.filename}`,
      filename: exp.filename,
      redacted_count: exp.redacted_count,
    };
  }
  return invoke<SavedDiagnosticFile>('save_diagnostics_file', {
    format,
    service: service ?? null,
  });
}

const MOCK_CHATS_STORAGE_KEY = 'colab_dashboard_mock_chats_v1';

function loadMockChats(): ChatThread[] {
  try {
    const raw = localStorage.getItem(MOCK_CHATS_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) return parsed;
    }
  } catch {
    // ignore
  }
  return [];
}

function persistMockChats(chats: ChatThread[]) {
  try {
    localStorage.setItem(MOCK_CHATS_STORAGE_KEY, JSON.stringify(chats));
  } catch {
    // ignore
  }
}

export async function listChats(): Promise<ChatThread[]> {
  if (!isTauriEnv()) return loadMockChats();
  return invoke<ChatThread[]>('list_chats');
}

export async function createChat(params?: {
  title?: string | null;
  modelId?: string | null;
  systemPrompt?: string | null;
}): Promise<ChatThread> {
  if (!isTauriEnv()) {
    const now = new Date().toISOString();
    const thread: ChatThread = {
      id: `chat-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      title: params?.title?.trim() || 'Yeni Sohbet',
      model_id: params?.modelId ?? null,
      system_prompt: params?.systemPrompt ?? '',
      created_at: now,
      updated_at: now,
      messages: [],
    };
    const chats = [thread, ...loadMockChats()];
    persistMockChats(chats);
    return thread;
  }
  return invoke<ChatThread>('create_chat', {
    title: params?.title ?? null,
    modelId: params?.modelId ?? null,
    systemPrompt: params?.systemPrompt ?? null,
  });
}

export async function saveChat(chat: ChatThread): Promise<ChatThread> {
  if (!isTauriEnv()) {
    const updated = { ...chat, updated_at: new Date().toISOString() };
    const chats = loadMockChats();
    const idx = chats.findIndex((c) => c.id === updated.id);
    if (idx >= 0) chats[idx] = updated;
    else chats.unshift(updated);
    persistMockChats(chats);
    return updated;
  }
  return invoke<ChatThread>('save_chat', { chat });
}

export async function renameChat(chatId: string, title: string): Promise<ChatThread> {
  if (!isTauriEnv()) {
    const chats = loadMockChats();
    const found = chats.find((c) => c.id === chatId);
    if (!found) throw new Error('Chat not found');
    found.title = title.trim() || found.title;
    found.updated_at = new Date().toISOString();
    persistMockChats(chats);
    return structuredClone(found);
  }
  return invoke<ChatThread>('rename_chat', { chatId, title });
}

export async function deleteChat(chatId: string): Promise<ChatThread[]> {
  if (!isTauriEnv()) {
    const next = loadMockChats().filter((c) => c.id !== chatId);
    persistMockChats(next);
    return next;
  }
  return invoke<ChatThread[]>('delete_chat', { chatId });
}

let mockMcpCalls: McpCallRecord[] = [
  {
    id: 'mcp-mock-1',
    timestamp: new Date().toISOString(),
    client_name: 'antigravity-preview',
    tool_name: 'colab_status',
    target_service: null,
    model_id: null,
    gpu: null,
    status: 'completed',
    arguments_preview: '{}',
    result_preview: '{"active_vms":0,"balance_cu":98.4}',
    error: null,
    duration_ms: 42,
    replay_recipe: null,
  },
];

export async function getMcpActivity(limit = 100): Promise<McpCallRecord[]> {
  if (!isTauriEnv()) return mockMcpCalls.slice(0, limit);
  return invoke<McpCallRecord[]>('get_mcp_activity', { limit });
}

export async function clearMcpActivity(): Promise<void> {
  if (!isTauriEnv()) {
    mockMcpCalls = [];
    return;
  }
  await invoke<void>('clear_mcp_activity');
}

export async function approveMcpCall(callId: string): Promise<McpCallRecord> {
  if (!isTauriEnv()) {
    const found = mockMcpCalls.find((c) => c.id === callId);
    if (!found) throw new Error('Call not found');
    found.status = 'completed';
    return structuredClone(found);
  }
  return invoke<McpCallRecord>('approve_mcp_call', { callId });
}

export async function rejectMcpCall(
  callId: string,
  reason?: string | null
): Promise<McpCallRecord> {
  if (!isTauriEnv()) {
    const found = mockMcpCalls.find((c) => c.id === callId);
    if (!found) throw new Error('Call not found');
    found.status = 'rejected';
    found.error = reason ?? 'Rejected by user';
    return structuredClone(found);
  }
  return invoke<McpCallRecord>('reject_mcp_call', {
    callId,
    reason: reason ?? null,
  });
}

export async function getMcpConnectionInfo(): Promise<McpConnectionInfo> {
  if (!isTauriEnv()) {
    const mcpPort = mockState.config.mcp_port ?? 8766;
    const httpUrl = `http://127.0.0.1:${mcpPort}/mcp`;
    return {
      enabled: mockState.config.mcp_enabled ?? true,
      require_approval: mockState.config.mcp_require_approval ?? false,
      port: mcpPort,
      http_url: httpUrl,
      stdio_command: 'colab-dashboard',
      stdio_args: ['--mcp'],
      config_snippet_json: JSON.stringify(
        {
          mcpServers: {
            'colab-dashboard': {
              command: 'colab-dashboard',
              args: ['--mcp'],
            },
          },
        },
        null,
        2
      ),
      tools_count: 10,
    };
  }
  return invoke<McpConnectionInfo>('get_mcp_connection_info');
}

const MOCK_IMAGES_STORAGE_KEY = 'colab-dashboard:mock-images:v1';

function readMockImages(): ImageHistoryEntry[] {
  try {
    const raw = window.localStorage.getItem(MOCK_IMAGES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function writeMockImages(items: ImageHistoryEntry[]) {
  try {
    window.localStorage.setItem(MOCK_IMAGES_STORAGE_KEY, JSON.stringify(items.slice(0, 50)));
  } catch {
    // ignore quota errors in browser preview
  }
}

export async function listImageHistory(): Promise<ImageHistoryEntry[]> {
  if (!isTauriEnv()) return readMockImages();
  return invoke<ImageHistoryEntry[]>('list_image_history');
}

export async function saveImageHistory(entry: SaveImageRequest): Promise<ImageHistoryEntry> {
  if (!isTauriEnv()) {
    const saved: ImageHistoryEntry = {
      id: `img-${Date.now().toString(36)}`,
      ...entry,
      created_at: new Date().toISOString(),
    };
    const next = [saved, ...readMockImages()].slice(0, 50);
    writeMockImages(next);
    return saved;
  }
  return invoke<ImageHistoryEntry>('save_image_history', { entry });
}

export async function deleteImageHistory(imageId: string): Promise<ImageHistoryEntry[]> {
  if (!isTauriEnv()) {
    const next = readMockImages().filter((i) => i.id !== imageId);
    writeMockImages(next);
    return next;
  }
  return invoke<ImageHistoryEntry[]>('delete_image_history', { imageId });
}

export async function clearImageHistory(): Promise<void> {
  if (!isTauriEnv()) {
    writeMockImages([]);
    return;
  }
  await invoke<void>('clear_image_history');
}

export async function testNotification(): Promise<{ title: string; body: string }> {
  if (!isTauriEnv()) {
    return { title: 'Colab Dashboard', body: 'Test notification (preview)' };
  }
  return invoke<{ title: string; body: string }>('test_notification');
}

export async function checkForUpdates(): Promise<UpdateCheckResult> {
  if (!isTauriEnv()) {
    return {
      current_version: '0.6.0',
      latest_version: '0.6.0',
      update_available: false,
      no_releases_yet: false,
      release_name: 'v0.6.0',
      release_notes: 'Browser preview mode.',
      release_url: 'https://github.com/mbilalbenli/colab-dashboard/releases',
      published_at: new Date().toISOString(),
      asset_name: null,
      asset_url: null,
      asset_size_bytes: null,
      install_mode: 'manual',
      checked_at: new Date().toISOString(),
    };
  }
  return invoke<UpdateCheckResult>('check_for_updates');
}

export async function getCachedUpdateStatus(): Promise<UpdateCheckResult | null> {
  if (!isTauriEnv()) return null;
  return invoke<UpdateCheckResult | null>('get_cached_update_status');
}

export async function installUpdate(): Promise<UpdateInstallResult> {
  if (!isTauriEnv()) {
    return {
      installed_version: '0.1.0',
      install_mode: 'manual',
      restarting: false,
      message: 'Self-update is only available in the desktop app.',
      downloaded_path: null,
    };
  }
  return invoke<UpdateInstallResult>('install_update');
}

export async function getAudioPlaybackCapabilities(): Promise<AudioPlaybackCapabilities> {
  if (!isTauriEnv()) {
    return {
      webview_audio_supported: true,
      native_playback_available: false,
      native_player: null,
      missing_gstreamer_elements: [],
    };
  }
  return invoke<AudioPlaybackCapabilities>('get_audio_playback_capabilities');
}

export async function playAudioClip(audioB64: string, format: 'wav' | 'mp3'): Promise<void> {
  if (!isTauriEnv()) return;
  await invoke<void>('play_audio_clip', { audioB64, format });
}

export async function stopAudioClip(): Promise<void> {
  if (!isTauriEnv()) return;
  await invoke<void>('stop_audio_clip');
}
