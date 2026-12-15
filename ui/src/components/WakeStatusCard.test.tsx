import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { WakeStatusCard } from './WakeStatusCard';
import { translations } from '../i18n/translations';
import type { ServiceRuntimeState } from '../types/api';

const startingRuntime: ServiceRuntimeState = {
  service: 'qwen_vl',
  status: 'starting',
  session_name: 'colabdash-qwen_vl',
  active_model_id: 'qwen25-vl-7b',
  local_port: 18001,
  started_at: null,
  last_activity_at: null,
  error_message: null,
  tunnel_connected: false,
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

describe('WakeStatusCard Drive auth & error surfacing', () => {
  const t = translations.en;

  it('renders Drive authorization box when booting with auth_required and calls onConfirmDriveAuth', async () => {
    const user = userEvent.setup();
    const onConfirmDriveAuth = vi.fn().mockResolvedValue(undefined);
    render(
      <WakeStatusCard
        runtime={startingRuntime}
        autoWake={true}
        isWaiting={true}
        t={t}
        driveState={{
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?wake=1',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
        onConfirmDriveAuth={onConfirmDriveAuth}
      />
    );

    const authBox = screen.getByTestId('wake-drive-auth-box');
    expect(authBox).toHaveTextContent('https://accounts.google.com/o/oauth2/auth?wake=1');
    await user.click(screen.getByRole('button', { name: /Confirm Drive Authorized/i }));
    expect(onConfirmDriveAuth).toHaveBeenCalledTimes(1);
  });

  it('renders drive_error fallback notice while booting', () => {
    render(
      <WakeStatusCard
        runtime={startingRuntime}
        autoWake={true}
        isWaiting={true}
        t={t}
        driveState={{
          drive_status: 'error',
          drive_auth_url: null,
          drive_error: 'Drive mount timed out after 90s',
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
      />
    );

    expect(screen.getByText('Drive mount timed out after 90s')).toBeInTheDocument();
  });

  it('never shows local paths or tokens from drive_error', () => {
    render(
      <WakeStatusCard
        runtime={startingRuntime}
        autoWake={true}
        isWaiting={true}
        t={t}
        driveState={{
          drive_status: 'error',
          drive_auth_url: null,
          drive_error: 'mount failed: /' + 'home/alice/.cache/drive ya29' + '.abcdefghijkl',
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        }}
      />
    );
    const box = screen.getByTestId('wake-drive-error');
    expect(box).toHaveTextContent('mount failed');
    expect(box).toHaveTextContent(t.drive.errorTitle);
    expect(box).toHaveTextContent(t.drive.errorHint);
    expect(box.textContent).not.toMatch(/\/home\/alice|ya29\.abc/);
  });

  it('renders localized checking_access stage with indeterminate progress and no 0/8 counter', () => {
    const tr = translations.tr;
    render(
      <WakeStatusCard
        runtime={{
          ...startingRuntime,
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
        autoWake={true}
        isWaiting={true}
        t={tr}
      />
    );
    expect(screen.getByText(tr.bootStages.checking_access)).toBeInTheDocument();
    expect(screen.getByText('BILGEM-AI/Bilge-gemma3-27b-translate')).toBeInTheDocument();
    expect(screen.queryByText(tr.bootStages.provisioning_vm)).toBeNull();
    expect(screen.queryByText('0/8')).toBeNull();
    const bar = screen.getByRole('progressbar', { name: tr.bootStages.checking_access });
    expect(bar).not.toHaveAttribute('aria-valuenow');
  });

  it('shows auto-checking and manual-fallback Drive auth states with manual Confirm always available', () => {
    const onConfirm = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(
      <WakeStatusCard
        runtime={startingRuntime}
        autoWake={true}
        isWaiting={true}
        t={t}
        driveState={{
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?mock=13',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
          drive_auth_auto_detect: 'checking',
        }}
        onConfirmDriveAuth={onConfirm}
      />
    );
    expect(screen.getByTestId('wake-drive-auth-auto-checking')).toHaveTextContent(
      t.drive.authAutoChecking
    );
    expect(screen.queryByTestId('wake-drive-auth-manual-fallback')).toBeNull();
    expect(screen.getByRole('button', { name: t.drive.confirmAuth })).toBeEnabled();

    rerender(
      <WakeStatusCard
        runtime={startingRuntime}
        autoWake={true}
        isWaiting={true}
        t={translations.tr}
        driveState={{
          drive_status: 'auth_required',
          drive_auth_url: 'https://accounts.google.com/o/oauth2/auth?mock=13',
          drive_error: null,
          drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
          drive_auth_auto_detect: 'manual_only',
        }}
        onConfirmDriveAuth={onConfirm}
      />
    );
    expect(screen.getByTestId('wake-drive-auth-manual-fallback')).toHaveTextContent(
      translations.tr.drive.authManualFallback
    );
    expect(screen.getByRole('button', { name: translations.tr.drive.confirmAuth })).toBeEnabled();
  });
});
