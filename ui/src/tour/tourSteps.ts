import type { LanguageCode, TourSectionId } from '../types/api';

export interface TourStep {
  id: string;
  target: string; // matches [data-tour="<target>"]
  title: Record<LanguageCode, string>;
  body: Record<LanguageCode, string>;
}

export const TOUR_SECTION_ORDER: TourSectionId[] = [
  'dashboard',
  'chat',
  'flux',
  'tts',
  'mcp',
  'logs',
  'settings',
];

export const TOUR_STEPS: Record<TourSectionId, TourStep[]> = {
  dashboard: [
    {
      id: 'dash-topbar-cu',
      target: 'topbar-cu',
      title: {
        tr: 'Canlı CU bakiyesi',
        en: 'Live CU balance',
      },
      body: {
        tr: 'Uygulama açıldığında Colab CU bakiyesi otomatik yüklenir. Yenile ikonu ile istediğiniz an güncelleyebilirsiniz.',
        en: 'Colab CU balance loads on startup. Use the refresh icon anytime to fetch the latest figure.',
      },
    },
    {
      id: 'dash-topbar-api',
      target: 'topbar-api',
      title: {
        tr: 'Router & API sayfası',
        en: 'Router & API page',
      },
      body: {
        tr: 'Yerel /openai/v1 (Codex) ve /anthropic (Claude Code) adreslerini bu sayfadan kopyalayın. Port ve API anahtarı da burada.',
        en: 'Copy the local /openai/v1 (Codex) and /anthropic (Claude Code) URLs from this page. The port and API key are here too.',
      },
    },
    {
      id: 'dash-services-grid',
      target: 'services-grid',
      title: {
        tr: 'GPU servisleri, Drive önbelleği ve canlı donanım',
        en: 'GPU services, Drive cache, and live resources',
      },
      body: {
        tr: 'Her kartta model, GPU ve Yüksek RAM seçin. İlk kurulumdaki Google Drive önbelleği ağırlıkları saklar; çalışan kartlarda GPU, VRAM, RAM, disk ve CPU görünür.',
        en: 'Pick a model, GPU, and High-RAM per card. Recommended Google Drive cache persists model weights, and running cards show live GPU, VRAM, RAM, disk, and CPU usage.',
      },
    },
    {
      id: 'dash-vm-shutdown',
      target: 'topbar-vm-shutdown',
      title: {
        tr: 'Seçmeli VM durdurma',
        en: 'Selectable VM shutdown',
      },
      body: {
        tr: 'Menüden durdurmak istediğiniz çalışan VM oturumlarını veya tümünü seçin. Kapatma öncesi her zaman onay penceresi açılır.',
        en: 'Select specific running VMs or all VMs from the menu. A confirmation popup lists every selected VM before stopping sessions and SSH tunnels.',
      },
    },
  ],
  chat: [
    {
      id: 'chat-threads',
      target: 'chat-threads',
      title: {
        tr: 'Eşzamanlı sohbetler',
        en: 'Concurrent chat threads',
      },
      body: {
        tr: 'Birden fazla sohbet açıp aralarında geçiş yapın. Arka plandaki sohbet yanıt akışı kesilmeden devam eder.',
        en: 'Open multiple threads and switch freely. Background threads keep streaming while you message another thread.',
      },
    },
    {
      id: 'chat-model',
      target: 'chat-model-select',
      title: {
        tr: 'VLM model seçimi',
        en: 'VLM model selector',
      },
      body: {
        tr: 'Her sohbet için katalogdan veya özel modellerden bir VLM seçebilirsiniz.',
        en: 'Pick a catalog or custom VLM model per chat thread.',
      },
    },
    {
      id: 'chat-composer',
      target: 'chat-composer',
      title: {
        tr: 'Metin ve görsel girişi',
        en: 'Text and image input',
      },
      body: {
        tr: 'Görsel eklemek için dosyayı bu alana sürükleyin veya sol taraftaki görsel düğmesini kullanın.',
        en: 'Drag an image onto this area or use the attach button on the left to send vision prompts.',
      },
    },
  ],
  flux: [
    {
      id: 'flux-controls',
      target: 'flux-controls',
      title: {
        tr: 'Görsel üretim ayarları',
        en: 'Image generation controls',
      },
      body: {
        tr: 'İstem, çözünürlük, adım sayısı, seed ve opsiyonel LoRA deposunu bu panelden ayarlayın.',
        en: 'Set your prompt, resolution, step count, seed, and optional LoRA repo here.',
      },
    },
    {
      id: 'flux-gallery',
      target: 'flux-gallery',
      title: {
        tr: 'Görsel galerisi',
        en: 'Image gallery',
      },
      body: {
        tr: 'Üretilen görseller burada toplanır. Her görseli tek tıkla PNG olarak indirebilirsiniz.',
        en: 'Generated images appear in this gallery with one-click PNG download.',
      },
    },
  ],
  tts: [
    {
      id: 'tts-model',
      target: 'tts-model-select',
      title: {
        tr: 'Dil ve ses modeli',
        en: 'Language and speech model',
      },
      body: {
        tr: 'Önce dili seçin. Listede o dile özgü modelleri ve dili destekleyen çok dilli modelleri görebilirsiniz.',
        en: 'Choose a language first. The list shows language-specific models followed by multilingual models that support it.',
      },
    },
    {
      id: 'tts-clone',
      target: 'tts-clone-upload',
      title: {
        tr: 'Referans ses ile klonlama',
        en: 'Reference audio cloning',
      },
      body: {
        tr: 'XTTS-v2 veya F5-TTS kullanırken 6-15 saniyelik temiz bir WAV/MP3 yükleyerek ses klonlayabilirsiniz.',
        en: 'Upload a clean 6-15 second WAV or MP3 clip when using XTTS-v2 or F5-TTS for voice cloning.',
      },
    },
  ],
  mcp: [
    {
      id: 'mcp-controls',
      target: 'mcp-controls',
      title: {
        tr: 'MCP bağlantısı ve onay modu',
        en: 'MCP connection and approval mode',
      },
      body: {
        tr: 'Ajan istemcileri için HTTP /mcp adresini veya stdio mcp_config.json örneğini kopyalayın. İsterseniz araç çağrıları için onay zorunlu kılın.',
        en: 'Copy the HTTP /mcp URL or stdio mcp_config.json snippet for agent clients. Toggle approval mode to gate tool calls.',
      },
    },
    {
      id: 'mcp-feed',
      target: 'mcp-feed',
      title: {
        tr: 'Canlı MCP çağrı akışı',
        en: 'Live MCP audit feed',
      },
      body: {
        tr: 'Gelen MCP araç çağrılarını, kullanılan model ve GPU bilgisini, argümanları ve tekrar tarifini canlı izleyin.',
        en: 'Inspect live MCP tool calls, model and GPU choices, arguments, results, and replay recipes.',
      },
    },
  ],
  logs: [
    {
      id: 'logs-filters',
      target: 'logs-filters',
      title: {
        tr: 'Canlı günlük filtreleri',
        en: 'Live log filters',
      },
      body: {
        tr: 'Kayıtları servis, seviye veya arama metnine göre daraltabilirsiniz.',
        en: 'Filter log lines by service, severity level, or search text.',
      },
    },
    {
      id: 'logs-export',
      target: 'logs-export',
      title: {
        tr: 'Maskelenmiş dışa aktarma',
        en: 'Redacted diagnostics export',
      },
      body: {
        tr: 'HF token, API anahtarı ve kullanıcı dizini otomatik maskelenir. GitHub Issue için Markdown olarak kaydedin veya kopyalayın.',
        en: 'HF tokens, API keys, and home paths are redacted before export. Save or copy Markdown for GitHub issues.',
      },
    },
  ],
  settings: [
    {
      id: 'settings-idle',
      target: 'settings-idle',
      title: {
        tr: 'Servis bazlı boşta kapanma',
        en: 'Per-service idle timeouts',
      },
      body: {
        tr: 'Her servisin kaç dakika işlem görmeden açık kalacağını ayrı ayrı belirleyin.',
        en: 'Set how many minutes each service may sit idle before it shuts down.',
      },
    },
    {
      id: 'settings-guardrails',
      target: 'settings-guardrails',
      title: {
        tr: 'CU limitleri, dil ve kurulum kontrolü',
        en: 'CU limits, language, and setup check',
      },
      body: {
        tr: 'Günlük veya oturum CU limiti aşılırsa çalışan VM oturumları durdurulur. Arayüz dilini değiştirin, ilk kurulumu veya rehberi buradan yeniden açın.',
        en: 'Active VMs stop automatically when daily or session CU limits are reached. Change language, reopen onboarding setup, or reset tours here.',
      },
    },
    {
      id: 'settings-custom-models',
      target: 'settings-custom-models',
      title: {
        tr: 'Modeller',
        en: 'Models',
      },
      body: {
        tr: 'Her servis için bir model seçin veya Hugging Face ve Google Drive üzerinden model ekleyin.',
        en: 'Choose a model for each service or add one from Hugging Face or Google Drive.',
      },
    },
  ],
};
