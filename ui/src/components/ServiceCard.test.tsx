import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ServiceCard } from './ServiceCard';
import { translations } from '../i18n/translations';
import type { DriveStatus, GpuType, ModelEntry, ServiceConfig, ServiceRuntimeState } from '../types/api';

const baseConfig: ServiceConfig = {
  selected_model_id: 'qwen25-vl-7b',
  gpu: 'T4',
  high_mem: false,
  idle_timeout_minutes: 15,
  local_port: 18001,
};

const baseRuntime: ServiceRuntimeState = {
  service: 'qwen_vl',
  status: 'sleeping',
  session_name: 'colabdash-qwen_vl',
  active_model_id: null,
  local_port: 18001,
  started_at: null,
  last_activity_at: null,
  error_message: null,
  tunnel_connected: false,
};

const models: ModelEntry[] = [
  {
    id: 'qwen25-vl-7b',
    service: 'qwen_vl',
    name: 'Qwen 2.5 VL 7B',
    hf_repo: 'example/qwen25-vl-7b',
    recommended_gpu: 'T4',
    vram_gb: 15,
    description_en: '7B VLM',
    description_tr: '7B VLM',
    supports_vision: true,
    supports_voice_clone: false,
    default_voice: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
  },
];

describe('ServiceCard Drive indicator', () => {
  const t = translations.en;

  it.each<[DriveStatus, string]>([
    ['mounted', 'Drive: Mounted'],
    ['configured', 'Drive: Not mounted'],
    ['auth_required', 'Drive: Auth Needed'],
    ['mounting', 'Drive: Mounting'],
    ['error', 'Drive: Error'],
    ['disabled', 'Drive: Disabled'],
  ])('renders %s status when useDriveCache is enabled', (status, expectedText) => {
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={baseRuntime}
        models={models}
        t={t}
        busy={false}
        useDriveCache={true}
        driveStatus={status}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    expect(screen.getByTestId('service-drive-indicator')).toHaveTextContent(expectedText);
  });

  it('renders Drive: Off when useDriveCache is disabled', () => {
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={baseRuntime}
        models={models}
        t={t}
        busy={false}
        useDriveCache={false}
        driveStatus="mounted"
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    expect(screen.getByTestId('service-drive-indicator')).toHaveTextContent('Drive: Off');
  });

  it('renders inline Drive auth box while starting and triggers onConfirmDriveAuth', async () => {
    const user = userEvent.setup();
    const onConfirmDriveAuth = vi.fn().mockResolvedValue(undefined);
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={{
          ...baseRuntime,
          status: 'starting',
          progress: {
            stage: 'mounting_drive',
            stage_index: 2,
            stage_total: 8,
            percent: 10,
            detail: 'Waiting for Google Drive authorization...',
            last_log_line: null,
            updated_at: null,
          },
        }}
        models={models}
        t={t}
        busy={false}
        useDriveCache={true}
        driveStatus="auth_required"
        driveAuthUrl="https://accounts.google.com/o/oauth2/auth?svc=1"
        onConfirmDriveAuth={onConfirmDriveAuth}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    const authBox = screen.getByTestId('service-drive-auth-qwen_vl');
    expect(authBox).toBeInTheDocument();
    expect(authBox.querySelector('a[href="https://accounts.google.com/o/oauth2/auth?svc=1"]')).not.toBeNull();
    await user.click(screen.getByRole('button', { name: /Confirm Drive Authorized/i }));
    expect(onConfirmDriveAuth).toHaveBeenCalledTimes(1);
  });

  it('catches confirm_drive_auth rejection, avoids unhandled rejection, renders inline error, and clears on retry or status change', async () => {
    const user = userEvent.setup();
    const unhandledRejections: unknown[] = [];
    const onUnhandledWindow = (ev: PromiseRejectionEvent) => {
      unhandledRejections.push(ev.reason);
    };
    window.addEventListener('unhandledrejection', onUnhandledWindow);

    try {
      const onConfirmDriveAuth = vi
        .fn()
        .mockRejectedValueOnce(new Error('Drive auth verification failed'))
        .mockResolvedValueOnce(undefined);

      const startingRuntime: ServiceRuntimeState = {
        ...baseRuntime,
        status: 'starting',
        progress: {
          stage: 'mounting_drive',
          stage_index: 2,
          stage_total: 8,
          percent: 10,
          detail: 'Waiting for Google Drive authorization...',
          last_log_line: null,
          updated_at: null,
        },
      };

      const { rerender } = render(
        <ServiceCard
          serviceId="qwen_vl"
          config={baseConfig}
          runtime={startingRuntime}
          models={models}
          t={t}
          busy={false}
          useDriveCache={true}
          driveStatus="auth_required"
          driveAuthUrl="https://accounts.google.com/o/oauth2/auth?svc=2"
          onConfirmDriveAuth={onConfirmDriveAuth}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenPlayground={vi.fn()}
        />
      );

      const confirmBtn = screen.getByRole('button', { name: /Confirm Drive Authorized/i });
      await user.click(confirmBtn);
      await new Promise((resolve) => setTimeout(resolve, 0));

      const authBox = screen.getByTestId('service-drive-auth-qwen_vl');
      expect(authBox).toHaveTextContent('Drive auth verification failed');
      expect(confirmBtn).not.toBeDisabled();
      expect(unhandledRejections).toHaveLength(0);

      // Retrying clears the inline error
      await user.click(confirmBtn);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(authBox).not.toHaveTextContent('Drive auth verification failed');
      expect(onConfirmDriveAuth).toHaveBeenCalledTimes(2);
      expect(unhandledRejections).toHaveLength(0);

      // Re-fail then transition driveStatus away from auth_required and back: error clears
      onConfirmDriveAuth.mockRejectedValueOnce(new Error('Second failure'));
      await user.click(confirmBtn);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(screen.getByTestId('service-drive-auth-qwen_vl')).toHaveTextContent('Second failure');

      rerender(
        <ServiceCard
          serviceId="qwen_vl"
          config={baseConfig}
          runtime={startingRuntime}
          models={models}
          t={t}
          busy={false}
          useDriveCache={true}
          driveStatus="mounting"
          driveAuthUrl="https://accounts.google.com/o/oauth2/auth?svc=2"
          onConfirmDriveAuth={onConfirmDriveAuth}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenPlayground={vi.fn()}
        />
      );
      rerender(
        <ServiceCard
          serviceId="qwen_vl"
          config={baseConfig}
          runtime={startingRuntime}
          models={models}
          t={t}
          busy={false}
          useDriveCache={true}
          driveStatus="auth_required"
          driveAuthUrl="https://accounts.google.com/o/oauth2/auth?svc=2"
          onConfirmDriveAuth={onConfirmDriveAuth}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenPlayground={vi.fn()}
        />
      );

      expect(screen.getByTestId('service-drive-auth-qwen_vl')).not.toHaveTextContent(
        'Second failure'
      );
    } finally {
      window.removeEventListener('unhandledrejection', onUnhandledWindow);
    }
  });
});

