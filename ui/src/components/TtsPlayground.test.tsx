import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AudioPlaybackCapabilities, ModelEntry, ServiceRuntimeState } from '../types/api';

const { tauriApiMock } = vi.hoisted(() => {
  const tauriApiMock = {
    isTauriEnv: vi.fn(() => true),
    buildAuthHeaders: vi.fn(() => ({ 'Content-Type': 'application/json' })),
    getAudioPlaybackCapabilities: vi.fn<() => Promise<AudioPlaybackCapabilities>>(async () => ({
      webview_audio_supported: true,
      native_playback_available: false,
      native_player: null,
      missing_gstreamer_elements: [],
    })),
    playAudioClip: vi.fn<(audioB64: string, format: 'wav' | 'mp3') => Promise<void>>(async () => {}),
    stopAudioClip: vi.fn<() => Promise<void>>(async () => {}),
  };
  return { tauriApiMock };
});

vi.mock('../api/tauri', () => tauriApiMock);

import { TtsPlayground } from './TtsPlayground';
import { translations } from '../i18n/translations';

function makeRuntime(): ServiceRuntimeState {
  return {
    service: 'tts_tr',
    status: 'running',
    session_name: 'colabdash-tts_tr',
    active_model_id: 'mms-tts-tur',
    local_port: 18003,
    started_at: '2026-12-15T09:21:48Z',
    last_activity_at: '2026-12-15T09:21:51Z',
    error_message: null,
    tunnel_connected: true,
  };
}

function makeModels(): ModelEntry[] {
  return [
    {
      id: 'mms-tts-tur',
      service: 'tts_tr',
      name: 'Meta MMS-TTS Turkish',
      hf_repo: 'facebook/mms-tts-tur',
      recommended_gpu: 'T4',
      vram_gb: 2,
      description_en: 'Turkish VITS model',
      description_tr: 'Türkçe VITS modeli',
      supports_vision: false,
      supports_voice_clone: false,
      default_voice: 'default_tr',
      requires_hf_token: false,
      custom_allowed: true,
      is_custom: false,
    },
  ];
}

function makeWavBlob(): Blob {
  return new Blob([new Uint8Array([0x52, 0x49, 0x46, 0x46, 0x24, 0x00, 0x00, 0x00])], {
    type: 'audio/wav',
  });
}

