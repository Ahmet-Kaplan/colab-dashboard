import type { DarkSelectOption } from '../components/DarkSelect';
import type { GpuType, MachineInfo, ModelEntry, ServiceConfig } from '../types/api';

export interface GpuSpec {
  id: GpuType;
  label: string;
  vramGb: number;
  supportsHighMem: boolean;
}

export const GPU_SPECS: readonly GpuSpec[] = [
  { id: 'T4', label: 'NVIDIA T4', vramGb: 16, supportsHighMem: true },
  { id: 'L4', label: 'NVIDIA L4', vramGb: 24, supportsHighMem: false },
  { id: 'A100', label: 'NVIDIA A100', vramGb: 40, supportsHighMem: true },
  { id: 'H100', label: 'NVIDIA H100', vramGb: 80, supportsHighMem: false },
  { id: 'G4', label: 'NVIDIA G4', vramGb: 96, supportsHighMem: false },
] as const;

const GPU_SPEC_MAP: Record<GpuType, GpuSpec> = {
  T4: GPU_SPECS[0],
  L4: GPU_SPECS[1],
  A100: GPU_SPECS[2],
  H100: GPU_SPECS[3],
  G4: GPU_SPECS[4],
};

export function getGpuSpec(gpu: GpuType): GpuSpec {
  return GPU_SPEC_MAP[gpu] ?? GPU_SPECS[0];
}

export function isKnownGpu(val: string): val is GpuType {
  return val === 'T4' || val === 'L4' || val === 'A100' || val === 'H100' || val === 'G4';
}

export function parseEligibleGpus(rawOutput: string | null | undefined): GpuType[] | null {
  if (!rawOutput) return null;
  try {
    const parsed = JSON.parse(rawOutput.trim()) as { eligibleGpus?: unknown };
    if (!Array.isArray(parsed.eligibleGpus)) return null;
    const gpus: GpuType[] = [];
    for (const item of parsed.eligibleGpus) {
      if (typeof item === 'string') {
        const upper = item.trim().toUpperCase();
        if (isKnownGpu(upper) && !gpus.includes(upper)) {
          gpus.push(upper);
        }
      }
    }
    return gpus.length > 0 ? gpus : null;
  } catch {
    return null;
  }
}

export function buildGpuOptions(
  currentGpu: GpuType,
  model: ModelEntry | undefined,
  eligibleGpus: GpuType[] | null,
  occupiedGpus: GpuType[] = [],
  busyLabel = 'busy'
): DarkSelectOption[] {
  const allowed = GPU_SPECS.filter((spec) => {
    if (spec.id === currentGpu) return true;
    if (!eligibleGpus || eligibleGpus.length === 0) return true;
    return eligibleGpus.includes(spec.id);
  });

  return allowed.map((spec) => {
    const isRecommended = model?.recommended_gpu === spec.id;
    const isInsufficient = model != null && spec.vramGb < model.vram_gb;
    const isOccupied = occupiedGpus.includes(spec.id);
    let badge = `${spec.vramGb} GB`;
    if (isOccupied) {
      badge = `${spec.vramGb} GB · ${busyLabel}`;
    } else if (isRecommended) {
      badge = `${spec.vramGb} GB ★`;
    } else if (isInsufficient) {
      badge = `${spec.vramGb} GB !`;
    }
    return {
      value: spec.id,
      // The short id ("A100") fits the narrow select beside its VRAM badge; the full
      // "NVIDIA A100" was cut to "NVIDIA …" on every card.
      label: spec.id,
      badge,
    };
  });
}

export function pickGpuForModel(
  currentGpu: GpuType,
  nextModel: ModelEntry,
  eligibleGpus: GpuType[] | null
): GpuType | null {
  const currentSpec = getGpuSpec(currentGpu);
  if (currentSpec.vramGb >= nextModel.vram_gb) {
    return null;
  }
  const canUse = (gpu: GpuType) =>
    !eligibleGpus || eligibleGpus.length === 0 || eligibleGpus.includes(gpu);

  if (canUse(nextModel.recommended_gpu)) {
    return nextModel.recommended_gpu;
  }
  const fitting = GPU_SPECS.find((s) => s.vramGb >= nextModel.vram_gb && canUse(s.id));
  return fitting ? fitting.id : nextModel.recommended_gpu;
}

/**
 * Config patch for picking `nextModel`: the model id, plus a GPU that fits it when the current
 * one is too small (and High-RAM switched off where the new GPU has no such shape).
 */
export function modelSelectionPatch(
  config: Pick<ServiceConfig, 'gpu' | 'high_mem' | 'model_gpus'>,
  nextModel: ModelEntry,
  eligibleGpus: GpuType[] | null
): Partial<ServiceConfig> {
  // The GPU the user picked for this model before wins, while it still fits and is offered.
  const saved = config.model_gpus?.[nextModel.id];
  if (saved && isKnownGpu(saved.gpu)) {
    const spec = getGpuSpec(saved.gpu);
    const eligible =
      !eligibleGpus || eligibleGpus.length === 0 || eligibleGpus.includes(saved.gpu);
    if (eligible && spec.vramGb >= nextModel.vram_gb) {
      return {
        selected_model_id: nextModel.id,
        gpu: saved.gpu,
        high_mem: spec.supportsHighMem ? saved.high_mem : false,
      };
    }
  }
  const autoGpu = pickGpuForModel(config.gpu, nextModel, eligibleGpus);
  if (!autoGpu) return { selected_model_id: nextModel.id };
  return {
    selected_model_id: nextModel.id,
    gpu: autoGpu,
    high_mem: getGpuSpec(autoGpu).supportsHighMem ? config.high_mem : false,
  };
}

