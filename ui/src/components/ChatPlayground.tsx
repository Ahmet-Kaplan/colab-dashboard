import React, { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import {
  Check,
  ImagePlus,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  Pencil,
  Plus,
  Send,
  SlidersHorizontal,
  Square,
  Trash2,
  X,
} from 'lucide-react';
import type { ChatThread, DriveConnectionState, ModelEntry, ServiceRuntimeState } from '../types/api';
import type { Translations } from '../i18n/translations';
import { chatManager } from '../store/chatManager';
import { formatUserError } from '../i18n/errorMessages';
import { DarkSelect, type DarkSelectOption } from './DarkSelect';
import { WakeStatusCard } from './WakeStatusCard';
import { formatNumber } from '../lib/format';

const CHAT_WINDOW_STEP = 60;

interface ChatMessageBubbleProps {
  message: ChatThread['messages'][number];
  isStreamingTarget: boolean;
  thinkingLabel: string;
  streamingLabel: string;
}

const ChatMessageBubble = React.memo<ChatMessageBubbleProps>(
  ({ message, isStreamingTarget, thinkingLabel, streamingLabel }) => (
    <div className={`chat-bubble ${message.role}${message.error ? ' error' : ''}`}>
      {message.images.map((img, i) => (
        <img key={i} src={img} alt="attachment" />
      ))}
      {message.role === 'assistant' && message.reasoning && (
        <details className="think-box" open={isStreamingTarget && !message.content}>
          <summary className="think-summary">{thinkingLabel}</summary>
          <div className="think-content">{message.reasoning}</div>
        </details>
      )}
      {message.content ||
        (message.error
          ? message.error
          : isStreamingTarget && !message.reasoning
            ? streamingLabel
            : '')}
    </div>
  )
);
ChatMessageBubble.displayName = 'ChatMessageBubble';

interface ChatPlaygroundProps {
  apiBaseUrl: string;
  apiKey?: string | null;
  autoWake: boolean;
  runtime: ServiceRuntimeState;
  models: ModelEntry[];
  selectedModelId: string;
  driveState?: DriveConnectionState;
  onConfirmDriveAuth?: () => Promise<DriveConnectionState | void>;
  pendingPrompt?: { text: string; token: number } | null;
  onPendingPromptConsumed?: () => void;
  t: Translations;
  onStartService: () => void;
  /** Remembers the picked model as the service's selected model (saved in the app config). */
  onSelectModel?: (modelId: string) => void;
}

export const ChatPlayground: React.FC<ChatPlaygroundProps> = ({
  apiBaseUrl,
  apiKey,
  autoWake,
  runtime,
  models,
  selectedModelId,
  driveState,
  onConfirmDriveAuth,
  pendingPrompt,
  onPendingPromptConsumed,
  t,
  onStartService,
  onSelectModel,
}) => {
  const store = useSyncExternalStore(chatManager.subscribe, chatManager.getSnapshot);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [showSystemPrompt, setShowSystemPrompt] = useState(false);
  const [input, setInput] = useState('');
  const [imageDataUrl, setImageDataUrl] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState('');
  const [visibleMsgCount, setVisibleMsgCount] = useState(CHAT_WINDOW_STEP);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const messagesEndRef = useRef<HTMLDivElement | null>(null);
  const lastConsumedTokenRef = useRef<number | null>(null);

  useEffect(() => {
    void chatManager.ensureInitialized(selectedModelId, t.chat.untitledChat);
  }, [selectedModelId, t.chat.untitledChat]);

  const activeThread =
    store.threads.find((th) => th.id === store.activeThreadId) ?? store.threads[0] ?? null;

  const isActiveStreaming = activeThread
    ? store.streamingIds.includes(activeThread.id)
    : false;

  const [maxTokensDraft, setMaxTokensDraft] = useState<string>(
    String(activeThread?.max_tokens ?? 2048)
  );

  useEffect(() => {
    setMaxTokensDraft(String(activeThread?.max_tokens ?? 2048));
  }, [activeThread?.id, activeThread?.max_tokens]);

  useEffect(() => {
    setVisibleMsgCount(CHAT_WINDOW_STEP);
  }, [activeThread?.id]);

  const threadMessages = activeThread?.messages;
  const allMessages = useMemo(() => threadMessages ?? [], [threadMessages]);
  const visibleMessages = useMemo(() => {
    if (allMessages.length <= visibleMsgCount) return allMessages;
    return allMessages.slice(allMessages.length - visibleMsgCount);
  }, [allMessages, visibleMsgCount]);
  const hiddenMessageCount = Math.max(0, allMessages.length - visibleMessages.length);

  const commitMaxTokens = () => {
    if (!activeThread) return;
    const trimmed = maxTokensDraft.trim();
    if (!trimmed) {
      setMaxTokensDraft(String(activeThread.max_tokens ?? 2048));
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) {
      setMaxTokensDraft(String(activeThread.max_tokens ?? 2048));
      return;
    }
    const clamped = Math.min(16384, Math.max(64, Math.round(parsed)));
    setMaxTokensDraft(String(clamped));
    if (clamped !== (activeThread.max_tokens ?? 2048)) {
      void chatManager.updateThreadMeta(activeThread.id, { max_tokens: clamped });
    }
  };

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [activeThread?.id, activeThread?.messages.length, isActiveStreaming]);

  const modelOptions: DarkSelectOption[] = models.map((m) => ({
    value: m.id,
    label: m.name,
    badge: m.recommended_gpu,
  }));

  const rawModelId = activeThread?.model_id || selectedModelId;
  const resolvedModel =
    models.find((m) => m.id === rawModelId) ??
    models.find((m) => m.id === selectedModelId) ??
    models[0];
  const currentModelId = resolvedModel?.id ?? selectedModelId;
  const selectedModel = resolvedModel;

  const loadImageFile = (file: File) => {
    if (!file.type.startsWith('image/')) return;
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        setImageDataUrl(reader.result);
      }
    };
    reader.readAsDataURL(file);
  };

  const handleDrop = (e: React.DragEvent) => {
    e.preventDefault();
    setDragOver(false);
    const file = e.dataTransfer.files?.[0];
    if (file) loadImageFile(file);
  };

  const handleSend = async (overrideText?: string | unknown) => {
    if (!activeThread || isActiveStreaming) return;
    const hasOverride = typeof overrideText === 'string';
    const trimmed = (hasOverride ? overrideText : input).trim();
    if (!trimmed && !imageDataUrl) return;
    const img = hasOverride ? null : imageDataUrl;
    if (!hasOverride) {
      setInput('');
      setImageDataUrl(null);
    }
    void chatManager.sendMessage({
      threadId: activeThread.id,
      text: trimmed,
      imageDataUrl: img,
      apiBaseUrl,
      apiKey,
      fallbackModelId: currentModelId,
      supportsVision: selectedModel?.supports_vision ?? true,
      stoppedText: t.chat.stopped,
      formatError: (err) => formatUserError(err, t),
    });
  };

  useEffect(() => {
    if (!pendingPrompt || !pendingPrompt.text.trim() || !activeThread) return;
    if (lastConsumedTokenRef.current === pendingPrompt.token) return;
    lastConsumedTokenRef.current = pendingPrompt.token;
    onPendingPromptConsumed?.();
    void handleSend(pendingPrompt.text);
    // Deliberately keyed on the prompt token only: re-running on every handler identity change would resend the prompt.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingPrompt?.token, activeThread?.id]);

  const commitRename = async () => {
    if (editingId && editingTitle.trim()) {
      await chatManager.renameThread(editingId, editingTitle.trim());
    }
    setEditingId(null);
    setEditingTitle('');
  };

  return (
    <div className="chat-workspace">
      {/* Left Collapsible Thread List */}
      <aside
        className={`chat-threads-rail ${sidebarOpen ? '' : 'collapsed'}`}
        data-tour="chat-threads"
      >
        <div className="chat-threads-top">
          {sidebarOpen && (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              style={{ flex: 1 }}
              onClick={() =>
                void chatManager.createNewThread(selectedModelId, t.chat.untitledChat)
              }
            >
              <Plus size={14} />
              <span>{t.chat.newChat}</span>
            </button>
          )}
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            onClick={() => setSidebarOpen((v) => !v)}
            aria-label={t.chat.threadsToggle}
            title={t.chat.threadsToggle}
          >
            {sidebarOpen ? <PanelLeftClose size={15} /> : <PanelLeftOpen size={15} />}
          </button>
        </div>

        {sidebarOpen && (
          <div className="chat-threads-list">
            {store.threads.map((th) => {
              const isSelected = activeThread?.id === th.id;
              const isStreaming = store.streamingIds.includes(th.id);
              const isEditing = editingId === th.id;

              return (
                <div
                  key={th.id}
                  className={`chat-thread-item ${isSelected ? 'active' : ''}`}
                  onClick={() => !isEditing && chatManager.setActiveThread(th.id)}
                >
                  {isStreaming && <span className="thread-streaming-dot" />}

                  {isEditing ? (
                    <div
                      className="thread-rename-row"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <input
                        className="input"
                        style={{ height: 26, fontSize: 12, padding: '2px 6px' }}
                        value={editingTitle}
                        autoFocus
                        onChange={(e) => setEditingTitle(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') void commitRename();
                          if (e.key === 'Escape') {
                            setEditingId(null);
                            setEditingTitle('');
                          }
                        }}
                      />
                      <button
                        type="button"
                        className="btn btn-ghost btn-icon"
                        style={{ width: 22, height: 22 }}
                        onClick={() => void commitRename()}
                      >
                        <Check size={12} color="#10b981" />
                      </button>
                    </div>
                  ) : (
                    <>
                      <span className="chat-thread-title" title={th.title}>
                        {th.title}
                      </span>
                      <div
                        className="chat-thread-actions"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <button
                          type="button"
                          className="btn btn-ghost btn-icon"
                          style={{ width: 22, height: 22 }}
                          aria-label={t.chat.rename}
                          title={t.chat.rename}
                          onClick={() => {
                            setEditingId(th.id);
                            setEditingTitle(th.title);
                          }}
                        >
                          <Pencil size={11} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-ghost btn-icon"
                          style={{ width: 22, height: 22 }}
                          aria-label={t.chat.deleteChat}
                          title={t.chat.deleteChat}
                          onClick={() =>
                            void chatManager.deleteThread(
                              th.id,
                              selectedModelId,
                              t.chat.untitledChat
                            )
                          }
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    </>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </aside>

      {/* Active Chat Column */}
      <div className="chat-shell" style={{ flex: 1, height: '100%' }}>
        <div className="chat-header">
          <h2
            style={{
              fontSize: 15,
              whiteSpace: 'nowrap',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              maxWidth: 260,
            }}
          >
            {activeThread?.title || t.chat.title}
          </h2>

          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            <div style={{ width: 250 }} data-tour="chat-model-select">
              <DarkSelect
                value={currentModelId}
                options={modelOptions}
                onChange={(val) => {
                  if (activeThread) {
                    void chatManager.updateThreadMeta(activeThread.id, { model_id: val });
                  }
                  onSelectModel?.(val);
                }}
                ariaLabel={t.services.model}
              />
            </div>

            <button
              type="button"
              className={`btn btn-sm ${showSystemPrompt ? 'btn-primary' : ''}`}
              onClick={() => setShowSystemPrompt((v) => !v)}
              aria-expanded={showSystemPrompt}
              title={t.chat.systemPrompt}
            >
              <SlidersHorizontal size={13} />
              {t.chat.systemPromptToggle}
            </button>

            <button
              type="button"
              className="btn btn-sm"
              disabled={!activeThread || activeThread.messages.length === 0}
              onClick={() => activeThread && void chatManager.clearThreadMessages(activeThread.id)}
            >
              <Trash2 size={13} />
              {t.chat.clear}
            </button>
          </div>
        </div>

        {showSystemPrompt && activeThread && (
          <div className="chat-settings-bar">
            <div className="field chat-settings-prompt">
              <label>{t.chat.systemPrompt}</label>
              <input
                aria-label={t.chat.systemPrompt}
                className="input"
                style={{ fontSize: 12 }}
                value={activeThread.system_prompt}
                onChange={(e) =>
                  void chatManager.updateThreadMeta(activeThread.id, {
                    system_prompt: e.target.value,
                  })
                }
                placeholder={t.chat.systemPrompt}
              />
            </div>

            <div className="field chat-settings-control">
              <label>
                <span>{t.chat.temperature}</span>
                <strong>{formatNumber((activeThread.temperature ?? 0.7), t.locale, 1)}</strong>
              </label>
              <input
                type="range"
                aria-label={t.chat.temperature}
                min={0}
                max={2}
                step={0.1}
                value={activeThread.temperature ?? 0.7}
                onChange={(e) =>
                  void chatManager.updateThreadMeta(activeThread.id, {
                    temperature: Number(e.target.value),
                  })
                }
              />
            </div>

            <div className="field chat-settings-control">
              <label>{t.chat.maxTokens}</label>
              <input
                className="input"
                type="number"
                aria-label={t.chat.maxTokens}
                min={64}
                max={16384}
                step={64}
                value={maxTokensDraft}
                onChange={(e) => {
                  const next = e.target.value;
                  setMaxTokensDraft(next);
                  const trimmed = next.trim();
                  if (!trimmed) return;
                  const parsed = Number(trimmed);
                  if (Number.isInteger(parsed) && parsed >= 64 && parsed <= 16384) {
                    void chatManager.updateThreadMeta(activeThread.id, {
                      max_tokens: parsed,
                    });
                  }
                }}
                onBlur={commitMaxTokens}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitMaxTokens();
                  }
                }}
              />
            </div>
          </div>
        )}

        <div className="chat-messages">
          {(runtime.status === 'sleeping' || runtime.status === 'starting') && (
            <WakeStatusCard
              runtime={runtime}
              autoWake={autoWake}
              isWaiting={isActiveStreaming}
              driveState={driveState}
              onConfirmDriveAuth={onConfirmDriveAuth}
              t={t}
              onStartService={onStartService}
            />
          )}

          {!activeThread || allMessages.length === 0 ? (
            <div className="empty-state">
              <MessageSquare size={32} strokeWidth={1.5} aria-hidden="true" />
              <span className="empty-state-title">{t.chat.emptyTitle}</span>
              <span>{t.chat.emptyState}</span>
              {runtime.status === 'sleeping' && autoWake && (
                <span className="empty-state-hint">{t.chat.emptyWakeHint}</span>
              )}
            </div>
          ) : (
            <>
              {hiddenMessageCount > 0 && (
                <div style={{ display: 'flex', justifyContent: 'center', marginBottom: 8 }}>
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-testid="chat-load-older"
                    onClick={() => setVisibleMsgCount((c) => c + CHAT_WINDOW_STEP)}
                  >
                    {t.chat.loadOlder.replace('{count}', String(hiddenMessageCount))}
                  </button>
                </div>
              )}
              {visibleMessages.map((m, idx) => (
                <ChatMessageBubble
                  key={m.id}
                  message={m}
                  isStreamingTarget={
                    isActiveStreaming &&
                    m.role === 'assistant' &&
                    !m.error &&
                    idx === visibleMessages.length - 1
                  }
                  thinkingLabel={t.chat.thinkingLabel}
                  streamingLabel={t.chat.streaming}
                />
              ))}
            </>
          )}
          <div ref={messagesEndRef} />
        </div>

        <div
          className={`chat-composer ${dragOver ? 'drag-over' : ''}`}
          data-tour="chat-composer"
          onDragOver={(e) => {
            e.preventDefault();
            setDragOver(true);
          }}
          onDragLeave={() => setDragOver(false)}
          onDrop={handleDrop}
        >
          {imageDataUrl && (
            <div className="attachment-preview">
              <img src={imageDataUrl} alt="preview" />
              <span style={{ fontSize: 12, color: 'var(--text-secondary)' }}>{t.chat.imageAttached}</span>
              <button
                type="button"
                className="btn btn-ghost btn-icon"
                style={{ width: 22, height: 22 }}
                onClick={() => setImageDataUrl(null)}
              >
                <X size={13} />
              </button>
            </div>
          )}

          <div className="chat-composer-row">
            <input
              ref={fileInputRef}
              type="file"
              accept="image/*"
              style={{ display: 'none' }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) loadImageFile(f);
                e.target.value = '';
              }}
            />

            <button
              type="button"
              className="btn"
              style={{ height: 42 }}
              onClick={() => fileInputRef.current?.click()}
              aria-label={t.chat.attachImage}
              title={t.chat.attachImage}
            >
              <ImagePlus size={16} />
            </button>

            <textarea
              className="textarea"
              aria-label={t.chat.messageLabel}
              style={{ minHeight: 42, maxHeight: 140, height: 42 }}
              value={input}
              onChange={(e) => setInput(e.target.value)}
              placeholder={dragOver ? t.chat.dropHint : t.chat.placeholder}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  void handleSend();
                }
              }}
            />

            {isActiveStreaming && activeThread ? (
              <button
                type="button"
                className="btn btn-danger-soft"
                style={{ height: 42, padding: '0 16px' }}
                onClick={() => chatManager.abortStream(activeThread.id)}
              >
                <Square size={14} />
                {t.chat.stopStream}
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary"
                style={{ height: 42, padding: '0 18px' }}
                disabled={!activeThread || (!input.trim() && !imageDataUrl)}
                onClick={() => void handleSend()}
              >
                <Send size={15} />
                {t.chat.send}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
