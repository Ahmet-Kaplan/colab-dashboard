import { describe, expect, it } from 'vitest';
import type { GpuType, MachineInfo, ModelEntry } from '../../types/api';
import {
  buildGpuOptions,
  fallbackGpusToOffer,
  getFallbackGpuButtons,
  gpuChoicePatch,
  idleMachinesForModel,
  isWaitingForCapacity,
  modelSelectionPatch,
  parseEligibleGpus,
  pickGpuForModel,
} from '../gpu';

const sampleKrea: ModelEntry = {
  id: 'krea-2-turbo-uncensored',
  service: 'flux',
  name: 'Krea 2 Turbo',
  hf_repo: 'unsloth/Krea-2-Turbo',
  recommended_gpu: 'A100',
  vram_gb: 34,
  description_en: '',
  description_tr: '',
  supports_vision: false,
  supports_voice_clone: false,
  default_voice: null,
  requires_hf_token: false,
  custom_allowed: true,
  is_custom: false,
};

const sampleQwen27B: ModelEntry = {
  ...sampleKrea,
  id: 'qwen38-27b-heretic-ara',
  service: 'qwen_vl',
  name: 'Qwen3.8 27B',
  recommended_gpu: 'A100',
  vram_gb: 20,
};

describe('gpu helpers', () => {
  it('parses eligibleGpus from Colab usage raw_output JSON', () => {
    const raw =
      '{"currentBalance":2491.1, "eligibleGpus":["H100", "G4", "A100", "L4", "T4"]}';
    expect(parseEligibleGpus(raw)).toEqual(['H100', 'G4', 'A100', 'L4', 'T4']);
    expect(parseEligibleGpus('not json')).toBeNull();
    expect(parseEligibleGpus(null)).toBeNull();
  });

  it('builds VRAM-annotated GPU options filtered by eligibility', () => {
    const opts = buildGpuOptions('A100', sampleKrea, ['T4', 'L4', 'A100']);
    expect(opts.map((o) => o.value)).toEqual(['T4', 'L4', 'A100']);
    expect(opts.find((o) => o.value === 'A100')?.badge).toBe('40 GB ★');
    expect(opts.find((o) => o.value === 'T4')?.badge).toBe('16 GB !');
  });

  it('auto-upgrades GPU when switching to a model that exceeds current VRAM', () => {
    expect(pickGpuForModel('T4', sampleKrea, ['T4', 'L4', 'A100', 'H100', 'G4'])).toBe('A100');
    expect(pickGpuForModel('H100', sampleKrea, ['T4', 'L4', 'A100', 'H100', 'G4'])).toBeNull();
  });

  it('returns only VRAM-sufficient eligible fallback GPUs for 503 recovery', () => {
    const kreaFallbacks = getFallbackGpuButtons('A100', sampleKrea, [
      'H100',
      'G4',
      'A100',
      'L4',
      'T4',
    ]);
    expect(kreaFallbacks.map((g) => g.id)).toEqual(['H100', 'G4']);

    const qwenFallbacks = getFallbackGpuButtons('A100', sampleQwen27B, [
      'H100',
      'G4',
      'A100',
      'L4',
      'T4',
    ]);
    expect(qwenFallbacks.map((g) => g.id)).toEqual(['H100', 'G4', 'L4']);

    const excludingBusy = getFallbackGpuButtons(
      'A100',
      sampleQwen27B,
      ['H100', 'G4', 'A100', 'L4', 'T4'],
      ['H100']
    );
    expect(excludingBusy.map((g) => g.id)).toEqual(['G4', 'L4']);

    const optsWithBusy = buildGpuOptions(
      'L4',
      sampleQwen27B,
      ['H100', 'G4', 'A100', 'L4', 'T4'],
      ['A100']
    );
    expect(optsWithBusy.find((o) => o.value === 'A100')?.badge).toBe('40 GB · busy');
  });
});

describe('GPU select options fit the service card', () => {
  it('labels each option with the short GPU id so the narrow select never shows "NVIDIA …"', () => {
    const opts = buildGpuOptions('A100', undefined, null);
    expect(opts.map((o) => o.label)).toEqual(['T4', 'L4', 'A100', 'H100', 'G4']);
  });

  it('takes the busy suffix from the caller so it can be translated', () => {
    const opts = buildGpuOptions('L4', undefined, null, ['A100'], 'meşgul');
    expect(opts.find((o) => o.value === 'A100')?.badge).toBe('40 GB · meşgul');
  });
});