/**
 * Config patch for a GPU / High-RAM choice the user made by hand: the choice itself, also
 * remembered for the selected model so it comes back when that model is picked again.
 */
export function gpuChoicePatch(
  config: Pick<ServiceConfig, 'selected_model_id' | 'gpu' | 'high_mem' | 'model_gpus'>,
  choice: { gpu?: GpuType; high_mem?: boolean }
): Partial<ServiceConfig> {
  const gpu = choice.gpu ?? config.gpu;
  const wanted = choice.high_mem ?? config.high_mem;
  const high_mem = getGpuSpec(gpu).supportsHighMem ? wanted : false;
  return {
    gpu,
    high_mem,
    model_gpus: { ...(config.model_gpus ?? {}), [config.selected_model_id]: { gpu, high_mem } },
  };
}

/**
 * Options of the "where to run" select: idle machines that fit the model first (value
 * `machine:<id>`), then the GPU types for a new machine (value `gpu:<id>`). A GPU too small for
 * the model is listed but cannot be picked, unless it is the one currently configured.
 */
export function buildWhereOptions(
  currentGpu: GpuType,
  model: ModelEntry | undefined,
  eligibleGpus: GpuType[] | null,
  occupiedGpus: GpuType[],
  idleMachines: IdleMachine[],
  labels: {
    busy: string;
    machinesGroup: string;
    newGroup: string;
    freeVram: (gb: number) => string;
    machineName: (machine: MachineInfo) => string;
  }
): DarkSelectOption[] {
  const machineOptions: DarkSelectOption[] = idleMachines.map(({ machine, gpu, freeVramGb }) => ({
    value: `machine:${machine.id}`,
    label: `${gpu.id} · ${labels.machineName(machine)}`,
    // "Free" only when a load sample says so; otherwise just the GPU's size.
    badge: freeVramGb != null ? labels.freeVram(freeVramGb) : `${gpu.vramGb} GB`,
    group: labels.machinesGroup,
  }));
  const gpuOptions = buildGpuOptions(currentGpu, model, eligibleGpus, occupiedGpus, labels.busy).map(
    (opt) => ({
      ...opt,
      value: `gpu:${opt.value}`,
      group: labels.newGroup,
      disabled:
        model != null &&
        opt.value !== currentGpu &&
        getGpuSpec(opt.value as GpuType).vramGb < model.vram_gb,
    })
  );
  return [...machineOptions, ...gpuOptions];
}

export function getFallbackGpuButtons(
  currentGpu: GpuType,
  model: ModelEntry | undefined,
  eligibleGpus: GpuType[] | null,
  occupiedGpus: GpuType[] = []
): GpuSpec[] {
  const minVram = model?.vram_gb ?? 0;
  const currentVram = getGpuSpec(currentGpu).vramGb;
  const isAllowed = (spec: GpuSpec) => {
    if (spec.id === currentGpu) return false;
    if (occupiedGpus.includes(spec.id)) return false;
    if (spec.vramGb < minVram) return false;
    if (eligibleGpus && eligibleGpus.length > 0 && !eligibleGpus.includes(spec.id)) {
      return false;
    }
    return true;
  };

  const higherOrEqual = GPU_SPECS.filter((s) => s.vramGb >= currentVram && isAllowed(s));
  const smaller = GPU_SPECS.filter((s) => s.vramGb < currentVram && isAllowed(s)).reverse();
  return [...higherOrEqual, ...smaller].slice(0, 3);
}

export interface IdleMachine {
  machine: MachineInfo;
  gpu: GpuSpec;
  /** Free VRAM in GB from the latest load sample, when one exists. */
  freeVramGb: number | null;
}

/**
 * Running machines a service could be deployed to right now: not attached to any service,
 * with a known GPU whose VRAM (and, when sampled, free VRAM) fits `model`.
 */
export function idleMachinesForModel(
  machines: MachineInfo[],
  model: ModelEntry | undefined
): IdleMachine[] {
  const need = model?.vram_gb ?? 0;
  const out: IdleMachine[] = [];
  for (const machine of machines) {
    if (machine.service != null) continue;
    const hw = (machine.hardware ?? '').trim().toUpperCase();
    if (!isKnownGpu(hw)) continue;
    const gpu = getGpuSpec(hw);
    if (gpu.vramGb < need) continue;
    const sample = machine.load?.gpus?.[0];
    const freeVramGb =
      sample && sample.mem_total_mb != null && sample.mem_used_mb != null
        ? Math.max(0, (sample.mem_total_mb - sample.mem_used_mb) / 1024)
        : null;
    if (freeVramGb != null && freeVramGb < need) continue;
    out.push({ machine, gpu, freeVramGb });
  }
  return out;
}

/** GPUs the user may still approve as a fallback while `currentGpu` has no capacity. */
export function fallbackGpusToOffer(
  currentGpu: GpuType,
  retryGpus: GpuType[],
  model: ModelEntry | undefined,
  eligibleGpus: GpuType[] | null,
  occupiedGpus: GpuType[] = []
): GpuSpec[] {
  return getFallbackGpuButtons(currentGpu, model, eligibleGpus, occupiedGpus).filter(
    (spec) => !retryGpus.includes(spec.id)
  );
}

/**
 * Whether a provisioning progress line says the requested GPU had no capacity: a later round,
 * or the between-rounds cooldown ("Round 1/∞: busy (A100); cooldown 30s ...").
 */
export function isWaitingForCapacity(detail: string | null | undefined): boolean {
  if (!detail) return false;
  if (/busy \(|cooldown/i.test(detail)) return true;
  const round = /Round (\d+)\//.exec(detail);
  return round != null && Number(round[1]) > 1;
}
