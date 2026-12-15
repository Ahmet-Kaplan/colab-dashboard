import type { LanguageCode, ModelEntry } from '../types/api';

export interface TtsLanguageName {
  tr: string;
  en: string;
}

export const TTS_LANGUAGE_LABELS: Record<string, TtsLanguageName> = {
  tr: { tr: 'Türkçe', en: 'Turkish' },
  en: { tr: 'İngilizce', en: 'English' },
  'en-gb': { tr: 'İngilizce (Birleşik Krallık)', en: 'English (UK)' },
  de: { tr: 'Almanca', en: 'German' },
  fr: { tr: 'Fransızca', en: 'French' },
  es: { tr: 'İspanyolca', en: 'Spanish' },
  it: { tr: 'İtalyanca', en: 'Italian' },
  pt: { tr: 'Portekizce', en: 'Portuguese' },
  ru: { tr: 'Rusça', en: 'Russian' },
  ar: { tr: 'Arapça', en: 'Arabic' },
  zh: { tr: 'Çince', en: 'Chinese' },
  ja: { tr: 'Japonca', en: 'Japanese' },
  ko: { tr: 'Korece', en: 'Korean' },
  hi: { tr: 'Hintçe', en: 'Hindi' },
  nl: { tr: 'Felemenkçe', en: 'Dutch' },
  pl: { tr: 'Lehçe', en: 'Polish' },
  sv: { tr: 'İsveççe', en: 'Swedish' },
  no: { tr: 'Norveççe', en: 'Norwegian' },
  da: { tr: 'Danca', en: 'Danish' },
  fi: { tr: 'Fince', en: 'Finnish' },
  cs: { tr: 'Çekçe', en: 'Czech' },
  hu: { tr: 'Macarca', en: 'Hungarian' },
  ro: { tr: 'Rumence', en: 'Romanian' },
  uk: { tr: 'Ukraynaca', en: 'Ukrainian' },
  el: { tr: 'Yunanca', en: 'Greek' },
  he: { tr: 'İbranice', en: 'Hebrew' },
  fa: { tr: 'Farsça', en: 'Persian' },
  vi: { tr: 'Vietnamca', en: 'Vietnamese' },
  id: { tr: 'Endonezce', en: 'Indonesian' },
  th: { tr: 'Tayca', en: 'Thai' },
  ms: { tr: 'Malayca', en: 'Malay' },
  ca: { tr: 'Katalanca', en: 'Catalan' },
  bg: { tr: 'Bulgarca', en: 'Bulgarian' },
  sr: { tr: 'Sırpça', en: 'Serbian' },
  sk: { tr: 'Slovakça', en: 'Slovak' },
  sl: { tr: 'Slovence', en: 'Slovenian' },
  sw: { tr: 'Svahili', en: 'Swahili' },
  az: { tr: 'Azerice', en: 'Azerbaijani' },
};