describe('fallback GPUs need the user\'s approval', () => {
  it('recognises a start that is waiting for capacity from its progress line', () => {
    expect(isWaitingForCapacity('Round 1/∞: provisioning A100 (40 GB VRAM)...')).toBe(false);
    expect(isWaitingForCapacity('GPU: A100')).toBe(false);
    expect(isWaitingForCapacity(null)).toBe(false);
    expect(
      isWaitingForCapacity('Round 1/∞: busy (A100); cooldown 30s before round 2/∞...')
    ).toBe(true);
    expect(isWaitingForCapacity('Round 2/∞: trying A100 (40 GB VRAM)...')).toBe(true);
  });

  it('offers only GPUs that fit the model and are not allowed yet', () => {
    const all = ['T4', 'L4', 'A100', 'H100', 'G4'] as const;
    expect(fallbackGpusToOffer('A100', [], sampleKrea, [...all]).map((g) => g.id)).toEqual([
      'H100',
      'G4',
    ]);
    expect(fallbackGpusToOffer('A100', ['H100'], sampleKrea, [...all]).map((g) => g.id)).toEqual([
      'G4',
    ]);
    expect(fallbackGpusToOffer('A100', ['H100', 'G4'], sampleKrea, [...all])).toEqual([]);
  });
});

describe('model selection patch', () => {
  it('keeps the GPU when it fits and moves to the recommended one when it does not', () => {
    expect(modelSelectionPatch({ gpu: 'H100', high_mem: false }, sampleKrea, null)).toEqual({
      selected_model_id: sampleKrea.id,
    });
    expect(modelSelectionPatch({ gpu: 'T4', high_mem: true }, sampleKrea, null)).toEqual({
      selected_model_id: sampleKrea.id,
      gpu: 'A100',
      high_mem: true,
    });
  });
});

describe('idle machines a model can be deployed to', () => {
  const machine = (over: Partial<MachineInfo>): MachineInfo => ({
    id: 'ep',
    name: 'colabdash-machine-ab12cd',
    endpoint: 'ep',
    hardware: 'A100',
    shape: 'Standard',
    variant: 'GPU',
    origin: 'dashboard',
    service: null,
    first_seen_at: new Date(0).toISOString(),
    can_stop: true,
    load: null,
    ...over,
  });
  const load = (usedMb: number, totalMb: number): MachineInfo['load'] => ({
    gpus: [{ name: 'GPU', util_pct: 0, mem_used_mb: usedMb, mem_total_mb: totalMb, temp_c: null, power_w: null }],
    cpu_pct: null,
    cpu_cores: null,
    load_avg_1m: null,
    ram_used_gb: null,
    ram_total_gb: null,
    disk_used_gb: null,
    disk_total_gb: null,
    uptime_secs: null,
    sampled_at: null,
    error: null,
  });

  it('lists machines without a service whose GPU fits the model', () => {
    const list = [
      machine({ id: 'spare' }),
      machine({ id: 'cli', name: 'ball2', origin: 'cli', hardware: 'L4' }),
      machine({ id: 'browser', name: null, origin: 'external', hardware: 'H100' }),
      machine({ id: 'flux', name: 'colabdash-flux', service: 'flux', hardware: 'H100' }),
      machine({ id: 'cpu', hardware: 'CPU' }),
    ];
    expect(idleMachinesForModel(list, sampleKrea).map((m) => m.machine.id)).toEqual([
      'spare',
      'browser',
    ]);
    expect(idleMachinesForModel(list, sampleQwen27B).map((m) => m.machine.id)).toEqual([
      'spare',
      'cli',
      'browser',
    ]);
  });

  it('drops a machine whose sampled free VRAM is too small', () => {
    const busy = machine({ id: 'busy', load: load(30_000, 40_960) });
    const free = machine({ id: 'free', load: load(1_024, 40_960) });
    const result = idleMachinesForModel([busy, free], sampleKrea);
    expect(result.map((m) => m.machine.id)).toEqual(['free']);
    expect(result[0].freeVramGb).toBeCloseTo(39, 0);
  });
});

