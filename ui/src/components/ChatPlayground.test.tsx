import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatThread, ModelEntry, ServiceRuntimeState } from '../types/api';

const { mockThreads, tauriApiMock } = vi.hoisted(() => {
  const mockThreads: ChatThread[] = [];
  const tauriApiMock = {
    isTauriEnv: vi.fn(() => true),
    listChats: vi.fn(async () => structuredClone(mockThreads)),
    createChat: vi.fn(async (params?: { title?: string | null; modelId?: string | null; systemPrompt?: string | null }) => {
      const now = '2026-11-29T09:00:00Z';
      const thread: ChatThread = {
        id: `ui-chat-${mockThreads.length + 1}`,
        title: params?.title || 'New Chat',
        model_id: params?.modelId ?? null,
        system_prompt: params?.systemPrompt ?? '',
        temperature: null,
        max_tokens: null,
        created_at: now,
        updated_at: now,
        messages: [],
      };
      mockThreads.unshift(thread);
      return structuredClone(thread);
    }),
    saveChat: vi.fn(async (chat: ChatThread) => {
      const idx = mockThreads.findIndex((t) => t.id === chat.id);
      if (idx >= 0) mockThreads[idx] = structuredClone(chat);
      else mockThreads.unshift(structuredClone(chat));
      return structuredClone(chat);
    }),
    renameChat: vi.fn(async (id: string, title: string) => {
      const found = mockThreads.find((t) => t.id === id);
      if (!found) throw new Error('not found');
      found.title = title;
      return structuredClone(found);
    }),
    deleteChat: vi.fn(async (id: string) => {
      const idx = mockThreads.findIndex((t) => t.id === id);
      if (idx >= 0) mockThreads.splice(idx, 1);
      return structuredClone(mockThreads);
    }),
    buildAuthHeaders: vi.fn(() => ({ 'Content-Type': 'application/json' })),
  };
  return { mockThreads, tauriApiMock };
});

vi.mock('../api/tauri', () => tauriApiMock);

import { ChatPlayground } from './ChatPlayground';
import { translations } from '../i18n/translations';
import { chatManager } from '../store/chatManager';

function makeRuntime(): ServiceRuntimeState {
  return {
    service: 'qwen_vl',
    status: 'running',
    session_name: 'colabdash-qwen_vl',
    active_model_id: 'qwen25-vl-7b',
    local_port: 18001,
    started_at: '2026-11-29T09:00:00Z',
    last_activity_at: '2026-11-29T09:00:00Z',
    error_message: null,
    tunnel_connected: true,
  };
}

function makeModels(): ModelEntry[] {
  return [
    {
      id: 'qwen25-vl-7b',
      service: 'qwen_vl',
      name: 'Qwen 2.5 VL 7B',
      hf_repo: 'Qwen/Qwen2.5-VL-7B-Instruct',
      recommended_gpu: 'T4',
      vram_gb: 8,
      description_en: 'Vision model',
      description_tr: 'Gorsel model',
      supports_vision: true,
      supports_voice_clone: false,
      default_voice: null,
      requires_hf_token: false,
      custom_allowed: true,
      is_custom: false,
    },
    {
      id: 'qwen25-7b-text',
      service: 'qwen_vl',
      name: 'Qwen 2.5 7B Text Only',
      hf_repo: 'Qwen/Qwen2.5-7B-Instruct',
      recommended_gpu: 'T4',
      vram_gb: 6,
      description_en: 'Text model',
      description_tr: 'Metin modeli',
      supports_vision: false,
      supports_voice_clone: false,
      default_voice: null,
      requires_hf_token: false,
      custom_allowed: true,
      is_custom: false,
    },
  ];
}

