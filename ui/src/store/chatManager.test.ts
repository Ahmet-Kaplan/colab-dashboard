import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessageRecord, ChatThread } from '../types/api';

const { mockThreads, tauriApiMock } = vi.hoisted(() => {
  const mockThreads: ChatThread[] = [];
  const tauriApiMock = {
    isTauriEnv: vi.fn(() => true),
    listChats: vi.fn(async () => structuredClone(mockThreads)),
    createChat: vi.fn(async (params?: { title?: string | null; modelId?: string | null; systemPrompt?: string | null }) => {
      const now = '2026-11-29T09:00:00Z';
      const thread: ChatThread = {
        id: `chat-${mockThreads.length + 1}`,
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
    buildAuthHeaders: vi.fn((apiKey?: string | null) => ({
      'Content-Type': 'application/json',
      ...(apiKey ? { Authorization: `Bearer ${apiKey}` } : {}),
    })),
  };
  return { mockThreads, tauriApiMock };
});

vi.mock('../api/tauri', () => tauriApiMock);

import { buildApiMessages, chatManager } from './chatManager';

function msg(
  id: string,
  role: 'user' | 'assistant' | 'system',
  content: string,
  extra: Partial<ChatMessageRecord> = {}
): ChatMessageRecord {
  return {
    id,
    role,
    content,
    images: [],
    timestamp: '2026-11-29T09:00:00Z',
    error: null,
    ...extra,
  };
}

function makeSseStream(chunks: string[]): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(encoder.encode(chunk));
      }
      controller.close();
    },
  });
}

describe('buildApiMessages', () => {
  it('prepends trimmed system_prompt only when non-empty and filters failed or empty assistant messages', () => {
    const messages = buildApiMessages({
      system_prompt: '  Be concise and direct.  ',
      messages: [
        msg('m1', 'user', 'My favorite color is cobalt.'),
        msg('m2', 'assistant', 'Error: HTTP 502: {"error":{"code":"auto_wake_failed"}}', {
          error: 'HTTP 502',
        }),
        msg('m3', 'assistant', '   '),
        msg('m4', 'user', 'What is my favorite color?'),
        msg('m5', 'assistant', 'Your favorite color is cobalt.'),
        msg('m6', 'user', 'Great, remember that.'),
      ],
    });

    expect(messages).toEqual([
      { role: 'system', content: 'Be concise and direct.' },
      {
        role: 'user',
        content: 'My favorite color is cobalt.\n\nWhat is my favorite color?',
      },
      { role: 'assistant', content: 'Your favorite color is cobalt.' },
      { role: 'user', content: 'Great, remember that.' },
    ]);

    const noSystem = buildApiMessages({
      system_prompt: '   ',
      messages: [msg('u1', 'user', 'hello')],
    });
    expect(noSystem).toEqual([{ role: 'user', content: 'hello' }]);
  });

  it('prunes older images beyond the latest 2 image turns and strips images when supportsVision is false', () => {
    const thread = {
      system_prompt: '',
      messages: [
        msg('u1', 'user', '', { images: ['data:image/png;base64,OLD_IMG'] }),
        msg('a1', 'assistant', 'Saw old image'),
        msg('u2', 'user', 'Second image', { images: ['data:image/png;base64,MID_IMG'] }),
        msg('a2', 'assistant', 'Saw second image'),
        msg('u3', 'user', 'Current image', { images: ['data:image/png;base64,NEW_IMG'] }),
      ],
    };

    const visionMsgs = buildApiMessages(thread, true);
    expect(visionMsgs).toEqual([
      { role: 'user', content: '[image]' },
      { role: 'assistant', content: 'Saw old image' },
      {
        role: 'user',
        content: [
          { type: 'text', text: 'Second image' },
          { type: 'image_url', image_url: { url: 'data:image/png;base64,MID_IMG' } },
        ],
      },
      { role: 'assistant', content: 'Saw second image' },
      {
        role: 'user',
        content: [
          { type: 'text', text: 'Current image' },
          { type: 'image_url', image_url: { url: 'data:image/png;base64,NEW_IMG' } },
        ],
      },
    ]);

    const textOnlyMsgs = buildApiMessages(thread, false);
    expect(textOnlyMsgs).toEqual([
      { role: 'user', content: '[image]' },
      { role: 'assistant', content: 'Saw old image' },
      { role: 'user', content: 'Second image' },
      { role: 'assistant', content: 'Saw second image' },
      { role: 'user', content: 'Current image' },
    ]);
  });
});