export const TTS_LANGUAGE_PRESETS: Record<string, string[]> = {
  tr: [
    'Merhaba, bugün Google Colab GPU üzerinde çalışan çok dilli ses sentezleme modelini test ediyoruz.',
    'İstanbul Boğazı kıyısında akşam güneşi batarken martıların sesi duyuluyordu.',
    'Yerel OpenAI uyumlu API üzerinden farklı ses modellerini ve dilleri tek tıkla değiştirebilirsiniz.',
  ],
  en: [
    'Hello! Today we are testing multilingual neural speech synthesis running on a Colab GPU.',
    'The quick brown fox jumps over the lazy dog near the quiet harbor at dusk.',
    'Switch models, voices, and languages from a single OpenAI-compatible local endpoint.',
  ],
  'en-gb': [
    'Good afternoon! We are testing British English neural speech synthesis on a Colab GPU.',
    'A gentle rain fell across the quiet London courtyard as evening lamps flickered on.',
  ],
  de: [
    'Hallo! Heute testen wir mehrsprachige Sprachsynthese auf einer Google Colab GPU.',
    'Am Abend lag ein ruhiges Licht über den Dächern der Altstadt.',
  ],
  fr: [
    'Bonjour ! Nous testons la synthèse vocale multilingue sur un GPU Google Colab.',
    'Le soleil se couchait lentement sur la rivière tandis que la ville s’illuminait.',
  ],
  es: [
    '¡Hola! Hoy probamos la síntesis de voz multilingüe en una GPU de Google Colab.',
    'La brisa de la tarde recorría la plaza mientras se encendían las luces.',
  ],
  it: [
    'Ciao! Oggi testiamo la sintesi vocale multilingue su una GPU di Google Colab.',
    'Il tramonto dipingeva di oro le colline intorno alla città.',
  ],
  pt: [
    'Olá! Hoje estamos testando síntese de voz multilíngue em uma GPU do Google Colab.',
    'O vento suave da tarde atravessava a avenida perto do mar.',
  ],
  ru: [
    'Привет! Сегодня мы тестируем многоязычный синтез речи на GPU в Google Colab.',
  ],
  ar: [
    'مرحباً! نختبر اليوم تحويل النص إلى كلام متعدد اللغات على معالج رسومي في كولاب.',
  ],
  zh: [
    '你好！今天我们正在测试运行在 Colab GPU 上的多语言神经语音合成模型。',
  ],
  ja: [
    'こんにちは！本日は Colab GPU 上で動作する多言語音声合成モデルをテストしています。',
  ],
  ko: [
    '안녕하세요! 오늘은 Colab GPU에서 실행되는 다국어 음성 합성 모델을 테스트하고 있습니다.',
  ],
  hi: [
    'नमस्ते! आज हम Colab GPU पर बहुभाषी स्पीच सिंथेसिस मॉडल का परीक्षण कर रहे हैं।',
  ],
  nl: [
    'Hallo! Vandaag testen we meertalige spraaksynthese op een Google Colab GPU.',
  ],
  pl: [
    'Cześć! Dzisiaj testujemy wielojęzyczną syntezę mowy na GPU w Google Colab.',
  ],
  sv: [
    'Hej! Idag testar vi flerspråkig talsyntes på en Google Colab GPU.',
  ],
  uk: [
    'Привіт! Сьогодні ми тестуємо багатомовний синтез мовлення на GPU у Google Colab.',
  ],
  vi: [
    'Xin chào! Hôm nay chúng tôi đang thử nghiệm tổng hợp giọng nói đa ngôn ngữ trên GPU Colab.',
  ],
};

const KOKORO_VOICES_BY_LANG: Record<string, string[]> = {
  en: [
    'af_heart',
    'af_bella',
    'af_nicole',
    'af_sarah',
    'af_sky',
    'af_nova',
    'af_aoede',
    'am_adam',
    'am_michael',
    'am_fenrir',
    'am_puck',
  ],
  'en-gb': [
    'bf_emma',
    'bf_isabella',
    'bf_alice',
    'bf_lily',
    'bm_george',
    'bm_lewis',
    'bm_daniel',
    'bm_fable',
  ],
  es: ['ef_dora', 'em_alex', 'em_santa'],
  fr: ['ff_siwis'],
  hi: ['hf_alpha', 'hf_beta', 'hm_omega', 'hm_psi'],
  it: ['if_sara', 'im_nicola'],
  pt: ['pf_dora', 'pm_alex', 'pm_santa'],
};

const QWEN3_TTS_VOICES = [
  'Ryan',
  'Aiden',
  'Vivian',
  'Serena',
  'Uncle_Fu',
  'Dylan',
  'Eric',
  'Ono_Anna',
  'Sohee',
];

const XTTS_VOICES = [
  'Claribel Dervla',
  'Daisy Studious',
  'Gracie Wise',
  'Tammie Ema',
  'Alison Dietlinde',
  'Andrew Chipper',
  'Badr Odhiambo',
  'Damien Black',
];