describe('ChatPlayground', () => {
  const t = translations.en;

  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
    mockThreads.length = 0;
    vi.clearAllMocks();
  });

  it('empty chat explains the first step and, when asleep, the wake-up cost', async () => {
    await chatManager.createNewThread('qwen25-7b-text', 'Empty Thread');
    const { rerender } = render(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={{ ...makeRuntime(), status: 'sleeping' }}
        models={makeModels()}
        selectedModelId="qwen25-7b-text"
        t={t}
        onStartService={vi.fn()}
      />
    );
    expect(await screen.findByText(t.chat.emptyTitle)).toBeInTheDocument();
    expect(screen.getByText(t.chat.emptyWakeHint)).toBeInTheDocument();
    // The message box and the icon-only buttons have names, not just placeholders or tooltips.
    expect(screen.getByRole('textbox', { name: t.chat.messageLabel })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: t.chat.attachImage })).toBeInTheDocument();

    rerender(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="qwen25-7b-text"
        t={t}
        onStartService={vi.fn()}
      />
    );
    expect(screen.queryByText(t.chat.emptyWakeHint)).toBeNull();
  });

  it('keeps tour/E2E selectors intact, renders settings bar controls, and marks error bubbles', async () => {
    const user = userEvent.setup();
    const thread = await chatManager.createNewThread('qwen25-7b-text', 'Test Thread');
    await chatManager.updateThreadMeta(thread.id, {
      system_prompt: 'Initial prompt',
      temperature: 0.7,
      max_tokens: 2048,
    });
    const spySend = vi.spyOn(chatManager, 'sendMessage').mockResolvedValue(undefined);

    const { container } = render(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="qwen25-7b-text"
        t={t}
        onStartService={vi.fn()}
      />
    );

    // Tour & E2E selectors preserved
    expect(container.querySelector('[data-tour="chat-threads"]')).not.toBeNull();
    expect(container.querySelector('[data-tour="chat-model-select"]')).not.toBeNull();
    expect(container.querySelector('[data-tour="chat-composer"]')).not.toBeNull();
    expect(container.querySelectorAll('div.chat-composer textarea.textarea')).toHaveLength(1);
    expect(container.querySelector('div.chat-composer button.btn-primary')).not.toBeNull();

    // Open system/settings bar
    await user.click(screen.getByRole('button', { name: t.chat.systemPromptToggle }));
    expect(container.querySelector('.chat-settings-bar')).not.toBeNull();
    // Ensure system prompt uses <input> rather than <textarea>
    expect(container.querySelectorAll('textarea')).toHaveLength(1);

    const sysInput = screen.getByPlaceholderText(t.chat.systemPrompt);
    expect(sysInput).toHaveValue('Initial prompt');

    const tempSlider = screen.getByLabelText(t.chat.temperature) as HTMLInputElement;
    fireEvent.change(tempSlider, { target: { value: '0.3' } });

    const maxTokensInput = screen.getByLabelText(t.chat.maxTokens) as HTMLInputElement;
    fireEvent.change(maxTokensInput, { target: { value: '4096' } });

    await waitFor(() => {
      const latest = chatManager.getSnapshot().threads.find((th) => th.id === thread.id)!;
      expect(latest.temperature).toBe(0.3);
      expect(latest.max_tokens).toBe(4096);
    });

    // Send message passes supportsVision=false for text-only model
    const composer = container.querySelector('div.chat-composer textarea.textarea') as HTMLTextAreaElement;
    await user.type(composer, 'Hello again');
    await user.click(container.querySelector('div.chat-composer button.btn-primary') as HTMLButtonElement);

    expect(spySend).toHaveBeenCalledWith(
      expect.objectContaining({
        threadId: thread.id,
        text: 'Hello again',
        supportsVision: false,
      })
    );
    spySend.mockRestore();
  });

  it('adds error class to errored assistant bubbles while preserving div.chat-bubble.assistant', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Error Bubble');
    const fetchMock = vi.fn().mockResolvedValueOnce(
      new Response('upstream failed', { status: 502 })
    );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Trigger error',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const { container } = render(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="qwen25-vl-7b"
        t={t}
        onStartService={vi.fn()}
      />
    );

    const errBubble = container.querySelector('div.chat-bubble.assistant.error');
    expect(errBubble).not.toBeNull();
    expect(errBubble?.textContent).toContain('HTTP 502');
    vi.unstubAllGlobals();
  });

  it('shows m.error fallback on aborted empty bubbles and does not render streaming text on them during later turns', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Aborted Empty Bubble');
    let resolveTurn2!: (resp: Response) => void;
    const turn2Promise = new Promise<Response>((resolve) => {
      resolveTurn2 = resolve;
    });

    const fetchMock = vi
      .fn()
      .mockImplementationOnce(
        (_url: string, init: RequestInit) =>
          new Promise((_resolve, reject) => {
            init.signal?.addEventListener('abort', () => {
              reject(new DOMException('Aborted', 'AbortError'));
            });
          })
      )
      .mockImplementationOnce(() => turn2Promise);
    vi.stubGlobal('fetch', fetchMock);

    const turn1 = chatManager.sendMessage({
      threadId: thread.id,
      text: 'First prompt',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });
    chatManager.abortStream(thread.id);
    await turn1;

    const { container } = render(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="qwen25-vl-7b"
        t={t}
        onStartService={vi.fn()}
      />
    );

    const idleBubbles = container.querySelectorAll('div.chat-bubble.assistant');
    expect(idleBubbles).toHaveLength(1);
    expect(idleBubbles[0].className).toContain('error');
    expect(idleBubbles[0].textContent).toBe('Stream aborted by user');

    const turn2 = chatManager.sendMessage({
      threadId: thread.id,
      text: 'Second prompt',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    await waitFor(() => {
      expect(container.querySelectorAll('div.chat-bubble.assistant')).toHaveLength(2);
    });

    const streamingBubbles = container.querySelectorAll('div.chat-bubble.assistant');
    expect(streamingBubbles[0].className).toContain('error');
    expect(streamingBubbles[0].textContent).toBe('Stream aborted by user');
    expect(streamingBubbles[0].textContent).not.toBe(t.chat.streaming);
    expect(streamingBubbles[1].textContent).toBe(t.chat.streaming);

    resolveTurn2(
      new Response(
        JSON.stringify({
          choices: [{ message: { role: 'assistant', content: 'Turn 2 ok' } }],
        }),
        { status: 200, headers: { 'content-type': 'application/json' } }
      )
    );
    await turn2;
    vi.unstubAllGlobals();
  });

  it('allows clearing and typing max_tokens without premature keystroke clamping and clamps on blur/Enter', async () => {
    const user = userEvent.setup();
    const thread = await chatManager.createNewThread('qwen25-7b-text', 'Max Tokens Draft');
    await chatManager.updateThreadMeta(thread.id, { max_tokens: 2048 });

    render(
      <ChatPlayground
        apiBaseUrl="http://127.0.0.1:8765/v1"
        autoWake={true}
        runtime={makeRuntime()}
        models={makeModels()}
        selectedModelId="qwen25-7b-text"
        t={t}
        onStartService={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: t.chat.systemPromptToggle }));
    const maxInput = screen.getByLabelText(t.chat.maxTokens) as HTMLInputElement;
    expect(maxInput.value).toBe('2048');

    await user.clear(maxInput);
    expect(maxInput.value).toBe('');

    await user.type(maxInput, '512');
    expect(maxInput.value).toBe('512');
    await waitFor(() => {
      const latest = chatManager.getSnapshot().threads.find((th) => th.id === thread.id)!;
      expect(latest.max_tokens).toBe(512);
    });

    await user.clear(maxInput);
    await user.type(maxInput, '12');
    expect(maxInput.value).toBe('12');
    fireEvent.blur(maxInput);
    expect(maxInput.value).toBe('64');
    await waitFor(() => {
      const latest = chatManager.getSnapshot().threads.find((th) => th.id === thread.id)!;
      expect(latest.max_tokens).toBe(64);
    });

    await user.clear(maxInput);
    await user.type(maxInput, '99999{Enter}');
    expect(maxInput.value).toBe('16384');
    await waitFor(() => {
      const latest = chatManager.getSnapshot().threads.find((th) => th.id === thread.id)!;
      expect(latest.max_tokens).toBe(16384);
    });

    await user.clear(maxInput);
    expect(maxInput.value).toBe('');
    fireEvent.blur(maxInput);
    expect(maxInput.value).toBe('16384');
  });
});