describe('per-model GPU memory', () => {
  const model = (id: string, vram: number, rec: GpuType): ModelEntry =>
    ({ id, name: id, vram_gb: vram, recommended_gpu: rec }) as ModelEntry;

  it('remembers a hand-picked GPU under the selected model', () => {
    const cfg = { selected_model_id: 'm27', gpu: 'A100' as GpuType, high_mem: true, model_gpus: { other: { gpu: 'T4' as GpuType, high_mem: false } } };
    expect(gpuChoicePatch(cfg, { gpu: 'H100' })).toEqual({
      gpu: 'H100',
      // H100 has no High-RAM shape.
      high_mem: false,
      model_gpus: { other: { gpu: 'T4', high_mem: false }, m27: { gpu: 'H100', high_mem: false } },
    });
    expect(gpuChoicePatch(cfg, { high_mem: false }).model_gpus?.m27).toEqual({ gpu: 'A100', high_mem: false });
  });

  it('brings the remembered GPU back when that model is selected again', () => {
    const cfg = { gpu: 'A100' as GpuType, high_mem: false, model_gpus: { m8: { gpu: 'L4' as GpuType, high_mem: false } } };
    // Without the memory A100 would be kept, since it is large enough.
    expect(modelSelectionPatch(cfg, model('m8', 10, 'L4'), null)).toEqual({
      selected_model_id: 'm8',
      gpu: 'L4',
      high_mem: false,
    });
    expect(modelSelectionPatch({ ...cfg, model_gpus: {} }, model('m8', 10, 'L4'), null)).toEqual({
      selected_model_id: 'm8',
    });
  });

  it('ignores a remembered GPU that no longer fits or is not offered', () => {
    const cfg = { gpu: 'A100' as GpuType, high_mem: false, model_gpus: { m: { gpu: 'T4' as GpuType, high_mem: false } } };
    expect(modelSelectionPatch(cfg, model('m', 20, 'L4'), null)).toEqual({ selected_model_id: 'm' });
    expect(modelSelectionPatch(cfg, model('m', 10, 'L4'), ['L4', 'A100'])).toEqual({ selected_model_id: 'm' });
  });
});

describe('large uncensored image generation model GPU recommendations', () => {
  const allGpus: GpuType[] = ['T4', 'L4', 'A100', 'H100', 'G4'];
  const qwenOmni: ModelEntry = {
    ...sampleKrea,
    id: 'qwen-image-21-uncensored-omni',
    name: 'Qwen-Image 2.1 Uncensored Omni (A100/H100)',
    hf_repo: 'chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized',
    recommended_gpu: 'A100',
    vram_gb: 34,
    supports_image_reference: true,
    max_reference_images: 4,
    uncensored: true,
  };
  const fluxMerged: ModelEntry = {
    ...sampleKrea,
    id: 'flux-1-dev-uncensored-merged',
    name: 'FLUX.1-dev Uncensored (Merged BF16, 12B)',
    hf_repo: 'shauray/FLUX-UNCENSORED-merged',
    recommended_gpu: 'A100',
    vram_gb: 34,
    uncensored: true,
  };
  const kreaRaw: ModelEntry = {
    ...sampleKrea,
    id: 'krea-2-raw-uncensored',
    name: 'Krea 2 Raw (Undistilled 28-Step, Uncensored LoRA)',
    hf_repo: 'unsloth/Krea-2-Raw',
    recommended_gpu: 'A100',
    vram_gb: 36,
    uncensored: true,
  };

  it('recommends A100, flags L4/T4 insufficient, and offers only H100/G4 fallbacks', () => {
    for (const entry of [qwenOmni, fluxMerged, kreaRaw]) {
      const opts = buildGpuOptions('A100', entry, allGpus);
      expect(opts.find((o) => o.value === 'A100')?.badge).toBe('40 GB ★');
      expect(opts.find((o) => o.value === 'L4')?.badge).toBe('24 GB !');
      expect(opts.find((o) => o.value === 'T4')?.badge).toBe('16 GB !');
      expect(pickGpuForModel('L4', entry, allGpus)).toBe('A100');
      expect(pickGpuForModel('T4', entry, allGpus)).toBe('A100');
      expect(pickGpuForModel('H100', entry, allGpus)).toBeNull();
      expect(getFallbackGpuButtons('A100', entry, allGpus).map((g) => g.id)).toEqual(['H100', 'G4']);
    }
  });
});
