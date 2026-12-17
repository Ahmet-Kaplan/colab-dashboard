import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { QuickLaunchBar } from './QuickLaunchBar';
import { translations } from '../i18n/translations';
import type { DriveConnectionState, ServiceId, ServiceRuntimeState } from '../types/api';

function makeServices(): Record<ServiceId, ServiceRuntimeState> {
  return {
    qwen_vl: {
      service: 'qwen_vl',
      status: 'sleeping',
      session_name: 'colabdash-qwen_vl',
      active_model_id: null,
      local_port: 18001,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
    },
    flux: {
      service: 'flux',
      status: 'running',
      session_name: 'colabdash-flux',
      active_model_id: 'krea-2-turbo-standard',
      local_port: 18002,
      started_at: '2026-12-07T00:00:00Z',
      last_activity_at: '2026-12-07T00:00:00Z',
      error_message: null,
      tunnel_connected: true,
    },
    tts_tr: {
      service: 'tts_tr',
      status: 'sleeping',
      session_name: 'colabdash-tts_tr',
      active_model_id: null,
      local_port: 18003,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
    },
    blender: {
      service: 'blender',
      status: 'sleeping',
      session_name: 'colabdash-blender',
      active_model_id: null,
      local_port: 18004,
      started_at: null,
      last_activity_at: null,
      error_message: null,
      tunnel_connected: false,
    },
  };
}

const baseDrive: DriveConnectionState = {
  drive_status: 'configured',
  drive_auth_url: null,
  drive_error: null,
  drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
  drive_persistent_configured: false,
};

describe('QuickLaunchBar', () => {
  it('offers no Blender tab (it has no prompt box)', () => {
    render(
      <QuickLaunchBar
        t={translations.en}
        fastMode={false}
        useDriveCache={false}
        driveState={baseDrive}
        services={makeServices()}
        onToggleFastMode={vi.fn()}
        onSetupDrive={vi.fn()}
        onSubmit={vi.fn()}
      />
    );
    expect(screen.queryByTestId('quick-launch-tab-blender')).not.toBeInTheDocument();
    expect(screen.getByTestId('quick-launch-tab-flux')).toBeInTheDocument();
  });

  it('switches modes and dispatches 1-click prompt submit', () => {
    const onSubmit = vi.fn();
    render(
      <QuickLaunchBar
        t={translations.tr}
        fastMode={true}
        useDriveCache={true}
        driveState={baseDrive}
        services={makeServices()}
        onToggleFastMode={vi.fn()}
        onSetupDrive={vi.fn()}
        onSubmit={onSubmit}
      />
    );

    const submitBtn = screen.getByTestId('quick-launch-submit');
    expect(submitBtn.textContent).toBe('Üret');

    fireEvent.click(screen.getByTestId('quick-launch-tab-tts_tr'));
    expect(submitBtn.textContent).toBe('Seslendir');

    const input = screen.getByTestId('quick-launch-input');
    fireEvent.change(input, { target: { value: 'Merhaba dünya' } });
    fireEvent.click(submitBtn);

    expect(onSubmit).toHaveBeenCalledWith('tts_tr', 'Merhaba dünya');
    expect((input as HTMLInputElement).value).toBe('');
  });

  it('toggles fast mode and triggers 1-click Drive setup when not ready', () => {
    const onToggleFastMode = vi.fn();
    const onSetupDrive = vi.fn();
    render(
      <QuickLaunchBar
        t={translations.en}
        fastMode={false}
        useDriveCache={true}
        driveState={baseDrive}
        services={makeServices()}
        onToggleFastMode={onToggleFastMode}
        onSetupDrive={onSetupDrive}
        onSubmit={vi.fn()}
      />
    );

    fireEvent.click(screen.getByTestId('quick-launch-fast-mode'));
    expect(onToggleFastMode).toHaveBeenCalledWith(true);

    const drivePill = screen.getByTestId('quick-launch-drive-pill');
    expect(drivePill.textContent).toContain(translations.en.quickLaunch.driveSetupPill);
    fireEvent.click(drivePill);
    expect(onSetupDrive).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['configured', true, 'Drive configured'],
    ['mounted', false, 'Drive Ready'],
    ['mounted', true, 'Drive Ready'],
  ] as const)('shows the %s VM state with saved login %s and a fallback notice', (status, saved, label) => {
    const services = makeServices();
    services.flux.fallback_from_model_id = 'krea-2-turbo-standard';
    render(
      <QuickLaunchBar
        t={translations.en}
        fastMode={true}
        useDriveCache={true}
        driveState={{ ...baseDrive, drive_status: status, drive_persistent_configured: saved }}
        services={services}
        onToggleFastMode={vi.fn()}
        onSetupDrive={vi.fn()}
        onSubmit={vi.fn()}
      />
    );

    expect(screen.getByTestId('quick-launch-drive-pill').textContent).toBe(label);
    expect(screen.getByTestId('quick-launch-fallback-notice').textContent).toContain(
      'krea-2-turbo-standard'
    );
  });
});
