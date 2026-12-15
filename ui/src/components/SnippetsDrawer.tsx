import React, { useEffect, useRef, useState } from 'react';
import { Code2, X } from 'lucide-react';
import type { Translations } from '../i18n/translations';
import { useCopyFeedback } from '../lib/useCopyFeedback';
import { useModalFocus } from '../lib/useModalFocus';
import { CopyIcon, copyLabel } from './CopyIcon';

interface SnippetsDrawerProps {
  open: boolean;
  apiBaseUrl: string;
  openaiBaseUrl?: string;
  anthropicBaseUrl?: string;
  apiKey?: string | null;
  qwenModel: string;
  fluxModel: string;
  ttsModel: string;
  t: Translations;
  onClose: () => void;
}

type SnippetTab = 'chat' | 'flux' | 'tts' | 'codex' | 'claude';

export const SnippetsDrawer: React.FC<SnippetsDrawerProps> = ({
  open,
  apiBaseUrl,
  openaiBaseUrl,
  anthropicBaseUrl,
  apiKey,
  qwenModel,
  fluxModel,
  ttsModel,
  t,
  onClose,
}) => {
  const [tab, setTab] = useState<SnippetTab>('chat');
  const { copy, statusFor } = useCopyFeedback(1600);
  const panelRef = useRef<HTMLDivElement | null>(null);
  useModalFocus(panelRef, open);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  const origin = apiBaseUrl.replace(/\/(openai\/v1|v1|anthropic)\/?$/, '');
  const resolvedOpenaiUrl = openaiBaseUrl || `${origin}/openai/v1`;
  const resolvedAnthropicUrl = anthropicBaseUrl || `${origin}/anthropic`;
  const keyVal = apiKey && apiKey.trim() ? apiKey.trim() : 'not-needed';
  const authHeader =
    apiKey && apiKey.trim() ? `\n  -H "Authorization: Bearer ${apiKey.trim()}" \\` : '';

  const snippets: Record<
    SnippetTab,
    { first: { label: string; code: string }; second: { label: string; code: string } }
  > = {
    chat: {
      first: {
        label: 'Python (openai SDK)',
        code: `from openai import OpenAI

client = OpenAI(base_url="${resolvedOpenaiUrl}", api_key="${keyVal}")

resp = client.chat.completions.create(
    model="${qwenModel}",
    messages=[
        {"role": "user", "content": "Merhaba! Kendini kısaca tanıt."}
    ],
    stream=True,
)
for chunk in resp:
    print(chunk.choices[0].delta.content or "", end="")`,
      },
      second: {
        label: 'cURL',
        code: `curl ${resolvedOpenaiUrl}/chat/completions \\
  -H "Content-Type: application/json" \\${authHeader}
  -d '{
    "model": "${qwenModel}",
    "messages": [{"role": "user", "content": "Hello from local API!"}]
  }'`,
      },
    },
    flux: {
      first: {
        label: 'Python (openai SDK)',
        code: `import base64
from openai import OpenAI

client = OpenAI(base_url="${resolvedOpenaiUrl}", api_key="${keyVal}")

img = client.images.generate(
    model="${fluxModel}",
    prompt="Cinematic cyberpunk Istanbul skyline at dusk, ultra detailed",
    size="1024x1024",
    response_format="b64_json",
)
with open("output.png", "wb") as f:
    f.write(base64.b64decode(img.data[0].b64_json))`,
      },
      second: {
        label: 'cURL',
        code: `curl ${resolvedOpenaiUrl}/images/generations \\
  -H "Content-Type: application/json" \\${authHeader}
  -d '{
    "model": "${fluxModel}",
    "prompt": "A serene futuristic studio overlooking the Bosphorus",
    "size": "1024x1024"
  }'`,
      },
    },
    tts: {
      first: {
        label: 'Python (openai SDK)',
        code: `from openai import OpenAI

client = OpenAI(base_url="${resolvedOpenaiUrl}", api_key="${keyVal}")

with client.audio.speech.with_streaming_response.create(
    model="${ttsModel}",
    voice="default",
    input="Merhaba! Bu ses yerel OpenAI uyumlu Colab API ile üretildi.",
    response_format="wav",
    extra_body={"language": "tr"},
) as response:
    response.stream_to_file("tts_output.wav")`,
      },
      second: {
        label: 'cURL',
        code: `curl ${resolvedOpenaiUrl}/audio/speech \\
  -H "Content-Type: application/json" \\${authHeader}
  -d '{
    "model": "${ttsModel}",
    "voice": "default",
    "language": "tr",
    "input": "Merhaba dünya, çok dilli TTS testi!",
    "response_format": "wav"
  }' --output tts_output.wav`,
      },
    },
    codex: {
      first: {
        label: t.snippets.codexEnvLabel,
        code: `export OPENAI_BASE_URL="${resolvedOpenaiUrl}"
export OPENAI_API_KEY="${keyVal}"
codex -m "${qwenModel}"`,
      },
      second: {
        label: t.snippets.codexConfigLabel,
        code: `model = "${qwenModel}"
model_provider = "colab"

[model_providers.colab]
name = "Colab Dashboard"
base_url = "${resolvedOpenaiUrl}"
env_key = "OPENAI_API_KEY"
wire_api = "chat"`,
      },
    },
    claude: {
      first: {
        label: t.snippets.claudeCliLabel,
        code: `export ANTHROPIC_BASE_URL="${resolvedAnthropicUrl}"
export ANTHROPIC_AUTH_TOKEN="${keyVal}"
export ANTHROPIC_API_KEY="${keyVal}"
claude --model "${qwenModel}"`,
      },
      second: {
        label: t.snippets.claudeSdkLabel,
        code: `from anthropic import Anthropic

client = Anthropic(
    base_url="${resolvedAnthropicUrl}",
    api_key="${keyVal}",
)

msg = client.messages.create(
    model="${qwenModel}",
    max_tokens=512,
    messages=[{"role": "user", "content": "Merhaba! Kendini kısaca tanıt."}],
)
print(msg.content[0].text)`,
      },
    },
  };

  const copyText = (id: string, text: string) => copy(text, id);

  const active = snippets[tab];

  return (
    <div className="drawer-backdrop" onClick={onClose}>
      <div
        className="drawer-panel"
        ref={panelRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={t.snippets.title}
        data-testid="snippets-drawer"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h3 style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Code2 size={18} color="#818cf8" />
            {t.snippets.title}
          </h3>
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            aria-label={t.onboarding.dismiss}
            onClick={onClose}
          >
            <X size={16} />
          </button>
        </div>

        <div className="modal-body" style={{ flex: 1 }}>
          <div className="tabs" style={{ width: 'fit-content', flexWrap: 'wrap' }}>
            <button
              type="button"
              className={`tab-btn ${tab === 'chat' ? 'active' : ''}`}
              onClick={() => setTab('chat')}
            >
              {t.snippets.chatTab}
            </button>
            <button
              type="button"
              className={`tab-btn ${tab === 'flux' ? 'active' : ''}`}
              onClick={() => setTab('flux')}
            >
              {t.snippets.fluxTab}
            </button>
            <button
              type="button"
              className={`tab-btn ${tab === 'tts' ? 'active' : ''}`}
              onClick={() => setTab('tts')}
            >
              {t.snippets.ttsTab}
            </button>
            <button
              type="button"
              className={`tab-btn ${tab === 'codex' ? 'active' : ''}`}
              onClick={() => setTab('codex')}
            >
              {t.snippets.codexTab}
            </button>
            <button
              type="button"
              className={`tab-btn ${tab === 'claude' ? 'active' : ''}`}
              onClick={() => setTab('claude')}
            >
              {t.snippets.claudeTab}
            </button>
          </div>

          <div className="field">
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <label>{active.first.label}</label>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => copyText(`${tab}-first`, active.first.code)}
              >
                <CopyIcon status={statusFor(`${tab}-first`)} t={t} size={12} />
                {copyLabel(statusFor(`${tab}-first`), t.snippets.copy, t.snippets.copied, t)}
              </button>
            </div>
            <pre className="code-block">{active.first.code}</pre>
          </div>

          <div className="field">
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <label>{active.second.label}</label>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => copyText(`${tab}-second`, active.second.code)}
              >
                <CopyIcon status={statusFor(`${tab}-second`)} t={t} size={12} />
                {copyLabel(statusFor(`${tab}-second`), t.snippets.copy, t.snippets.copied, t)}
              </button>
            </div>
            <pre className="code-block">{active.second.code}</pre>
          </div>
        </div>
      </div>
    </div>
  );
};
