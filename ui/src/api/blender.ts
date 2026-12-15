import type {
  CliShimStatus,
  SkillInstallResult,
  SkillTargetId,
  SkillTargetStatus,
} from '../types/api';
import { invoke, isTauriEnv } from './client';

/**
 * Blender skill / CLI shortcut commands (WP-K contract). Outside Tauri (browser preview, Vitest)
 * these run against an in-memory mock so the UI can be exercised without the backend.
 */

const MOCK_BUNDLED_VERSION = '1.0.0';

const MOCK_APP_VERSION = '0.5.1';

interface MockBlenderState {
  targets: SkillTargetStatus[];
  /** Custom folders the mock "installed" into (normalized path -> state). */
  customInstalls: Record<string, SkillTargetStatus>;
  shim: CliShimStatus;
}

function freshMockState(): MockBlenderState {
  return {
    targets: [
      {
        id: 'claude',
        path: '~/.claude/skills/colab-blender/SKILL.md',
        state: 'not_installed',
        installed_version: null,
        bundled_version: MOCK_BUNDLED_VERSION,
      },
      {
        id: 'codex',
        path: '~/.agents/skills/colab-blender/SKILL.md',
        state: 'not_installed',
        installed_version: null,
        bundled_version: MOCK_BUNDLED_VERSION,
      },
      {
        id: 'antigravity',
        path: '~/.gemini/config/skills/colab-blender/SKILL.md',
        state: 'tool_not_installed',
        installed_version: null,
        bundled_version: MOCK_BUNDLED_VERSION,
      },
    ],
    customInstalls: {},
    shim: {
      path: '~/.local/bin/colab-blender',
      installed: false,
      on_path: true,
      command: 'colab-dashboard blender',
      target_exists: false,
      target_version: null,
      app_version: MOCK_APP_VERSION,
      needs_reinstall: false,
      update_available: false,
      conflict: false,
      system_provided: false,
    },
  };
}

let mock = freshMockState();

/** Test hook: restores the in-memory mock to its initial state. */
export function resetMockBlenderState(): void {
  mock = freshMockState();
}

/** Test hook: overrides a mock skill target. */
export function setMockSkillTarget(target: SkillTargetStatus): void {
  const idx = mock.targets.findIndex((x) => x.id === target.id);
  if (idx >= 0) mock.targets[idx] = target;
  else mock.targets.push(target);
}

/** Test hook: overrides fields of the mock CLI shortcut status. */
export function setMockCliShim(patch: Partial<CliShimStatus>): void {
  mock.shim = { ...mock.shim, ...patch };
}

function normalizeCustomPath(raw: string | null | undefined): string {
  return (raw ?? '').trim().replace(/[\\/]+$/, '');
}

/** The mock's custom row: mirrors the backend rules (empty, invalid, or a real folder state). */
function mockCustomTarget(customPath: string | null | undefined): SkillTargetStatus {
  const base: SkillTargetStatus = {
    id: 'custom',
    path: '',
    state: 'not_installed',
    installed_version: null,
    bundled_version: MOCK_BUNDLED_VERSION,
  };
  const dir = normalizeCustomPath(customPath);
  if (!dir) return base;
  const absolute = dir.startsWith('/') || /^[A-Za-z]:[\\/]/.test(dir);
  if (!absolute || dir.split(/[\\/]/).includes('..')) return { ...base, state: 'invalid_path' };
  return mock.customInstalls[dir] ?? { ...base, path: `${dir}/colab-blender/SKILL.md` };
}

/**
 * Status of every skill target. `customPath` is the folder typed for the custom row; without it
 * the backend cannot know which folder to inspect and reports the row as not installed.
 */
export async function getBlenderSkillTargets(
  customPath?: string | null
): Promise<SkillTargetStatus[]> {
  const trimmed = customPath?.trim() || null;
  if (!isTauriEnv()) {
    return structuredClone([
      ...mock.targets.filter((x) => x.id !== 'custom'),
      mock.targets.find((x) => x.id === 'custom' && !trimmed) ?? mockCustomTarget(trimmed),
    ]);
  }
  return invoke<SkillTargetStatus[]>('get_blender_skill_targets', { customPath: trimmed });
}

export async function installBlenderSkill(
  target: SkillTargetId,
  customPath: string | null,
  overwriteModified: boolean
): Promise<SkillInstallResult> {
  if (!isTauriEnv()) {
    const entry =
      target === 'custom' ? mockCustomTarget(customPath) : mock.targets.find((x) => x.id === target);
    if (!entry || entry.state === 'invalid_path') {
      throw new Error('Skill install failed: custom folder does not exist');
    }
    if (entry.state === 'managed_externally' || entry.state === 'tool_not_installed') {
      throw new Error('Skill target is managed externally: not changed');
    }
    if (entry.state === 'locally_modified' && !overwriteModified) {
      throw new Error('Skill was modified locally: confirm to overwrite');
    }
    const backup = entry.state === 'locally_modified' ? `${entry.path}.bak` : null;
    entry.state = 'up_to_date';
    entry.installed_version = MOCK_BUNDLED_VERSION;
    if (target === 'custom') mock.customInstalls[normalizeCustomPath(customPath)] = entry;
    return { path: entry.path, version: MOCK_BUNDLED_VERSION, backup_path: backup };
  }
  return invoke<SkillInstallResult>('install_blender_skill', {
    target,
    customPath,
    overwriteModified,
  });
}

export async function getCliShimStatus(): Promise<CliShimStatus> {
  if (!isTauriEnv()) return structuredClone(mock.shim);
  return invoke<CliShimStatus>('get_cli_shim_status');
}

export async function installCliShim(): Promise<CliShimStatus> {
  if (!isTauriEnv()) {
    if (mock.shim.conflict) {
      throw new Error(
        `CLI shortcut install failed: ${mock.shim.path} already exists and was not created by Colab Dashboard`
      );
    }
    mock.shim = {
      ...mock.shim,
      installed: true,
      command: 'colab-blender',
      target_exists: true,
      target_version: mock.shim.app_version ?? MOCK_APP_VERSION,
      needs_reinstall: false,
      update_available: false,
    };
    return structuredClone(mock.shim);
  }
  return invoke<CliShimStatus>('install_cli_shim');
}
