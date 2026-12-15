import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ModelsPage } from './ModelsPage';
import { translations } from '../i18n/translations';
import type {
  AppConfig,
  DriveBrowseResult,
  InferenceServiceId,
  ModelEntry,
  ModelInspectionResult,
  ServiceRuntimeState,
} from '../types/api';

const openUrl = vi.fn();
const inspectHfModelMock = vi.fn();
const browseDriveModelsMock = vi.fn();
const inspectDriveModelMock = vi.fn();

vi.mock('../api/tauri', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/tauri')>();
  return {
    ...actual,
    openExternalUrl: (url: string) => openUrl(url),
    inspectHfModel: (...args: unknown[]) => inspectHfModelMock(...args),
    browseDriveModels: (...args: unknown[]) => browseDriveModelsMock(...args),
    inspectDriveModel: (...args: unknown[]) => inspectDriveModelMock(...args),
  };
});

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  return {
    api_port: 8765,
    api_key: 'sk-colab-test',
    auto_wake: true,
    close_to_tray: true,
    hf_token: null,
    use_drive_cache: false,
    drive_cache_path: '/content/drive/MyDrive/colab-dashboard-cache',
    daily_cu_limit: null,
    session_cu_limit: null,
    language: 'en',
    tutorial_completed: true,
    completed_tour_sections: [],
    services: {
      qwen_vl: { selected_model_id: 'qwen38-27b', gpu: 'A100', high_mem: false, idle_timeout_minutes: 15, local_port: 18001 },
      flux: { selected_model_id: 'krea-2-turbo-standard', gpu: 'A100', high_mem: false, idle_timeout_minutes: 15, local_port: 18002 },
      tts_tr: { selected_model_id: 'coqui-xtts-v2-tr', gpu: 'T4', high_mem: false, idle_timeout_minutes: 15, local_port: 18003 },
      blender: { selected_model_id: 'blender-5.2-lts', gpu: 'L4', high_mem: false, idle_timeout_minutes: 15, local_port: 18004 },
    },
    custom_models: [],
    ...overrides,
  };
}

function makeServices(): Record<InferenceServiceId, ServiceRuntimeState> {
  const base = (service: InferenceServiceId, port: number): ServiceRuntimeState => ({
    service,
    status: 'sleeping',
    session_name: `colabdash-${service}`,
    active_model_id: null,
    local_port: port,
    started_at: null,
    last_activity_at: null,
    error_message: null,
    tunnel_connected: false,
  });
  return {
    qwen_vl: base('qwen_vl', 18001),
    flux: base('flux', 18002),
    tts_tr: base('tts_tr', 18003),
  };
}

const baseCatalog: ModelEntry[] = [
  {
    id: 'qwen38-27b',
    service: 'qwen_vl',
    name: 'Qwen3.8 27B',
    hf_repo: 'Qwen/Qwen3.8-27B',
    recommended_gpu: 'A100',
    vram_gb: 20,
    description_en: '',
    description_tr: '',
    supports_vision: true,
    supports_voice_clone: false,
    default_voice: null,
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
  },
  {
    id: 'krea-2-turbo-standard',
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
  },
  {
    id: 'coqui-xtts-v2-tr',
    service: 'tts_tr',
    name: 'Coqui XTTS-v2',
    hf_repo: 'coqui/XTTS-v2',
    recommended_gpu: 'T4',
    vram_gb: 4,
    description_en: '',
    description_tr: '',
    supports_vision: false,
    supports_voice_clone: true,
    default_voice: 'Claribel Dervla',
    requires_hf_token: false,
    custom_allowed: true,
    is_custom: false,
  },
];