describe('TtsPlayground Linux WebKit2GTK audio crash guard', () => {
  let createObjectURLSpy: ReturnType<typeof vi.fn>;
  let revokeObjectURLSpy: ReturnType<typeof vi.fn>;
  let fetchSpy: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    vi.clearAllMocks();
    tauriApiMock.isTauriEnv.mockReturnValue(true);
    createObjectURLSpy = vi.fn(() => 'blob:http://127.0.0.1/clip-1');
    revokeObjectURLSpy = vi.fn();
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      writable: true,
      value: createObjectURLSpy,
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      writable: true,
      value: revokeObjectURLSpy,
    });
    fetchSpy = vi.fn(async () => ({
      ok: true,
      status: 200,
      blob: async () => makeWavBlob(),
      text: async () => '',
    }));
    vi.stubGlobal('fetch', fetchSpy);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('never mounts <audio> and uses native playback when GStreamer autoaudiosink is missing', async () => {
    tauriApiMock.getAudioPlaybackCapabilities.mockResolvedValue({
      webview_audio_supported: false,
      native_playback_available: true,
      native_player: 'pw-play',
      missing_gstreamer_elements: ['autoaudiosink', 'wavparse'],
    });

    let finishPlayback!: () => void;
    tauriApiMock.playAudioClip.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          finishPlayback = resolve;
        })
    );

    const user = userEvent.setup();
    const { container, unmount } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/openai/v1"
        autoWake
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="mms-tts-tur"
        t={translations.en}
        onStartService={vi.fn()}
      />
    );

    await waitFor(() => {
      expect(screen.getByRole('status')).toHaveTextContent(/gst-plugins-good.*pw-play/);
    });

    await user.click(screen.getByRole('button', { name: translations.en.tts.synthesize }));

    const playBtn = await screen.findByRole('button', { name: translations.en.tts.playAudio });
    expect(container.querySelectorAll('audio')).toHaveLength(0);
    expect(screen.getByRole('link', { name: translations.en.tts.downloadAudio })).toHaveAttribute(
      'href',
      'blob:http://127.0.0.1/clip-1'
    );

    await user.click(playBtn);
    await waitFor(() => {
      expect(tauriApiMock.playAudioClip).toHaveBeenCalledWith('UklGRiQAAAA=', 'wav');
    });

    const stopBtn = await screen.findByRole('button', { name: translations.en.tts.stopAudio });
    await user.click(stopBtn);
    expect(tauriApiMock.stopAudioClip).toHaveBeenCalledTimes(1);
    finishPlayback();

    await waitFor(() => {
      expect(screen.getByRole('button', { name: translations.en.tts.playAudio })).toBeInTheDocument();
    });

    unmount();
    expect(revokeObjectURLSpy).toHaveBeenCalledWith('blob:http://127.0.0.1/clip-1');
  });

  it('falls back to download-only without mounting <audio> when no native player exists', async () => {
    tauriApiMock.getAudioPlaybackCapabilities.mockResolvedValue({
      webview_audio_supported: false,
      native_playback_available: false,
      native_player: null,
      missing_gstreamer_elements: ['autoaudiosink', 'wavparse'],
    });

    const user = userEvent.setup();
    const { container } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/openai/v1"
        autoWake
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="mms-tts-tur"
        t={translations.en}
        onStartService={vi.fn()}
      />
    );

    await waitFor(() => {
      expect(screen.getByRole('status')).toHaveTextContent(translations.en.tts.noPlaybackNotice);
    });

    await user.click(screen.getByRole('button', { name: translations.en.tts.synthesize }));

    await screen.findByRole('link', { name: translations.en.tts.downloadAudio });
    expect(container.querySelectorAll('audio')).toHaveLength(0);
    expect(screen.queryByRole('button', { name: translations.en.tts.playAudio })).toBeNull();
  });

  it('fails safe without mounting <audio> if the capability probe rejects', async () => {
    tauriApiMock.getAudioPlaybackCapabilities.mockRejectedValue(new Error('probe failed'));

    const user = userEvent.setup();
    const { container } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/openai/v1"
        autoWake
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="mms-tts-tur"
        t={translations.en}
        onStartService={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: translations.en.tts.synthesize }));

    await screen.findByRole('link', { name: translations.en.tts.downloadAudio });
    expect(container.querySelectorAll('audio')).toHaveLength(0);
  });

  it('mounts native HTML <audio> controls when WebView audio is supported', async () => {
    tauriApiMock.getAudioPlaybackCapabilities.mockResolvedValue({
      webview_audio_supported: true,
      native_playback_available: true,
      native_player: 'pw-play',
      missing_gstreamer_elements: [],
    });

    const user = userEvent.setup();
    const { container } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/openai/v1"
        autoWake
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="mms-tts-tur"
        t={translations.en}
        onStartService={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: translations.en.tts.synthesize }));

    await waitFor(() => {
      const audioEl = container.querySelector('audio');
      expect(audioEl).not.toBeNull();
      expect(audioEl?.getAttribute('src')).toBe('blob:http://127.0.0.1/clip-1');
    });
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('stops active native playback when unmounted mid-clip', async () => {
    tauriApiMock.getAudioPlaybackCapabilities.mockResolvedValue({
      webview_audio_supported: false,
      native_playback_available: true,
      native_player: 'pw-play',
      missing_gstreamer_elements: ['autoaudiosink'],
    });
    tauriApiMock.playAudioClip.mockImplementation(() => new Promise<void>(() => {}));

    const user = userEvent.setup();
    const { unmount } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/openai/v1"
        autoWake
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="mms-tts-tur"
        t={translations.en}
        onStartService={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: translations.en.tts.synthesize }));
    const playBtn = await screen.findByRole('button', { name: translations.en.tts.playAudio });
    await user.click(playBtn);
    await waitFor(() => {
      expect(tauriApiMock.playAudioClip).toHaveBeenCalledTimes(1);
    });

    unmount();
    expect(tauriApiMock.stopAudioClip).toHaveBeenCalledTimes(1);
  });
});
