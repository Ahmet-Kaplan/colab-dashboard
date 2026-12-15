import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { SnippetsDrawer } from './SnippetsDrawer';
import { translations } from '../i18n/translations';

describe('SnippetsDrawer', () => {
  const t = translations.en;

  it('renders nothing when closed', () => {
    const { container } = render(
      <SnippetsDrawer
        open={false}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        openaiBaseUrl="http://127.0.0.1:8765/openai/v1"
        anthropicBaseUrl="http://127.0.0.1:8765/anthropic"
        apiKey="sk-colab-test123"
        qwenModel="qwen25-vl-7b"
        fluxModel="flux-1-dev-bnb-4bit"
        ttsModel="coqui-xtts-v2-tr"
        t={t}
        onClose={vi.fn()}
      />
    );
    expect(container.firstChild).toBeNull();
  });

  it('immediately exposes Codex & Claude Code tabs and renders interpolated snippets', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });

    const { container } = render(
      <SnippetsDrawer
        open={true}
        apiBaseUrl="http://127.0.0.1:9432/v1"
        openaiBaseUrl="http://127.0.0.1:9432/openai/v1"
        anthropicBaseUrl="http://127.0.0.1:9432/anthropic"
        apiKey="sk-colab-secret99"
        qwenModel="qwen25-vl-32b"
        fluxModel="flux-1-dev"
        ttsModel="coqui-xtts-v2-tr"
        t={t}
        onClose={vi.fn()}
      />
    );

    // Both Codex and Claude Code labels visible immediately on open (E2E invariant)
    const drawer = screen.getByTestId('snippets-drawer');
    expect(drawer).toHaveTextContent(/Codex/i);
    expect(drawer).toHaveTextContent(/Claude Code/i);

    // Default chat tab uses openaiBaseUrl and apiKey
    expect(drawer).toHaveTextContent('http://127.0.0.1:9432/openai/v1');
    expect(drawer).toHaveTextContent('sk-colab-secret99');

    // Zero native select elements and zero slop headers
    expect(container.querySelectorAll('select')).toHaveLength(0);

    // Switch to Codex tab
    await user.click(screen.getByRole('button', { name: 'Codex' }));
    expect(drawer).toHaveTextContent('export OPENAI_BASE_URL="http://127.0.0.1:9432/openai/v1"');
    expect(drawer).toHaveTextContent('export OPENAI_API_KEY="sk-colab-secret99"');
    expect(drawer).toHaveTextContent('wire_api = "chat"');

    // Switch to Claude Code tab
    await user.click(screen.getByRole('button', { name: 'Claude Code' }));
    expect(drawer).toHaveTextContent('export ANTHROPIC_BASE_URL="http://127.0.0.1:9432/anthropic"');
    expect(drawer).toHaveTextContent('export ANTHROPIC_AUTH_TOKEN="sk-colab-secret99"');
    expect(drawer).toHaveTextContent('export ANTHROPIC_API_KEY="sk-colab-secret99"');
    expect(drawer).toHaveTextContent('from anthropic import Anthropic');

    // Copy snippet
    const copyButtons = screen.getAllByRole('button', { name: t.snippets.copy });
    await user.click(copyButtons[0]);
    expect(writeText).toHaveBeenCalledWith(
      expect.stringContaining('export ANTHROPIC_BASE_URL="http://127.0.0.1:9432/anthropic"')
    );
  });

  it('derives dual router URLs from apiBaseUrl when optional props are omitted', async () => {
    const user = userEvent.setup();
    render(
      <SnippetsDrawer
        open={true}
        apiBaseUrl="http://127.0.0.1:8888/v1"
        apiKey={null}
        qwenModel="qwen25-vl-7b"
        fluxModel="flux-1-dev"
        ttsModel="coqui-xtts-v2-tr"
        t={t}
        onClose={vi.fn()}
      />
    );

    const drawer = screen.getByTestId('snippets-drawer');
    expect(drawer).toHaveTextContent('http://127.0.0.1:8888/openai/v1');
    expect(drawer).toHaveTextContent('not-needed');

    await user.click(screen.getByRole('button', { name: 'Claude Code' }));
    expect(drawer).toHaveTextContent('http://127.0.0.1:8888/anthropic');
  });

  it('takes keyboard focus when it opens', () => {
    render(
      <SnippetsDrawer
        open={true}
        apiBaseUrl="http://127.0.0.1:8765/v1"
        qwenModel="q"
        fluxModel="f"
        ttsModel="t"
        t={t}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId('snippets-drawer').contains(document.activeElement)).toBe(true);
  });
});