describe('chatManager multi-turn persistence and error/abort handling', () => {
  beforeEach(() => {
    mockThreads.length = 0;
    vi.clearAllMocks();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('sends temperature/max_tokens and excludes failed 502 turns on subsequent requests', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Multi-turn');
    await chatManager.updateThreadMeta(thread.id, {
      system_prompt: 'Answer plainly.',
      temperature: 0.4,
      max_tokens: 1024,
    });

    const fetchMock = vi
      .fn()
      // Turn 1: HTTP 502 error
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ error: { code: 'auto_wake_failed' } }), {
          status: 502,
          headers: { 'content-type': 'application/json' },
        })
      )
      // Turn 2: HTTP 200 JSON reply
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: '42 is noted.' } }],
          }),
          {
            status: 200,
            headers: { 'content-type': 'application/json' },
          }
        )
      )
      // Turn 3: HTTP 200 JSON reply
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: 'Your code is 42.' } }],
          }),
          {
            status: 200,
            headers: { 'content-type': 'application/json' },
          }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Remember code 42.',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      apiKey: 'secret-key',
      fallbackModelId: 'qwen25-vl-7b',
      supportsVision: true,
    });

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Acknowledge code 42.',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      apiKey: 'secret-key',
      fallbackModelId: 'qwen25-vl-7b',
      supportsVision: true,
    });

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'What is my code?',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      apiKey: 'secret-key',
      fallbackModelId: 'qwen25-vl-7b',
      supportsVision: true,
    });

    expect(fetchMock).toHaveBeenCalledTimes(3);
    const body3 = JSON.parse(fetchMock.mock.calls[2][1].body as string);
    expect(body3.temperature).toBe(0.4);
    expect(body3.max_tokens).toBe(1024);
    expect(body3.messages).toEqual([
      { role: 'system', content: 'Answer plainly.' },
      { role: 'user', content: 'Remember code 42.\n\nAcknowledge code 42.' },
      { role: 'assistant', content: '42 is noted.' },
      { role: 'user', content: 'What is my code?' },
    ]);
    expect(JSON.stringify(body3.messages)).not.toContain('auto_wake_failed');
  });

  it('marks aborted streams with m.error so partial aborted replies do not pollute future turns', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Abort test');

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
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: 'Clean reply.' } }],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    const pending = chatManager.sendMessage({
      threadId: thread.id,
      text: 'First interrupted question',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    chatManager.abortStream(thread.id);
    await pending;

    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const abortedAssistant = updated.messages[updated.messages.length - 1];
    expect(abortedAssistant.role).toBe('assistant');
    expect(abortedAssistant.error).not.toBeNull();

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Second clean question',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const body2 = JSON.parse(fetchMock.mock.calls[1][1].body as string);
    expect(body2.messages).toEqual([
      {
        role: 'user',
        content: 'First interrupted question\n\nSecond clean question',
      },
    ]);
  });

  it('marks mid-stream SSE error chunks with m.error and excludes partial output from future turns', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'SSE Error');

    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(
          makeSseStream([
            'data: {"choices":[{"index":0,"delta":{"content":"Partial "}}]}\n\n',
            'data: {"error":{"message":"CUDA out of memory","type":"server_error"},"choices":[{"index":0,"delta":{},"finish_reason":"error"}]}\n\n',
            'data: [DONE]\n\n',
          ]),
          { status: 200, headers: { 'content-type': 'text/event-stream' } }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: 'Recovered cleanly.' } }],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Trigger mid-stream OOM',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const afterOom = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const failedAssistant = afterOom.messages[afterOom.messages.length - 1];
    expect(failedAssistant.role).toBe('assistant');
    expect(failedAssistant.error).toBe('CUDA out of memory');
    expect(failedAssistant.content).toContain('CUDA out of memory');

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Follow-up after OOM',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const body2 = JSON.parse(fetchMock.mock.calls[1][1].body as string);
    expect(body2.messages).toEqual([
      {
        role: 'user',
        content: 'Trigger mid-stream OOM\n\nFollow-up after OOM',
      },
    ]);
    expect(JSON.stringify(body2.messages)).not.toContain('Partial');
    expect(JSON.stringify(body2.messages)).not.toContain('CUDA out of memory');
  });

  it('sets m.error when stream abort races the final chunk before reader closes cleanly', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'End-of-stream abort');
    const encoder = new TextEncoder();
    let step = 0;

    const racingStream = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (step === 0) {
          step += 1;
          controller.enqueue(
            encoder.encode('data: {"choices":[{"index":0,"delta":{"content":"Final"}}]}\n\n')
          );
          return;
        }
        chatManager.abortStream(thread.id);
        controller.close();
      },
    });

    const fetchMock = vi.fn().mockResolvedValueOnce(
      new Response(racingStream, {
        status: 200,
        headers: { 'content-type': 'text/event-stream' },
      })
    );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Race final chunk abort',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const assistant = updated.messages[updated.messages.length - 1];
    expect(assistant.content).toBe('Final');
    expect(assistant.error).toBe('Stream aborted by user');
  });

  it('assigns unique message IDs within the same millisecond without overwriting prior turns (Edge Bug A)', async () => {
    vi.spyOn(Date, 'now').mockReturnValue(1_700_000_000_000);
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Same ms IDs');

    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ error: { message: 'Turn 1 failed' } }), {
          status: 500,
          headers: { 'content-type': 'application/json' },
        })
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: 'Turn 2 ok' } }],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Turn 1',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Turn 2',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const users = updated.messages.filter((m) => m.role === 'user');
    const assistants = updated.messages.filter((m) => m.role === 'assistant');
    expect(users).toHaveLength(2);
    expect(users[0].id).not.toBe(users[1].id);
    expect(assistants).toHaveLength(2);
    expect(assistants[0].id).not.toBe(assistants[1].id);
    expect(assistants[0].error).toContain('HTTP 500');
    expect(assistants[1].content).toBe('Turn 2 ok');
    expect(assistants[1].error).toBeNull();
  });

  it('flushes final SSE buffer line without trailing newline at EOF (Edge Bug B)', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'EOF flush');

    const fetchMock = vi.fn().mockResolvedValueOnce(
      new Response(
        makeSseStream([
          'data: {"choices":[{"index":0,"delta":{"content":"Partial "}}]}\n\n',
          'data: {"error":{"message":"OOM without newline"}}',
        ]),
        { status: 200, headers: { 'content-type': 'text/event-stream' } }
      )
    );
    vi.stubGlobal('fetch', fetchMock);

    await chatManager.sendMessage({
      threadId: thread.id,
      text: 'Trigger EOF error without newline',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const assistant = updated.messages[updated.messages.length - 1];
    expect(assistant.error).toBe('OOM without newline');
    expect(assistant.content).toBe('OOM without newline');
  });

  it('does not wipe Turn 2 streaming state when aborted Turn 1 settles asynchronously (Edge Bug C)', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Abort resend race');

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
              setTimeout(() => reject(new DOMException('Aborted', 'AbortError')), 15);
            });
          })
      )
      .mockImplementationOnce(() => turn2Promise);
    vi.stubGlobal('fetch', fetchMock);

    const turn1 = chatManager.sendMessage({
      threadId: thread.id,
      text: 'Turn 1 slow abort',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    chatManager.abortStream(thread.id);

    const turn2 = chatManager.sendMessage({
      threadId: thread.id,
      text: 'Turn 2 immediate resend',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    await turn1;
    expect(chatManager.getSnapshot().streamingIds).toContain(thread.id);

    resolveTurn2(
      new Response(
        JSON.stringify({
          choices: [{ message: { role: 'assistant', content: 'Turn 2 succeeded' } }],
        }),
        { status: 200, headers: { 'content-type': 'application/json' } }
      )
    );
    await turn2;

    expect(chatManager.getSnapshot().streamingIds).not.toContain(thread.id);
    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const assistants = updated.messages.filter((m) => m.role === 'assistant');
    expect(assistants).toHaveLength(2);
    expect(assistants[0].error).toBe('Stream aborted by user');
    expect(assistants[1].content).toBe('Turn 2 succeeded');
    expect(assistants[1].error).toBeNull();
  });
  it('does not resurrect a deleted thread when its aborted stream persists in finally', async () => {
    const keep = await chatManager.createNewThread('qwen25-vl-7b', 'Keep me');
    const doomed = await chatManager.createNewThread('qwen25-vl-7b', 'Delete me');

    const fetchMock = vi.fn().mockImplementationOnce(
      (_url: string, init: RequestInit) =>
        new Promise((_resolve, reject) => {
          init.signal?.addEventListener('abort', () => {
            reject(new DOMException('Aborted', 'AbortError'));
          });
        })
    );
    vi.stubGlobal('fetch', fetchMock);

    const pending = chatManager.sendMessage({
      threadId: doomed.id,
      text: 'Streaming when deleted',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });

    await chatManager.deleteThread(doomed.id, 'qwen25-vl-7b', 'Untitled');
    await pending;

    // Persisted store (what list_chats returns on next launch) must not contain the deleted chat.
    expect(mockThreads.map((t) => t.id)).not.toContain(doomed.id);
    expect(tauriApiMock.saveChat.mock.calls.map(([c]) => c.id)).not.toContain(doomed.id);
    expect(chatManager.getSnapshot().threads.map((t) => t.id)).not.toContain(doomed.id);
    expect(chatManager.getSnapshot().threads.map((t) => t.id)).toContain(keep.id);
  });

  it('keeps streamed reasoning when the stream is aborted mid-read', async () => {
    const thread = await chatManager.createNewThread('qwen25-vl-7b', 'Abort reasoning');
    const encoder = new TextEncoder();
    let streamCtrl!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        streamCtrl = c;
        c.enqueue(
          encoder.encode(
            'data: {"choices":[{"delta":{"reasoning_content":"thinking hard"}}]}\n\n' +
              'data: {"choices":[{"delta":{"content":"partial"}}]}\n\n'
          )
        );
      },
    });
    const fetchMock = vi.fn().mockImplementationOnce((_url: string, init: RequestInit) => {
      init.signal?.addEventListener('abort', () => {
        streamCtrl.error(new DOMException('Aborted', 'AbortError'));
      });
      return Promise.resolve(
        new Response(body, { status: 200, headers: { 'content-type': 'text/event-stream' } })
      );
    });
    vi.stubGlobal('fetch', fetchMock);

    const pending = chatManager.sendMessage({
      threadId: thread.id,
      text: 'Think then abort',
      apiBaseUrl: 'http://127.0.0.1:8765/v1',
      fallbackModelId: 'qwen25-vl-7b',
    });
    await vi.waitFor(() => {
      const t = chatManager.getSnapshot().threads.find((x) => x.id === thread.id)!;
      expect(t.messages[t.messages.length - 1].content).toBe('partial');
    });
    chatManager.abortStream(thread.id);
    await pending;

    const updated = chatManager.getSnapshot().threads.find((t) => t.id === thread.id)!;
    const last = updated.messages[updated.messages.length - 1];
    expect(last.error).toBe('Stream aborted by user');
    expect(last.content).toBe('partial');
    expect(last.reasoning).toBe('thinking hard');
  });
});