describe('ServiceCard live VM resources (F13)', () => {
  it('renders GPU, VRAM, RAM, Disk, and CPU telemetry only when running (EN & TR)', () => {
    const runningRuntime: ServiceRuntimeState = {
      ...baseRuntime,
      status: 'running',
      tunnel_connected: true,
      resources: {
        gpu_name: 'NVIDIA A100-SXM4-80GB',
        gpu_model: 'NVIDIA A100-SXM4-80GB',
        vram_used_mb: 22528,
        vram_total_mb: 81920,
        ram_used_mb: 16384,
        ram_total_mb: 85504,
        disk_used_gb: 42.5,
        disk_total_gb: 235.7,
        cpu_cores: 12,
      },
    };

    const { container, rerender } = render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={runningRuntime}
        models={models}
        t={translations.en}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    const card = screen.getByTestId('service-card-qwen_vl');
    const resBox = screen.getByTestId('service-resources-qwen_vl');
    expect(card).toContainElement(resBox);
    expect(resBox).toHaveTextContent('NVIDIA A100-SXM4-80GB');
    expect(resBox).toHaveTextContent('22.0 / 80.0 GB');
    expect(resBox).toHaveTextContent('16.0 / 83.5 GB');
    expect(resBox).toHaveTextContent('42.5 / 235.7 GB');
    expect(resBox).toHaveTextContent('12 cores');
    expect(container.querySelectorAll('.eyebrow')).toHaveLength(0);
    expect(container.querySelectorAll('select')).toHaveLength(0);

    // Turkish labels
    rerender(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={runningRuntime}
        models={models}
        t={translations.tr}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    expect(screen.getByTestId('service-resources-qwen_vl')).toHaveTextContent('12 çekirdek');

    // Non-running statuses hide telemetry even if stale resources exist
    for (const status of ['sleeping', 'starting', 'stopping', 'error'] as const) {
      rerender(
        <ServiceCard
          serviceId="qwen_vl"
          config={baseConfig}
          runtime={{ ...runningRuntime, status }}
          models={models}
          t={translations.en}
          busy={false}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenPlayground={vi.fn()}
        />
      );
      expect(screen.queryByTestId('service-resources-qwen_vl')).not.toBeInTheDocument();
      expect(card).not.toHaveTextContent('A100-SXM4');
      expect(card).not.toHaveTextContent('VRAM');
    }
  });

  it('guards zero/null/overflow resource values against NaN, Infinity, undefined, and clamps widths to [0, 100]', () => {
    const { rerender } = render(
      <ServiceCard
        serviceId="flux"
        config={{ ...baseConfig, local_port: 18002 }}
        runtime={{
          ...baseRuntime,
          service: 'flux',
          status: 'running',
          resources: {
            gpu_name: 'CPU',
            vram_used_mb: 0,
            vram_total_mb: 0,
            ram_used_mb: null,
            ram_total_mb: 16384,
            disk_used_gb: 10,
            disk_total_gb: 0,
            cpu_cores: null,
          },
        }}
        models={models}
        t={translations.en}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    const box = screen.getByTestId('service-resources-flux');
    expect(box).toHaveTextContent('CPU');
    expect(box).toHaveTextContent('— / 16.0 GB');
    expect(box.textContent).not.toMatch(/NaN|Infinity|undefined/);

    rerender(
      <ServiceCard
        serviceId="flux"
        config={{ ...baseConfig, local_port: 18002 }}
        runtime={{
          ...baseRuntime,
          service: 'flux',
          status: 'running',
          resources: {
            gpu_model: 'NVIDIA H100 80GB HBM3',
            vram_used_mb: 90000,
            vram_total_mb: 81920,
            ram_used_mb: 85000,
            ram_total_mb: 85504,
            disk_used_gb: 235.0,
            disk_total_gb: 235.7,
            cpu_cores: 64,
          },
        }}
        models={models}
        t={translations.en}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

    const fills = Array.from(
      screen.getByTestId('service-resources-flux').querySelectorAll('.vm-resource-fill')
    ) as HTMLElement[];
    expect(fills.length).toBeGreaterThan(0);
    for (const fill of fills) {
      const pct = parseFloat(fill.style.width);
      expect(pct).toBeGreaterThanOrEqual(0);
      expect(pct).toBeLessThanOrEqual(100);
    }
  });
});

describe('ServiceCard idle countdown', () => {
  it('never shows more than the idle timeout when a long-mounted card switches to running', () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date('2026-12-10T10:00:00Z'));
      const props = {
        serviceId: 'qwen_vl' as const,
        config: baseConfig,
        models,
        t: translations.en,
        busy: false,
        onConfigChange: vi.fn(),
        onStart: vi.fn(),
        onStop: vi.fn(),
        onOpenPlayground: vi.fn(),
      };
      const { container, rerender } = render(<ServiceCard {...props} runtime={baseRuntime} />);

      // The dashboard stays open for 30 minutes, then the service comes up.
      vi.setSystemTime(new Date('2026-12-10T10:30:00Z'));
      const now = new Date().toISOString();
      rerender(
        <ServiceCard
          {...props}
          runtime={{ ...baseRuntime, status: 'running', started_at: now, last_activity_at: now }}
        />
      );

      const countdown = container.querySelector('.service-meta strong')!.textContent;
      // 15 minute idle timeout: must read 15:00, not 45:00 from a stale clock.
      expect(countdown).toBe('15:00');
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('ServiceCard accessibility', () => {
  it('exposes the high-RAM toggle as a switch with its on/off state', () => {
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={baseRuntime}
        models={models}
        t={translations.en}
        busy={false}
        useDriveCache={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    fireEvent.click(
      screen.getByRole('button', { name: new RegExp(translations.en.services.newMachineSettings) })
    );
    expect(
      screen.getByRole('switch', { name: translations.en.services.highRam })
    ).toHaveAttribute('aria-checked', 'false');
  });
});

describe('ServiceCard runtime error', () => {
  const t = translations.en;
  const renderWithError = (error_message: string, eligibleGpus?: string[], error_code?: string) =>
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={{ ...baseRuntime, status: 'error', error_message, error_code }}
        models={models}
        eligibleGpus={eligibleGpus as never}
        t={t}
        busy={false}
        useDriveCache={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );

  it('shows a sanitized runtime error', () => {
    renderWithError(
      'colab assign failed: /' + 'home/alice/.config/colab/token.json: ya29' + '.SECRETSECRETSECRET invalid'
    );
    const box = screen.getByTestId('service-runtime-error');
    expect(box).toHaveTextContent('colab assign failed');
    expect(box).toHaveTextContent(t.services.errorHint);
    expect(box.textContent).not.toMatch(/\/home\/alice|ya29\.SECRET/);
  });

  it('still offers fallback GPUs for a capacity error after sanitizing', () => {
    renderWithError('HTTP 503 Service Unavailable from /' + 'home/alice/x', ['T4', 'L4', 'A100']);
    const box = screen.getByTestId('service-runtime-error');
    expect(box.textContent).not.toMatch(/\/home\/alice/);
    expect(box.querySelectorAll('button').length).toBeGreaterThan(0);
  });
  it('keeps the still-running CU warning and points at Stop, not Start, when a VM may be running', () => {
    renderWithError(
      'Tunnel health check timed out after 30s (Remote VM `colabdash-qwen_vl` is still running and consuming CU — click Stop to terminate.)'
    );
    const box = screen.getByTestId('service-runtime-error');
    expect(box).toHaveTextContent('Tunnel health check timed out after 30s');
    expect(box).toHaveTextContent('is still running and consuming CU');
    expect(box).toHaveTextContent(t.services.errorHintRunning);
    expect(box).not.toHaveTextContent(t.services.errorHint);
  });
  it('uses the backend error_code to point at Stop when the text lacks running-VM wording', () => {
    renderWithError('Failed to stop Colab VM `colabdash-qwen_vl`: exit 1', undefined, 'VM_STOP_FAILED');
    const box = screen.getByTestId('service-runtime-error');
    expect(box).toHaveTextContent(t.services.errorHintRunning);
    expect(box).not.toHaveTextContent(t.services.errorHint);
  });

  it('shows tailored HF actions and suppresses generic GPU hint for gated HF errors in TR and EN', () => {
    const gatedModel: ModelEntry = {
      ...models[0],
      id: 'bilge-gemma3-27b-translate',
      name: 'BİLGE Gemma3 27B Translate',
      hf_repo: 'BILGEM-AI/Bilge-gemma3-27b-translate',
      requires_hf_token: true,
    };
    const rawObserved =
      '401 Client Error: Unauthorized for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/revision/BILGE_ADDITIONAL_TERMS.txt. Cannot access gated repo. Access to model BILGEM-AI/Bilge-gemma3-27b-translate is restricted. You must have access to it and be authenticated to access it. Please log in.';
    for (const lang of ['tr', 'en'] as const) {
      const tt = translations[lang];
      const onOpenHfSettings = vi.fn();
      const { unmount } = render(
        <ServiceCard
          serviceId="qwen_vl"
          config={{ ...baseConfig, selected_model_id: gatedModel.id }}
          runtime={{
            ...baseRuntime,
            status: 'error',
            active_model_id: gatedModel.id,
            error_message: rawObserved,
            error_code: 'HF_TOKEN_REQUIRED',
            progress: {
              stage: 'downloading_model',
              stage_index: 5,
              stage_total: 8,
              percent: 50,
              detail: 'stale progress',
              last_log_line: null,
              updated_at: null,
            },
          }}
          models={[gatedModel]}
          eligibleGpus={['A100', 'L4', 'T4']}
          t={tt}
          busy={false}
          useDriveCache={false}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenHfSettings={onOpenHfSettings}
          onOpenPlayground={vi.fn()}
        />
      );
      const box = screen.getByTestId('service-runtime-error');
      expect(box).toHaveTextContent(tt.errors.hfTokenRequired);
      expect(box).not.toHaveTextContent(tt.services.errorHint);
      expect(box).not.toHaveTextContent(/BILGE_ADDITIONAL_TERMS\.txt/);
      // Stale progress must not render when status is error.
      expect(screen.queryByText('stale progress')).toBeNull();
      const hfBtn = screen.getByTestId('service-open-hf-settings-qwen_vl');
      expect(hfBtn).toHaveTextContent(tt.services.openHfSettings);
      fireEvent.click(hfBtn);
      expect(onOpenHfSettings).toHaveBeenCalledTimes(1);
      const modelLink = screen.getByTestId('service-open-hf-model-qwen_vl');
      expect(modelLink).toHaveAttribute(
        'href',
        'https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate'
      );
      unmount();
    }
  });

  it('reports fine-grained HF token gated-repo scope errors distinctly from license denial in TR and EN', () => {
    const gatedModel: ModelEntry = {
      ...models[0],
      id: 'bilge-gemma3-27b-translate',
      name: 'BİLGE Gemma3 27B Translate',
      hf_repo: 'BILGEM-AI/Bilge-gemma3-27b-translate',
      requires_hf_token: true,
    };
    const rawFineGrained403 =
      '403 Client Error: Forbidden for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/main/config.json. Please enable access to public gated repositories in your fine-grained token settings to view this repository.';
    for (const lang of ['tr', 'en'] as const) {
      const tt = translations[lang];
      for (const errorCode of ['HF_TOKEN_SCOPE_INSUFFICIENT', undefined] as const) {
        const onOpenHfSettings = vi.fn();
        const { unmount } = render(
          <ServiceCard
            serviceId="qwen_vl"
            config={{ ...baseConfig, selected_model_id: gatedModel.id }}
            runtime={{
              ...baseRuntime,
              status: 'error',
              active_model_id: gatedModel.id,
              error_message: rawFineGrained403,
              error_code: errorCode,
            }}
            models={[gatedModel]}
            eligibleGpus={['A100', 'L4', 'T4']}
            t={tt}
            busy={false}
            useDriveCache={false}
            onConfigChange={vi.fn()}
            onStart={vi.fn()}
            onStop={vi.fn()}
            onOpenHfSettings={onOpenHfSettings}
            onOpenPlayground={vi.fn()}
          />
        );
        const box = screen.getByTestId('service-runtime-error');
        expect(box).toHaveTextContent(tt.errors.hfTokenScopeInsufficient);
        expect(box).not.toHaveTextContent(tt.errors.hfAccessDenied);
        expect(box).not.toHaveTextContent(tt.services.errorHint);
        const hfBtn = screen.getByTestId('service-open-hf-settings-qwen_vl');
        fireEvent.click(hfBtn);
        expect(onOpenHfSettings).toHaveBeenCalledTimes(1);
        expect(screen.getByTestId('service-open-hf-model-qwen_vl')).toHaveAttribute(
          'href',
          'https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate'
        );
        unmount();
      }
    }
  });

  it('renders localized checking_access stage without fake 0/8 and keeps Stop enabled while start awaits', () => {
    for (const lang of ['tr', 'en'] as const) {
      const tt = translations[lang];
      const onStop = vi.fn();
      const { unmount } = render(
        <ServiceCard
          serviceId="qwen_vl"
          config={baseConfig}
          runtime={{
            ...baseRuntime,
            status: 'starting',
            progress: {
              stage: 'checking_access',
              stage_index: 0,
              stage_total: 0,
              percent: null,
              detail: 'BILGEM-AI/Bilge-gemma3-27b-translate',
              last_log_line: null,
              updated_at: null,
            },
          }}
          models={models}
          t={tt}
          busy={true}
          stopping={false}
          useDriveCache={false}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={onStop}
          onOpenPlayground={vi.fn()}
        />
      );
      const card = screen.getByTestId('service-card-qwen_vl');
      expect(card).toHaveTextContent(tt.bootStages.checking_access);
      expect(card).toHaveTextContent('BILGEM-AI/Bilge-gemma3-27b-translate');
      expect(card).not.toHaveTextContent(tt.bootStages.provisioning_vm);
      expect(card).not.toHaveTextContent('0/8');
      const stopBtn = within(card).getByRole('button', { name: tt.services.stop });
      expect(stopBtn).toBeEnabled();
      expect(stopBtn).not.toHaveTextContent(tt.services.stopping);
      fireEvent.click(stopBtn);
      expect(onStop).toHaveBeenCalledTimes(1);
      unmount();
    }
  });
});

describe('ServiceCard copy', () => {
  it('shows the high-RAM state in the current language', () => {
    for (const tt of [translations.tr, translations.en]) {
      const { unmount, container } = render(
        <ServiceCard
          serviceId="qwen_vl"
          config={{ ...baseConfig, gpu: 'T4', high_mem: false }}
          runtime={baseRuntime}
          models={models}
          t={tt}
          busy={false}
          useDriveCache={false}
          onConfigChange={vi.fn()}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onOpenPlayground={vi.fn()}
        />
      );
      // New-machine settings are folded away until asked for.
      expect(screen.queryByRole('switch', { name: tt.services.highRam })).toBeNull();
      fireEvent.click(
        screen.getByRole('button', { name: new RegExp(tt.services.newMachineSettings) })
      );
      const sw = screen.getByRole('switch', { name: tt.services.highRam });
      expect(sw).toHaveAttribute('aria-checked', 'false');
      expect(sw.parentElement).toHaveTextContent(tt.services.highRam);
      expect(container).not.toHaveTextContent(/\bOFF\b/);
      unmount();
    }
  });
});

describe('ServiceCard censorship tag', () => {
  const renderWith = (model: ModelEntry, lang: 'en' | 'tr' = 'en') =>
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={{ ...baseConfig, selected_model_id: model.id }}
        runtime={baseRuntime}
        models={[model]}
        t={translations[lang]}
        busy={false}
        useDriveCache={false}
        driveStatus="disabled"
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />,
    );

  it('marks an uncensored model and an official one', () => {
    const { unmount } = renderWith({ ...models[0], uncensored: true });
    expect(screen.getByTestId('model-censor-tag-qwen_vl')).toHaveTextContent('Uncensored');
    unmount();
    renderWith({ ...models[0], id: 'bilge-9b-base', uncensored: false, requires_hf_token: true }, 'tr');
    expect(screen.getByTestId('model-censor-tag-qwen_vl')).toHaveTextContent('Resmî');
    expect(screen.getByText('HF Token')).toBeInTheDocument();
  });

  it('shows no tag for a custom model', () => {
    renderWith({ ...models[0], is_custom: true, uncensored: false });
    expect(screen.queryByTestId('model-censor-tag-qwen_vl')).not.toBeInTheDocument();
  });
});

describe('ServiceCard fallback GPU approval and machine picker', () => {
  const t = translations.en;
  const bigModel: ModelEntry = { ...models[0], id: 'big', name: 'Big', recommended_gpu: 'A100', vram_gb: 34 };
  const waiting: ServiceRuntimeState = {
    ...baseRuntime,
    status: 'starting',
    progress: {
      stage: 'provisioning_vm',
      stage_index: 1,
      stage_total: 8,
      percent: null,
      detail: 'Round 1/∞: busy (A100); cooldown 30s before round 2/∞...',
      last_log_line: null,
      updated_at: null,
    },
  };

  it('asks before trying another GPU and adds only the approved one', async () => {
    const user = userEvent.setup();
    const onConfigChange = vi.fn();
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={{ ...baseConfig, selected_model_id: 'big', gpu: 'A100', retry_gpus: [] }}
        runtime={waiting}
        models={[bigModel]}
        t={t}
        busy={false}
        onConfigChange={onConfigChange}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    expect(screen.getByTestId('service-retry-gpus-qwen_vl')).toHaveTextContent(t.services.retryNone);
    const ask = screen.getByTestId('service-retry-ask-qwen_vl');
    expect(ask).toHaveTextContent('A100 has no capacity right now');
    // 34 GB model: only H100 and G4 are offered, never L4/T4.
    expect(ask).not.toHaveTextContent('L4');
    await user.click(screen.getByRole('button', { name: 'Also try H100 (80 GB)' }));
    expect(onConfigChange).toHaveBeenCalledWith({ retry_gpus: ['H100'] });
  });

  it('approves a fallback GPU for this start only unless asked to remember it', async () => {
    const user = userEvent.setup();
    const onConfigChange = vi.fn();
    const onApproveFallbackOnce = vi.fn(async (gpu: GpuType) => [gpu]);
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={{ ...baseConfig, selected_model_id: 'big', gpu: 'A100', retry_gpus: [] }}
        runtime={waiting}
        models={[bigModel]}
        t={t}
        busy={false}
        onConfigChange={onConfigChange}
        onApproveFallbackOnce={onApproveFallbackOnce}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    await user.click(screen.getByRole('button', { name: 'Also try H100 (80 GB)' }));
    expect(onApproveFallbackOnce).toHaveBeenCalledWith('H100');
    // Nothing is saved, the saved list still reads "None", and H100 is not offered again.
    expect(onConfigChange).not.toHaveBeenCalled();
    expect(await screen.findByTestId('service-retry-once-qwen_vl')).toHaveTextContent('H100');
    expect(screen.getByTestId('service-retry-gpus-qwen_vl')).toHaveTextContent(t.services.retryNone);
    expect(screen.queryByRole('button', { name: 'Also try H100 (80 GB)' })).toBeNull();

    await user.click(screen.getByRole('checkbox', { name: t.services.retryAskRemember }));
    await user.click(screen.getByRole('button', { name: 'Also try G4 (96 GB)' }));
    expect(onConfigChange).toHaveBeenCalledWith({ retry_gpus: ['G4'] });
    expect(onApproveFallbackOnce).toHaveBeenCalledTimes(1);
  });

  it('never offers a one-time approval for Blender, whose VM is kept across starts', async () => {
    const user = userEvent.setup();
    const onConfigChange = vi.fn();
    const onApproveFallbackOnce = vi.fn(async (gpu: GpuType) => [gpu]);
    render(
      <ServiceCard
        serviceId="blender"
        config={{ ...baseConfig, selected_model_id: 'big', gpu: 'A100', retry_gpus: [] }}
        runtime={{ ...waiting, service: 'blender' }}
        models={[bigModel]}
        t={t}
        busy={false}
        onConfigChange={onConfigChange}
        onApproveFallbackOnce={onApproveFallbackOnce}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    expect(screen.queryByRole('checkbox', { name: t.services.retryAskRemember })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Also try H100 (80 GB)' }));
    expect(onConfigChange).toHaveBeenCalledWith({ retry_gpus: ['H100'] });
    expect(onApproveFallbackOnce).not.toHaveBeenCalled();
  });

  it('does not ask while the first attempt is still running', () => {
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={{ ...baseConfig, selected_model_id: 'big', gpu: 'A100', retry_gpus: [] }}
        runtime={{
          ...waiting,
          progress: { ...waiting.progress!, detail: 'Round 1/∞: provisioning A100 (40 GB VRAM)...' },
        }}
        models={[bigModel]}
        t={t}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    expect(screen.queryByTestId('service-retry-ask-qwen_vl')).toBeNull();
  });

  it('starts on a picked idle machine instead of requesting a new VM', async () => {
    const user = userEvent.setup();
    const onStart = vi.fn();
    const onStartOnMachine = vi.fn();
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={baseRuntime}
        models={models}
        machines={[
          {
            id: 'ep-spare',
            account_id: null,
            name: 'colabdash-machine-ab12cd',
            endpoint: 'ep-spare',
            hardware: 'L4',
            shape: 'Standard',
            variant: 'GPU',
            origin: 'dashboard',
            service: null,
            first_seen_at: new Date(0).toISOString(),
            can_stop: true,
            load: null,
          },
        ]}
        t={t}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={onStart}
        onStartOnMachine={onStartOnMachine}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    const field = screen.getByTestId('service-where-qwen_vl');
    await user.click(field.querySelector('button')!);
    // Running machines come first, under their own heading, then the GPU types.
    expect(screen.getByRole('listbox')).toHaveTextContent(t.services.whereMachines);
    expect(screen.getByRole('listbox')).toHaveTextContent(t.services.whereNew);
    await user.click(screen.getByRole('option', { name: /colabdash-machine-ab12cd/ }));
    expect(field).toHaveTextContent(t.services.machineHint);
    // Fallback GPUs and High-RAM only apply to a new machine.
    expect(screen.queryByTestId('service-retry-gpus-qwen_vl')).toBeNull();
    await user.click(screen.getByRole('button', { name: t.services.startOnMachine }));
    expect(onStartOnMachine).toHaveBeenCalledWith('ep-spare');
    expect(onStart).not.toHaveBeenCalled();
  });

  it('lists only GPU types when no idle machine fits, and blocks the too-small ones', async () => {
    const user = userEvent.setup();
    const onConfigChange = vi.fn();
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={{ ...baseConfig, selected_model_id: 'big', gpu: 'A100' }}
        runtime={baseRuntime}
        models={[bigModel]}
        machines={[]}
        t={t}
        busy={false}
        onConfigChange={onConfigChange}
        onStart={vi.fn()}
        onStartOnMachine={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    await user.click(screen.getByTestId('service-where-qwen_vl').querySelector('button')!);
    expect(screen.getByRole('listbox')).not.toHaveTextContent(t.services.whereMachines);
    // 34 GB model: L4 (24 GB) is shown but cannot be picked.
    expect(screen.getByRole('option', { name: /^L4/ })).toBeDisabled();
    await user.click(screen.getByRole('option', { name: /^H100/ }));
    expect(onConfigChange).toHaveBeenCalledWith({
      gpu: 'H100',
      high_mem: false,
      model_gpus: { big: { gpu: 'H100', high_mem: false } },
    });
  });

  it('hides the machine picker when no idle machine fits', () => {
    render(
      <ServiceCard
        serviceId="qwen_vl"
        config={baseConfig}
        runtime={baseRuntime}
        models={models}
        machines={[]}
        t={t}
        busy={false}
        onConfigChange={vi.fn()}
        onStart={vi.fn()}
        onStartOnMachine={vi.fn()}
        onStop={vi.fn()}
        onOpenPlayground={vi.fn()}
      />
    );
    expect(screen.getByTestId('service-where-qwen_vl')).not.toHaveTextContent(
      t.services.whereMachines
    );
  });
});
