import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
let tauriEnv = true;

vi.mock('../client', () => ({
  isTauriEnv: () => tauriEnv,
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { getDriveCacheInventory, trashDriveCacheRepo } from '../services';
import { mockState, resetMockDriveCacheRepos } from '../mock';

describe('Drive cache inventory & trash API', () => {
  const prevPersistent = mockState.drive.drive_persistent_configured;

  beforeEach(() => {
    invokeMock.mockReset();
    resetMockDriveCacheRepos();
    tauriEnv = true;
  });

  afterEach(() => {
    mockState.drive.drive_persistent_configured = prevPersistent;
    resetMockDriveCacheRepos();
  });

  it('invokes drive_cache_inventory and trash_drive_cache_repo with exact contract args in Tauri', async () => {
    const sample = {
      scope: 'acct-1:/content/drive/MyDrive/colab-dashboard-cache',
      summary: {
        drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
        remote_subpath: 'colab-dashboard-cache',
        desktop_auth_configured: true,
        exists: true,
        total_bytes: 1024,
        file_count: 1,
        drive_used_gb: 5.0,
        drive_total_gb: 15.0,
        entries: [],
      },
      repos: [],
    };
    invokeMock.mockResolvedValueOnce(sample);
    const inv = await getDriveCacheInventory();
    expect(invokeMock).toHaveBeenCalledWith('drive_cache_inventory');
    expect(inv).toEqual(sample);

    invokeMock.mockResolvedValueOnce(undefined);
    await trashDriveCacheRepo('models--Qwen--Qwen3.8-27B', sample.scope);
    expect(invokeMock).toHaveBeenCalledWith('trash_drive_cache_repo', {
      slug: 'models--Qwen--Qwen3.8-27B',
      scope: sample.scope,
    });
  });

  it('provides realistic mock inventory, enforces scope and removable guard, and mutates mock state', async () => {
    tauriEnv = false;
    mockState.drive.drive_persistent_configured = true;

    const inv = await getDriveCacheInventory();
    expect(inv.summary.desktop_auth_configured).toBe(true);
    expect(inv.repos.length).toBeGreaterThanOrEqual(4);
    expect(inv.repos.map((r) => r.status).sort()).toEqual([
      'mismatch',
      'partial',
      'unverified',
      'verified',
    ]);

    const removable = inv.repos.find((r) => r.removable)!;
    const locked = inv.repos.find((r) => !r.removable)!;
    expect(removable).toBeTruthy();
    expect(locked).toBeTruthy();

    await expect(trashDriveCacheRepo(removable.slug, 'wrong-scope')).rejects.toThrow(/scope/i);
    await expect(trashDriveCacheRepo(locked.slug, inv.scope)).rejects.toThrow(/cannot be moved/i);

    await trashDriveCacheRepo(removable.slug, inv.scope);
    const after = await getDriveCacheInventory();
    expect(after.repos.some((r) => r.slug === removable.slug)).toBe(false);
    expect(after.summary.total_bytes).toBeLessThan(inv.summary.total_bytes);
  });
});
