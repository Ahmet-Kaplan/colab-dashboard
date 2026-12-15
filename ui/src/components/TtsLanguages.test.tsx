import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TtsPlayground } from './TtsPlayground';
import { MOCK_CATALOG } from '../api/mock';
import { translations } from '../i18n/translations';
import type { ServiceRuntimeState } from '../types/api';

const TTS_MODELS = MOCK_CATALOG.filter((m) => m.service === 'tts_tr');

const RUNNING_RUNTIME: ServiceRuntimeState = {
  service: 'tts_tr',
  status: 'running',
  session_name: 'colabdash-tts_tr',
  active_model_id: 'coqui-xtts-v2-tr',
  local_port: 18003,
  started_at: '2026-12-15T10:00:00Z',
  last_activity_at: '2026-12-15T10:00:00Z',
  error_message: null,
  tunnel_connected: true,
};

afterEach(() => {
  vi.restoreAllMocks();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
});

describe('TtsPlayground multilingual & per-engine language picker', () => {
  it('renders per-engine language picker with zero native selects and adapts languages/voices when switching models', async () => {
    const user = userEvent.setup();
    const onSelectModel = vi.fn();
    const t = translations.en;

    const { container } = render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={RUNNING_RUNTIME}
        models={TTS_MODELS}
        selectedModelId="coqui-xtts-v2-tr"
        t={t}
        onStartService={vi.fn()}
        onSelectModel={onSelectModel}
      />
    );

    expect(container.querySelectorAll('select')).toHaveLength(0);

    // Default model XTTS-v2 starts on Turkish ('tr') and Claribel Dervla
    const langTrigger = screen.getByRole('button', { name: t.tts.languageLabel });
    expect(langTrigger).toHaveTextContent('Turkish');
    expect(langTrigger).toHaveTextContent('TR');
    expect(screen.getByLabelText(t.tts.voiceLabel)).toHaveValue('Claribel Dervla');

    await user.click(screen.getByRole('button', { name: t.tts.modelLabel }));
    expect(screen.queryByRole('option', { name: /Kokoro-82M/i })).toBeNull();
    expect(screen.getByRole('option', {name: /F5-TTS Turkish/i})).toBeVisible();
    expect(screen.getByRole('option', {name: /mms-tts-tur/i})).toBeVisible();
    await user.keyboard('{Escape}');
    await user.click(langTrigger);
    await user.click(screen.getByRole('option', { name: /English *EN$/i }));
    await user.click(screen.getByRole('button', { name: t.tts.modelLabel }));
    expect(screen.queryByRole('option', {name: /F5-TTS Turkish/i})).toBeNull();
    await user.click(screen.getByRole('option', { name: /Kokoro-82M/i }));
    expect(onSelectModel).toHaveBeenCalledWith('kokoro-82m');
    expect(screen.getByLabelText(t.tts.voiceLabel)).toHaveValue('af_heart');
    await user.click(langTrigger);
    // Selecting French updates voice automatically to ff_siwis
    await user.click(screen.getByRole('option', { name: /French/i }));
    expect(screen.getByLabelText(t.tts.voiceLabel)).toHaveValue('ff_siwis');
    expect((screen.getByLabelText(t.tts.textLabel) as HTMLTextAreaElement).value).toContain('Bonjour');

    // Switching to Qwen3-TTS 1.7B keeps French (supported!) and sets voice to Ryan
    await user.click(screen.getByRole('button', { name: t.tts.modelLabel }));
    await user.click(screen.getByRole('option', { name: /Qwen3-TTS 1\.7B/i }));
    expect(screen.getByRole('button', { name: t.tts.languageLabel })).toHaveTextContent('French');
    expect(screen.getByLabelText(t.tts.voiceLabel)).toHaveValue('Ryan');
  });

  it('validates missing reference audio on F5-TTS engines without calling the API (TR & EN)', async () => {
    const user = userEvent.setup();
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    const t = translations.tr;

    render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={RUNNING_RUNTIME}
        models={TTS_MODELS}
        selectedModelId="f5-tts-turkish"
        t={t}
        onStartService={vi.fn()}
      />
    );

    expect(screen.getByRole('button', {name: t.tts.languageLabel})).toHaveTextContent('Türkçe');
    await user.click(screen.getByRole('button', { name: t.tts.synthesize }));
    expect(screen.getByRole('alert')).toHaveTextContent(t.tts.refAudioRequired);
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it('requires an explicit compatible selection after changing away from a Turkish checkpoint', async () => {
    const user = userEvent.setup();
    const t = translations.en;
    const onSelect = vi.fn();
    const start = vi.fn();
    const props = { apiBaseUrl: '/v1', runtime: RUNNING_RUNTIME, models: TTS_MODELS,
      selectedModelId: 'f5-tts-turkish', t, autoWake: true, onSelectModel: onSelect, onStartService: start };
    const { rerender } = render(<TtsPlayground {...props} />);
    await user.click(screen.getByRole('button', { name: t.tts.languageLabel }));
    await user.click(screen.getByRole('option', { name: /German/i }));
    rerender(<TtsPlayground {...props} models={[...TTS_MODELS]} />);
    expect(screen.getByRole('button', {name: t.tts.synthesize})).toBeDisabled();
    expect(screen.getByText(t.models.pickModel)).toBeVisible();
    expect(start).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: t.tts.modelLabel }));
    expect(screen.getByRole('option', { name: /de_DE-thorsten-medium/ })).toBeVisible();
    await user.click(screen.getByRole('option', { name: /mms-tts-deu/ }));
    expect(onSelect).toHaveBeenCalledWith('mms-tts-tur');
    expect(screen.getByLabelText(t.tts.voiceLabel)).toHaveValue('mms-deu');
  });

  it('sends selected language and voice to /audio/speech in Tauri mode and shows language in clip history', async () => {
    const user = userEvent.setup();
    const t = translations.en;
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const createUrlSpy = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:mock-audio');
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(new Uint8Array([82, 73, 70, 70]), {
        status: 200,
        headers: { 'Content-Type': 'audio/wav' },
      })
    );

    render(
      <TtsPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        apiKey="sk-test"
        autoWake={true}
        runtime={RUNNING_RUNTIME}
        models={TTS_MODELS}
        selectedModelId="coqui-xtts-v2-tr"
        t={t}
        onStartService={vi.fn()}
      />
    );

    // Pick German on XTTS-v2
    await user.click(screen.getByRole('button', { name: t.tts.languageLabel }));
    await user.click(screen.getByRole('option', { name: /German/i }));

    const textarea = screen.getByLabelText(t.tts.textLabel);
    await user.clear(textarea);
    await user.type(textarea, 'Guten Tag aus Colab!');

    await user.click(screen.getByRole('button', { name: t.tts.synthesize }));

    await waitFor(() => expect(fetchSpy).toHaveBeenCalledTimes(1));
    const [url, init] = fetchSpy.mock.calls[0];
    expect(url).toBe('http://127.0.0.1:8765/v1/audio/speech');
    const payload = JSON.parse(String(init?.body));
    expect(payload).toMatchObject({
      model: 'coqui-xtts-v2-tr',
      language: 'de',
      voice: 'Claribel Dervla',
      input: 'Guten Tag aus Colab!',
      response_format: 'wav',
    });

    await waitFor(() => expect(createUrlSpy).toHaveBeenCalled());
    expect(screen.getByText(/coqui-xtts-v2-tr/)).toBeInTheDocument();
    expect(screen.getByText(/DE · Claribel Dervla/)).toBeInTheDocument();
  });
});
