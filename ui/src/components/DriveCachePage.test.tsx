import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DriveCachePage } from './DriveCachePage';
import { translations } from '../i18n/translations';
import type { AppConfig, DriveCacheInventory, DriveConnectionState } from '../types/api';

const getInventoryMock = vi.fn();
const trashRepoMock = vi.fn();

vi.mock('../api/tauri', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/tauri')>();
  return {
    ...actual,
    getDriveCacheInventory: (...args: unknown[]) => getInventoryMock(...args),
    trashDriveCacheRepo: (...args: unknown[]) => trashRepoMock(...args),
  };
});

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  return {
    api_port: 8765,
    api_key: 'sk-colab-test',
    auto_wake: true,
    close_to_tray: true,
    hf_token: null,
    use_drive_cache: true,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    daily_cu_limit: null,
    session_cu_limit: null,
    language: 'en',
    tutorial_completed: true,
    completed_tour_sections: [],
    services: {
      qwen_vl: {
        selected_model_id: 'qwen38-27b',
        gpu: 'A100',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18001,
      },
      flux: {
        selected_model_id: 'krea-2-turbo-standard',
        gpu: 'A100',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18002,
      },
      tts_tr: {
        selected_model_id: 'coqui-xtts-v2-tr',
        gpu: 'T4',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18003,
      },
      blender: {
        selected_model_id: 'blender-5.2-lts',
        gpu: 'L4',
        high_mem: false,
        idle_timeout_minutes: 15,
        local_port: 18004,
      },
    },
    custom_models: [],
    ...overrides,
  };
}

function makeDriveState(overrides: Partial<DriveConnectionState> = {}): DriveConnectionState {
  return {
    drive_status: 'configured',
    drive_auth_url: null,
    drive_error: null,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    drive_persistent_configured: true,
    ...overrides,
  };
}

function makeInventory(overrides: Partial<DriveCacheInventory> = {}): DriveCacheInventory {
  return {
    scope: 'scope-acct-1-cache',
    summary: {
      drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
      remote_subpath: 'colab-dashboard-cache',
      desktop_auth_configured: true,
      exists: true,
      total_bytes: 23_780_000_000,
      file_count: 6,
      drive_used_gb: 42.5,
      drive_total_gb: 100,
      entries: [],
    },
    repos: [
      {
        slug: 'models--Qwen--Qwen3.8-27B',
        repo_id: 'Qwen/Qwen3.8-27B',
        bytes: 16_000_000_000,
        status: 'verified',
        removable: true,
        files: [
          { path: 'config.json', bytes: 2_048, modified: '2026-12-10T11:20:00Z' },
          {
            path: 'weights/model-00001.safetensors',
            bytes: 15_999_997_952,
            modified: '2026-12-10T11:28:00Z',
          },
        ],
      },
      {
        slug: 'models--unsloth--Krea-2-Turbo',
        repo_id: 'unsloth/Krea-2-Turbo',
        bytes: 5_000_000_000,
        status: 'partial',
        removable: true,
        files: [
          {
            path: 'transformer/model.safetensors.incomplete',
            bytes: 5_000_000_000,
            modified: '2026-12-14T18:14:00Z',
          },
        ],
      },
      {
        slug: 'models--coqui--XTTS-v2',
        repo_id: 'coqui/XTTS-v2',
        bytes: 2_000_000_000,
        status: 'mismatch',
        removable: true,
        files: [
          { path: 'model.pth', bytes: 2_000_000_000, modified: '2026-12-08T09:15:00Z' },
        ],
      },
      {
        slug: 'models--custom--pinned',
        repo_id: 'custom/pinned',
        bytes: 780_000_000,
        status: 'unverified',
        removable: false,
        files: [{ path: 'pinned.bin', bytes: 780_000_000, modified: null }],
      },
    ],
    ...overrides,
  };
}