const PIPER_VOICES_BY_LANG: Record<string, string> = {
  tr: 'tr_TR-dfki-medium',
  en: 'en_US-lessac-medium',
  ar: 'ar_JO-kareem-medium',
  bg: 'bg_BG-dimitar-medium',
  ca: 'ca_ES-upc_ona-medium',
  cs: 'cs_CZ-jirka-medium',
  da: 'da_DK-talesyntese-medium',
  de: 'de_DE-thorsten-medium',
  el: 'el_GR-rapunzelina-low',
  es: 'es_ES-davefx-medium',
  fa: 'fa_IR-amir-medium',
  fi: 'fi_FI-harri-medium',
  fr: 'fr_FR-siwis-medium',
  hu: 'hu_HU-anna-medium',
  it: 'it_IT-paola-medium',
  nl: 'nl_NL-mls-medium',
  no: 'no_NO-talesyntese-medium',
  pl: 'pl_PL-gosia-medium',
  pt: 'pt_BR-faber-medium',
  ro: 'ro_RO-mihai-medium',
  ru: 'ru_RU-denis-medium',
  sk: 'sk_SK-lili-medium',
  sl: 'sl_SI-artur-medium',
  sr: 'sr_RS-serbski_institut-medium',
  sv: 'sv_SE-nst-medium',
  sw: 'sw_CD-lanfrica-medium',
  uk: 'uk_UA-ukrainian_tts-medium',
  vi: 'vi_VN-vais1000-medium',
  zh: 'zh_CN-huayan-medium',
};

const MMS_VOICE_BY_LANG: Record<string, string> = {
  tr: 'mms-tur',
  en: 'mms-eng',
  ar: 'mms-ara',
  az: 'mms-azj-script_latin',
  bg: 'mms-bul',
  ca: 'mms-cat',
  de: 'mms-deu',
  el: 'mms-ell',
  es: 'mms-spa',
  fa: 'mms-fas',
  fi: 'mms-fin',
  fr: 'mms-fra',
  he: 'mms-heb',
  hi: 'mms-hin',
  hu: 'mms-hun',
  id: 'mms-ind',
  ko: 'mms-kor',
  ms: 'mms-zlm',
  nl: 'mms-nld',
  pl: 'mms-pol',
  pt: 'mms-por',
  ro: 'mms-ron',
  ru: 'mms-rus',
  sv: 'mms-swe',
  sw: 'mms-swh',
  th: 'mms-tha',
  uk: 'mms-ukr',
  vi: 'mms-vie',
};

function modelKey(model: ModelEntry | undefined): string {
  if (!model) return '';
  return `${model.id} ${model.hf_repo}`.toLowerCase();
}

export function getSupportedLanguagesForModel(model: ModelEntry | undefined): string[] {
  if (model?.supported_languages && model.supported_languages.length > 0) {
    return model.supported_languages;
  }
  const fallback = model?.default_language?.trim().toLowerCase() || (model?.is_custom ? '' : 'tr');
  return [fallback];
}

export function getDefaultLanguageForModel(model: ModelEntry | undefined): string {
  const supported = getSupportedLanguagesForModel(model);
  const preferred = model?.default_language?.trim().toLowerCase();
  if (preferred && supported.includes(preferred)) {
    return preferred;
  }
  return supported[0] ?? 'tr';
}

export function formatTtsLanguageLabel(code: string, uiLang: LanguageCode): string {
  const norm = code.trim().toLowerCase();
  const entry = TTS_LANGUAGE_LABELS[norm];
  if (entry) {
    return entry[uiLang];
  }
  return norm.toUpperCase();
}