describe('ModelsPage', () => {
  it.each(['tr', 'en'] as const)('shows publication terms only for Bilge models (%s)', async language => {
    const t = translations[language];
    const catalog = [baseCatalog[0], ...['Bilge-9B-base', 'Bilge-gemma3-27b-translate'].map(name => ({
      ...baseCatalog[0], id: name, name, hf_repo: 'BILGEM-AI/' + name,
    }))];
    render(<ModelsPage config={makeConfig({ language })} catalog={catalog} services={makeServices()}
      t={t} onAddCustomModel={vi.fn()} onRemoveCustomModel={vi.fn()} onSelectModelForService={vi.fn()}
      onOpenDriveSettings={vi.fn()} onOpenHfSettings={vi.fn()} />);
    const [other, base, translate] = catalog.map(entry => within(screen.getByTestId('model-row-' + entry.id)));
    expect(other.queryByRole('note')).toBeNull();
    expect(base.getByRole('note')).toHaveTextContent(t.models.bilgeWarning);
    expect(base.getByRole('note')).not.toHaveTextContent(t.models.bilgeGemma);
    expect(translate.getByRole('note')).toHaveTextContent(t.models.bilgeGemma);
    await userEvent.click(base.getByRole('button', { name: t.models.bilgeTerms }));
    expect(openUrl).toHaveBeenCalledWith('https://bilge.gov.tr/license');
  });

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('excludes Blender and completes the Hugging Face custom model wizard in EN', async () => {
    const user = userEvent.setup();
    const onAdd = vi.fn().mockResolvedValue(undefined);
    const onSelect = vi.fn();

    inspectHfModelMock.mockResolvedValue({
      source: 'hugging_face',
      service: 'qwen_vl',
      valid: true,
      normalized_ref: 'org/safe-qwen-vl',
      drive_path: null,
      detected_format: 'transformers_safetensors',
      suggested_name: 'safe-qwen-vl',
      recommended_gpu: 'L4',
      estimated_vram_gb: 16,
      total_size_bytes: 12_000_000_000,
      file_count: 5,
      supports_vision: true,
      requires_hf_token: true,
      rejection_code: null,
      rejection_reason: null,
      sample_files: ['config.json', 'model.safetensors'],
    } satisfies ModelInspectionResult);

    render(
      <ModelsPage
        config={makeConfig()}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.en}
        onAddCustomModel={onAdd}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={onSelect}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('models-toggle-wizard'));
    const wizard = screen.getByTestId('models-wizard');
    expect(within(wizard).getByTestId('wizard-service-qwen_vl')).toBeInTheDocument();
    expect(within(wizard).getByTestId('wizard-service-flux')).toBeInTheDocument();
    expect(within(wizard).getByTestId('wizard-service-tts_tr')).toBeInTheDocument();
    expect(within(wizard).queryByTestId('wizard-service-blender')).toBeNull();

    // Advance to Step 2
    await user.click(screen.getByTestId('wizard-next-btn'));
    const repoInput = screen.getByLabelText(translations.en.models.wizard.hfRepoLabel);
    await user.type(repoInput, 'org/safe-qwen-vl');
    await user.click(screen.getByTestId('wizard-validate-btn'));

    expect(inspectHfModelMock).toHaveBeenCalledWith('qwen_vl', 'org/safe-qwen-vl');
    const validationBox = await screen.findByTestId('wizard-validation-result');
    expect(validationBox).toHaveTextContent(translations.en.models.wizard.validatedOk);
    expect(validationBox).toHaveTextContent(translations.en.models.formats.transformers_safetensors);
    expect(validationBox).toHaveTextContent(translations.en.models.wizard.gatedNotice);

    // Advance to Step 3 (Details) and edit name
    await user.click(screen.getByTestId('wizard-next-btn'));
    const nameInput = screen.getByLabelText(translations.en.models.wizard.displayName);
    expect(nameInput).toHaveValue('safe-qwen-vl');
    await user.clear(nameInput);
    await user.type(nameInput, 'My Safe Qwen VL');

    // Advance to Step 4 (Review) and save
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.click(screen.getByTestId('wizard-save-btn'));

    expect(onAdd).toHaveBeenCalledTimes(1);
    const saved = onAdd.mock.calls[0][0] as ModelEntry;
    expect(saved.service).toBe('qwen_vl');
    expect(saved.name).toBe('My Safe Qwen VL');
    expect(saved.hf_repo).toBe('org/safe-qwen-vl');
    expect(saved.source).toBe('hugging_face');
    expect(saved.drive_path).toBeNull();
    expect(saved.model_format).toBe('transformers_safetensors');
    expect(saved.supports_vision).toBe(true);
    expect(saved.requires_hf_token).toBe(true);
    expect(onSelect).toHaveBeenCalledWith('qwen_vl', saved.id, saved);
  });

  it('blocks arbitrary code or unsafe weights and prevents advancing in TR', async () => {
    const user = userEvent.setup();
    inspectHfModelMock.mockResolvedValue({
      source: 'hugging_face',
      service: 'flux',
      valid: false,
      normalized_ref: 'evil/custom-code',
      drive_path: null,
      detected_format: null,
      suggested_name: 'custom-code',
      recommended_gpu: 'A100',
      estimated_vram_gb: 24,
      total_size_bytes: null,
      file_count: 3,
      supports_vision: false,
      requires_hf_token: false,
      rejection_code: 'arbitrary_code_blocked',
      rejection_reason: 'Arbitrary code file pipeline.py is not allowed.',
      sample_files: ['pipeline.py'],
    } satisfies ModelInspectionResult);

    render(
      <ModelsPage
        config={makeConfig({ language: 'tr' })}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.tr}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={vi.fn()}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('models-toggle-wizard'));
    await user.click(screen.getByTestId('wizard-service-flux'));
    await user.click(screen.getByTestId('wizard-next-btn'));

    await user.type(
      screen.getByLabelText(translations.tr.models.wizard.hfRepoLabel),
      'evil/custom-code'
    );
    await user.click(screen.getByTestId('wizard-validate-btn'));

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(translations.tr.models.wizard.rejections.arbitrary_code_blocked);
    expect(screen.getByTestId('wizard-next-btn')).toBeDisabled();
  });

  it('browses actual user Google Drive files and adds a Piper ONNX TTS model', async () => {
    const user = userEvent.setup();
    const onAdd = vi.fn().mockResolvedValue(undefined);
    const onSelect = vi.fn();

    browseDriveModelsMock.mockImplementation(async (subpath?: string) => {
      if (!subpath) {
        return {
          current_subpath: '',
          vm_path: '/content/drive/MyDrive',
          desktop_auth_configured: true,
          exists: true,
          entries: [{ name: 'voices', is_dir: true, size_bytes: null, mod_time: null }],
        } satisfies DriveBrowseResult;
      }
      return {
        current_subpath: 'voices',
        vm_path: '/content/drive/MyDrive/voices',
        desktop_auth_configured: true,
        exists: true,
        entries: [
          { name: 'tr_TR-custom.onnx', is_dir: false, size_bytes: 63_000_000, mod_time: null },
          { name: 'tr_TR-custom.onnx.json', is_dir: false, size_bytes: 4096, mod_time: null },
        ],
      } satisfies DriveBrowseResult;
    });

    inspectDriveModelMock.mockResolvedValue({
      source: 'google_drive',
      service: 'tts_tr',
      valid: true,
      normalized_ref: 'drive:voices/tr_TR-custom.onnx',
      drive_path: '/content/drive/MyDrive/voices/tr_TR-custom.onnx',
      detected_format: 'piper_onnx',
      suggested_name: 'tr_TR-custom',
      recommended_gpu: 'T4',
      estimated_vram_gb: 2,
      total_size_bytes: 63_004_096,
      file_count: 2,
      supports_vision: false,
      requires_hf_token: false,
      rejection_code: null,
      rejection_reason: null,
      sample_files: ['tr_TR-custom.onnx', 'tr_TR-custom.onnx.json'],
    } satisfies ModelInspectionResult);

    render(
      <ModelsPage
        config={makeConfig()}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.en}
        onAddCustomModel={onAdd}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={onSelect}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('catalog-tts_tr'));
    await user.click(screen.getByRole('button', {name: 'Google Drive'}));
    expect(screen.getByTestId('models-empty-state')).toHaveTextContent(translations.en.models.emptyDrive);
    await user.click(screen.getByTestId('models-toggle-wizard'));
    expect(screen.getByTestId('wizard-service-tts_tr')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('wizard-source-google_drive')).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByTestId('wizard-next-btn'));

    // Browse into "voices" folder and validate the .onnx file
    const voicesBtn = await screen.findByRole('button', { name: 'voices' });
    await user.click(voicesBtn);
    const validateFileBtn = await screen.findByRole('button', {
      name: translations.en.models.wizard.driveSelectFile,
    });
    await user.click(validateFileBtn);

    expect(inspectDriveModelMock).toHaveBeenCalledWith(
      'tts_tr',
      '/content/drive/MyDrive/voices/tr_TR-custom.onnx'
    );
    const validation = await screen.findByTestId('wizard-validation-result');
    expect(validation).toHaveTextContent(translations.en.models.formats.piper_onnx);

    await user.click(screen.getByTestId('wizard-next-btn'));
    const language = screen.getByRole('button', {name: translations.en.models.modelLanguage});
    expect(language).toHaveTextContent(translations.en.models.unknownLanguage);
    await user.click(language);
    await user.click(screen.getByRole('option', {name: 'Turkish'}));
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.click(screen.getByTestId('wizard-save-btn'));

    expect(onAdd).toHaveBeenCalledTimes(1);
    const saved = onAdd.mock.calls[0][0] as ModelEntry;
    expect(saved.source).toBe('google_drive');
    expect(saved.drive_path).toBe('/content/drive/MyDrive/voices/tr_TR-custom.onnx');
    expect(saved.hf_repo).toBe('drive:voices/tr_TR-custom.onnx');
    expect(saved.model_format).toBe('piper_onnx');
    expect(saved.default_language).toBe('tr');
    expect(saved.supported_languages).toEqual(['tr']);
    expect(saved.requires_hf_token).toBe(false);
    expect(onSelect).toHaveBeenCalledWith('tts_tr', saved.id, saved);
  });

  it('offers Drive settings shortcut when Drive desktop auth is not configured', async () => {
    const user = userEvent.setup();
    const onOpenDrive = vi.fn();
    browseDriveModelsMock.mockResolvedValue({
      current_subpath: '',
      vm_path: '/content/drive/MyDrive',
      desktop_auth_configured: false,
      exists: false,
      entries: [],
    } satisfies DriveBrowseResult);

    render(
      <ModelsPage
        config={makeConfig()}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.en}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={vi.fn()}
        onOpenDriveSettings={onOpenDrive}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('models-toggle-wizard'));
    await user.click(screen.getByTestId('wizard-source-google_drive'));
    await user.click(screen.getByTestId('wizard-next-btn'));

    const openBtn = await screen.findByRole('button', {
      name: translations.en.models.wizard.openDriveSettings,
    });
    await user.click(openBtn);
    expect(onOpenDrive).toHaveBeenCalledTimes(1);
  });

  it('filters, selects, edits, and removes saved custom models', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onRemove = vi.fn().mockResolvedValue(undefined);
    const onAdd = vi.fn().mockResolvedValue(undefined);

    const customDrive: ModelEntry = {
      id: 'custom-qwen-drive',
      service: 'qwen_vl',
      name: 'Drive Qwen',
      hf_repo: 'drive:models/qwen',
      source: 'google_drive',
      drive_path: '/content/drive/MyDrive/models/qwen',
      model_format: 'transformers_safetensors',
      recommended_gpu: 'L4',
      vram_gb: 16,
      description_en: '',
      description_tr: '',
      supports_vision: true,
      supports_voice_clone: false,
      default_voice: null,
      requires_hf_token: false,
      custom_allowed: true,
      is_custom: true,
    };

    render(
      <ModelsPage
        config={makeConfig({ custom_models: [customDrive] })}
        catalog={[...baseCatalog, customDrive]}
        services={makeServices()}
        t={translations.en}
        onAddCustomModel={onAdd}
        onRemoveCustomModel={onRemove}
        onSelectModelForService={onSelect}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    expect(screen.queryByText('Custom Models')).not.toBeInTheDocument();
    expect(screen.getByTestId('model-row-qwen38-27b')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Hugging Face' }));
    expect(screen.queryByText('Drive Qwen')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Google Drive' }));
    expect(screen.queryByTestId('model-row-qwen38-27b')).toBeNull();
    const row = screen.getByTestId('model-row-custom-qwen-drive');
    expect(row).toHaveTextContent('Drive Qwen');
    expect(row).toHaveTextContent('/content/drive/MyDrive/models/qwen');

    // Select as active model
    await user.click(within(row).getByRole('button', { name: translations.en.models.useModel }));
    expect(onSelect).toHaveBeenCalledWith('qwen_vl', 'custom-qwen-drive');

    // Edit opens wizard pre-filled and keeps the same ID
    await user.click(within(row).getByRole('button', { name: translations.en.models.editAction }));
    const nameInput = screen.getByLabelText(translations.en.models.wizard.displayName);
    expect(nameInput).toHaveValue('Drive Qwen');
    await user.clear(nameInput);
    await user.type(nameInput, 'Drive Qwen v2');
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.click(screen.getByTestId('wizard-save-btn'));
    expect(onAdd).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'custom-qwen-drive', name: 'Drive Qwen v2' })
    );

    // Remove custom model
    await user.click(screen.getByRole('button', { name: translations.en.models.removeAction }));
    expect(onRemove).toHaveBeenCalledWith('custom-qwen-drive');
  });

  it('surfaces no suitable single GPU warning separately from format compatibility in EN', async () => {
    const user = userEvent.setup();
    inspectHfModelMock.mockResolvedValue({
      source: 'hugging_face',
      service: 'qwen_vl',
      valid: true,
      normalized_ref: 'example/DeepSeek-V4.1-Flash-1017',
      drive_path: null,
      detected_format: 'transformers_safetensors',
      suggested_name: 'DeepSeek-V4.1-Flash-1017',
      recommended_gpu: null,
      architecture: 'DeepseekV3ForCausalLM',
      estimated_vram_gb: 593.7,
      total_size_bytes: 510_000_000_000,
      file_count: 104,
      supports_vision: false,
      requires_hf_token: false,
      rejection_code: null,
      rejection_reason: null,
      sample_files: ['config.json', 'model-00001-of-00100.safetensors'],
    } satisfies ModelInspectionResult);

    render(
      <ModelsPage
        config={makeConfig({ language: 'en' })}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.en}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={vi.fn()}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('models-toggle-wizard'));
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.type(
      screen.getByLabelText(translations.en.models.wizard.hfRepoLabel),
      'example/DeepSeek-V4.1-Flash-1017'
    );
    await user.click(screen.getByTestId('wizard-validate-btn'));

    const formatBox = await screen.findByTestId('wizard-validation-result');
    expect(formatBox).toHaveTextContent(translations.en.models.wizard.validatedOk);
    expect(formatBox).toHaveTextContent(translations.en.models.formats.transformers_safetensors);
    expect(formatBox).not.toHaveTextContent('No suitable single Colab GPU');

    const gpuWarning = screen.getByTestId('wizard-gpu-fit-warning');
    expect(gpuWarning).toHaveTextContent('No suitable single Colab GPU');
    expect(gpuWarning).toHaveTextContent('593.7');
    expect(gpuWarning).toHaveTextContent('G4 96 GB');
    expect(formatBox).toHaveTextContent('DeepseekV3ForCausalLM');
    expect(screen.getByTestId('wizard-next-btn')).toBeDisabled();
  });

  it('surfaces no suitable single GPU warning separately from format compatibility in TR', async () => {
    const user = userEvent.setup();
    inspectHfModelMock.mockResolvedValue({
      source: 'hugging_face',
      service: 'qwen_vl',
      valid: true,
      normalized_ref: 'example/DeepSeek-V4.1-Flash-FP8',
      drive_path: null,
      detected_format: 'transformers_safetensors',
      suggested_name: 'DeepSeek-V4.1-Flash-FP8',
      recommended_gpu: null,
      architecture: 'DeepseekV3ForCausalLM',
      estimated_vram_gb: 593.7,
      total_size_bytes: 510_000_000_000,
      file_count: 102,
      supports_vision: false,
      requires_hf_token: false,
      rejection_code: null,
      rejection_reason: null,
      sample_files: ['config.json', 'model-00001-of-00100.safetensors'],
    } satisfies ModelInspectionResult);

    render(
      <ModelsPage
        config={makeConfig({ language: 'tr' })}
        catalog={baseCatalog}
        services={makeServices()}
        t={translations.tr}
        onAddCustomModel={vi.fn().mockResolvedValue(undefined)}
        onRemoveCustomModel={vi.fn().mockResolvedValue(undefined)}
        onSelectModelForService={vi.fn()}
        onOpenDriveSettings={vi.fn()}
        onOpenHfSettings={vi.fn()}
      />
    );

    await user.click(screen.getByTestId('models-toggle-wizard'));
    await user.click(screen.getByTestId('wizard-next-btn'));
    await user.type(
      screen.getByLabelText(translations.tr.models.wizard.hfRepoLabel),
      'example/DeepSeek-V4.1-Flash-FP8'
    );
    await user.click(screen.getByTestId('wizard-validate-btn'));

    const formatBox = await screen.findByTestId('wizard-validation-result');
    expect(formatBox).toHaveTextContent(translations.tr.models.wizard.validatedOk);
    expect(formatBox).toHaveTextContent(translations.tr.models.formats.transformers_safetensors);
    expect(formatBox).not.toHaveTextContent("Uygun tek Colab GPU'su yok");

    const gpuWarning = screen.getByTestId('wizard-gpu-fit-warning');
    expect(gpuWarning).toHaveTextContent("Uygun tek Colab GPU'su yok");
    expect(gpuWarning).toHaveTextContent('G4 96 GB');
    expect(formatBox).toHaveTextContent('DeepseekV3ForCausalLM');
    expect(screen.getByTestId('wizard-next-btn')).toBeDisabled();
  });
});