describe('DriveCachePage', () => {
  beforeEach(() => {
    getInventoryMock.mockReset();
    trashRepoMock.mockReset();
  });

  it('shows disabled state without fetching inventory and links to Drive settings', async () => {
    const user = userEvent.setup();
    const onOpenDriveSettings = vi.fn();

    render(
      <DriveCachePage
        config={makeConfig({ use_drive_cache: false })}
        driveState={makeDriveState({ drive_status: 'disabled', drive_persistent_configured: false })}
        t={translations.en}
        onOpenDriveSettings={onOpenDriveSettings}
      />
    );

    expect(getInventoryMock).not.toHaveBeenCalled();
    expect(screen.getByTestId('drive-cache-disabled-state')).toBeInTheDocument();

    await user.click(screen.getByTestId('drive-cache-disabled-settings-btn'));
    expect(onOpenDriveSettings).toHaveBeenCalledTimes(1);
  });

  it('shows connection/setup state when desktop Drive auth is not configured', async () => {
    const user = userEvent.setup();
    const onOpenDriveSettings = vi.fn();
    getInventoryMock.mockResolvedValueOnce(
      makeInventory({
        summary: {
          ...makeInventory().summary,
          desktop_auth_configured: false,
          exists: false,
          total_bytes: 0,
          file_count: 0,
        },
        repos: [],
      })
    );

    render(
      <DriveCachePage
        config={makeConfig({ use_drive_cache: true })}
        driveState={makeDriveState({ drive_persistent_configured: false })}
        t={translations.en}
        onOpenDriveSettings={onOpenDriveSettings}
      />
    );

    expect(await screen.findByTestId('drive-cache-setup-state')).toBeInTheDocument();
    await user.click(screen.getByTestId('drive-cache-setup-settings-btn'));
    expect(onOpenDriveSettings).toHaveBeenCalledTimes(1);
  });

  it('renders usage, quota, status filters, search, sort, and file drilldown', async () => {
    const user = userEvent.setup();
    getInventoryMock.mockResolvedValueOnce(makeInventory());

    render(
      <DriveCachePage
        config={makeConfig()}
        driveState={makeDriveState()}
        t={translations.en}
        onOpenDriveSettings={vi.fn()}
      />
    );

    await screen.findByTestId('drive-cache-repo-list');
    expect(screen.getByTestId('drive-cache-usage-card')).toHaveTextContent('22.15 GB');
    expect(screen.getByTestId('drive-cache-quota-card')).toHaveTextContent('42.5 / 100 GB');

    // Status badges and non-removable guard
    expect(screen.getByTestId('drive-cache-status-models--Qwen--Qwen3.8-27B')).toHaveTextContent(
      'Verified'
    );
    expect(screen.getByTestId('drive-cache-locked-models--custom--pinned')).toBeInTheDocument();
    expect(
      screen.queryByTestId('drive-cache-trash-btn-models--custom--pinned')
    ).not.toBeInTheDocument();

    // Default sort is size_desc (largest first)
    const getOrder = () =>
      within(screen.getByTestId('drive-cache-repo-list'))
        .getAllByTestId(/^drive-cache-repo-models--/)
        .map((el) => el.getAttribute('data-testid'));

    expect(getOrder()).toEqual([
      'drive-cache-repo-models--Qwen--Qwen3.8-27B',
      'drive-cache-repo-models--unsloth--Krea-2-Turbo',
      'drive-cache-repo-models--coqui--XTTS-v2',
      'drive-cache-repo-models--custom--pinned',
    ]);

    // Sort by status (issues first: mismatch -> partial -> unverified -> verified)
    await user.click(screen.getByRole('button', { name: translations.en.driveCache.sortLabel }));
    await user.click(
      screen.getByRole('option', { name: translations.en.driveCache.sortOptions.status })
    );
    expect(getOrder()).toEqual([
      'drive-cache-repo-models--coqui--XTTS-v2',
      'drive-cache-repo-models--unsloth--Krea-2-Turbo',
      'drive-cache-repo-models--custom--pinned',
      'drive-cache-repo-models--Qwen--Qwen3.8-27B',
    ]);

    // Filter by status
    await user.click(screen.getByTestId('drive-cache-filter-partial'));
    expect(getOrder()).toEqual(['drive-cache-repo-models--unsloth--Krea-2-Turbo']);
    await user.click(screen.getByTestId('drive-cache-filter-all'));

    // Search matches nested file path
    await user.type(screen.getByTestId('drive-cache-search'), 'pinned.bin');
    expect(getOrder()).toEqual(['drive-cache-repo-models--custom--pinned']);
    await user.click(screen.getByRole('button', { name: translations.en.driveCache.clearSearch }));

    // Drilldown shows status note (verified = manifest sizes matched, not checksum) and files
    await user.click(screen.getByTestId('drive-cache-expand-models--Qwen--Qwen3.8-27B'));
    const drilldown = screen.getByTestId('drive-cache-files-models--Qwen--Qwen3.8-27B');
    expect(drilldown).toHaveTextContent(translations.en.driveCache.statusNotes.verified);
    expect(drilldown).toHaveTextContent('weights/model-00001.safetensors');
    expect(drilldown).toHaveTextContent('config.json');

    // Null modified time displays em-dash
    await user.click(screen.getByTestId('drive-cache-expand-models--custom--pinned'));
    const pinnedFiles = screen.getByTestId('drive-cache-files-models--custom--pinned');
    expect(pinnedFiles).toHaveTextContent('pinned.bin');
    expect(pinnedFiles).toHaveTextContent('—');
  });

  it('requires explicit confirmation with re-download warning, trashes repo, and refreshes inventory', async () => {
    const user = userEvent.setup();
    const onToast = vi.fn();
    const initial = makeInventory();
    const afterTrash = makeInventory({
      repos: initial.repos.filter((r) => r.slug !== 'models--coqui--XTTS-v2'),
      summary: {
        ...initial.summary,
        total_bytes: initial.summary.total_bytes - 2_000_000_000,
        file_count: 5,
      },
    });
    getInventoryMock.mockResolvedValueOnce(initial).mockResolvedValueOnce(afterTrash);

    let resolveTrash!: () => void;
    trashRepoMock.mockImplementationOnce(
      () =>
        new Promise<void>((res) => {
          resolveTrash = res;
        })
    );

    render(
      <DriveCachePage
        config={makeConfig()}
        driveState={makeDriveState()}
        t={translations.en}
        onOpenDriveSettings={vi.fn()}
        onToast={onToast}
      />
    );

    await screen.findByTestId('drive-cache-repo-list');
    await user.click(screen.getByTestId('drive-cache-trash-btn-models--coqui--XTTS-v2'));

    const modal = screen.getByTestId('drive-cache-trash-modal');
    expect(modal).toHaveTextContent('coqui/XTTS-v2');
    expect(screen.getByTestId('drive-cache-redownload-warning')).toHaveTextContent(/re-downloaded/i);

    await user.click(screen.getByTestId('drive-cache-trash-confirm'));
    expect(trashRepoMock).toHaveBeenCalledWith('models--coqui--XTTS-v2', 'scope-acct-1-cache');
    expect(screen.getByTestId('drive-cache-trash-confirm')).toBeDisabled();
    expect(screen.getByTestId('drive-cache-trash-cancel')).toBeDisabled();

    resolveTrash();

    await waitFor(() => {
      expect(screen.queryByTestId('drive-cache-trash-modal')).not.toBeInTheDocument();
    });
    await waitFor(() => {
      expect(
        screen.queryByTestId('drive-cache-repo-models--coqui--XTTS-v2')
      ).not.toBeInTheDocument();
    });
    expect(getInventoryMock).toHaveBeenCalledTimes(2);
    expect(onToast).toHaveBeenCalledWith(
      translations.en.driveCache.trashedToast.replace('{repo}', 'coqui/XTTS-v2')
    );
  });

  it('surfaces inventory load and trash errors cleanly and allows retry', async () => {
    const user = userEvent.setup();
    getInventoryMock
      .mockRejectedValueOnce(new Error('Drive API temporarily unavailable'))
      .mockResolvedValueOnce(makeInventory());

    render(
      <DriveCachePage
        config={makeConfig()}
        driveState={makeDriveState()}
        t={translations.en}
        onOpenDriveSettings={vi.fn()}
      />
    );

    const errBox = await screen.findByTestId('drive-cache-error');
    expect(errBox).toHaveTextContent(/Drive API temporarily unavailable/);

    await user.click(screen.getByTestId('drive-cache-retry-btn'));
    await screen.findByTestId('drive-cache-repo-list');

    trashRepoMock.mockRejectedValueOnce(new Error('Scope expired'));
    await user.click(screen.getByTestId('drive-cache-trash-btn-models--coqui--XTTS-v2'));
    await user.click(screen.getByTestId('drive-cache-trash-confirm'));

    const trashErr = await screen.findByTestId('drive-cache-trash-error');
    expect(trashErr).toHaveTextContent(/Scope expired/);
    expect(screen.getByTestId('drive-cache-trash-cancel')).not.toBeDisabled();
  });

  it('renders localized Turkish copy when language is tr', async () => {
    getInventoryMock.mockResolvedValueOnce(makeInventory());

    render(
      <DriveCachePage
        config={makeConfig({ language: 'tr' })}
        driveState={makeDriveState()}
        t={translations.tr}
        onOpenDriveSettings={vi.fn()}
      />
    );

    await screen.findByTestId('drive-cache-repo-list');
    expect(screen.getByRole('heading', { name: translations.tr.driveCache.title })).toBeInTheDocument();
    expect(screen.getByTestId('drive-cache-status-models--Qwen--Qwen3.8-27B')).toHaveTextContent(
      translations.tr.driveCache.status.verified
    );
    expect(screen.getByTestId('drive-cache-quota-card')).toHaveTextContent('42,5 / 100 GB');
  });
});