export function getEngineVoicesForLanguage(
  model: ModelEntry | undefined,
  language: string
): string[] {
  if (model?.is_custom) return [model.default_voice || 'default'];
  const key = modelKey(model);
  const lang = language.trim().toLowerCase();
  if (key.includes('kokoro')) {
    return KOKORO_VOICES_BY_LANG[lang] ?? KOKORO_VOICES_BY_LANG.en;
  }
  if (key.includes('qwen3-tts') || key.includes('qwen3_tts') || (key.includes('qwen') && key.includes('tts'))) {
    return QWEN3_TTS_VOICES;
  }
  if (key.includes('xtts')) {
    return XTTS_VOICES;
  }
  if (key.includes('piper') || key.includes('dfki')) {
    return [PIPER_VOICES_BY_LANG[lang] ?? model?.default_voice ?? 'tr_TR-dfki-medium'];
  }
  if (key.includes('mms')) {
    return [MMS_VOICE_BY_LANG[lang] ?? model?.default_voice ?? 'mms-tur'];
  }
  return [model?.default_voice || 'default'];
}

export function getDefaultVoiceForModelLanguage(
  model: ModelEntry | undefined,
  language: string
): string {
  const voices = getEngineVoicesForLanguage(model, language);
  return voices[0] ?? model?.default_voice ?? 'default';
}

export function requiresReferenceAudio(model: ModelEntry | undefined): boolean {
  const key = modelKey(model);
  return key.includes('f5-tts') || key.includes('f5_tts');
}

export function getPresetsForLanguage(language: string, fallbackPresets: string[]): string[] {
  const norm = language.trim().toLowerCase();
  return TTS_LANGUAGE_PRESETS[norm] ?? TTS_LANGUAGE_PRESETS[norm.split('-')[0]] ?? fallbackPresets;
}

export function isBuiltInPresetText(text: string, fallbackPresets: string[]): boolean {
  const trimmed = text.trim();
  if (!trimmed) return true;
  if (fallbackPresets.some((p) => p.trim() === trimmed)) return true;
  return Object.values(TTS_LANGUAGE_PRESETS).some((list) =>
    list.some((p) => p.trim() === trimmed)
  );
}

// These catalog IDs are stable API aliases. Each language loads a different
// checkpoint, unlike engines that synthesize multiple languages with one model.
export function ttsScope(model: ModelEntry) {
  if (!model.is_custom && ['mms-tts-tur', 'piper-tr-dfki'].includes(model.id)) return 'variant';
  const count = getSupportedLanguagesForModel(model).filter(Boolean).length;
  return count === 0 ? 'unknownLanguage' : count === 1 ? 'languageSpecific' : 'multilingual';
}

export function ttsVariant(model: ModelEntry, lang: string): string | undefined {
  if (!lang || model.is_custom) return undefined;
  if (model.id === 'mms-tts-tur' && MMS_VOICE_BY_LANG[lang]) {
    return 'facebook/mms-tts-' + MMS_VOICE_BY_LANG[lang].slice(4);
  }
  if (model.id === 'piper-tr-dfki') return PIPER_VOICES_BY_LANG[lang];
}

export function ttsModelName(model: ModelEntry, lang: string) {
  const variant = ttsVariant(model, lang);
  if (!variant) return model.name;
  return model.id === 'mms-tts-tur'
    ? 'Meta MMS · ' + variant.replace('facebook/', '')
    : 'Piper · ' + variant;
}

export function ttsLanguageOptions(models: ModelEntry[], locale: LanguageCode, unknownLabel: string) {
  return [...new Set(models.flatMap(getSupportedLanguagesForModel))]
    .map(value => ({
      value,
      label: value ? formatTtsLanguageLabel(value, locale) : unknownLabel,
    }))
    .sort((a,b) => Number(!a.value) - Number(!b.value) || a.label.localeCompare(b.label, locale));
}

export function groupTtsModels(models: ModelEntry[], language?: string) {
  const groups = ['languageSpecific', 'variant', 'multilingual', 'unknownLanguage'] as const;
  return groups.flatMap(scope => {
    const group = language && scope === 'variant' ? 'languageSpecific' : scope;
    return models
      .filter(m => ttsScope(m) === scope &&
        (language === undefined || getSupportedLanguagesForModel(m).includes(language)))
      .map(model => ({ model, group }));
  });
}
