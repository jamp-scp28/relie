import type { ServerTts, SttProvider, TtsProvider } from '../../lib/voice';

/** Tabs of the redesigned Settings page, in display order. */
export type SettingsTabId = 'general' | 'agents' | 'voice' | 'learn' | 'integrations' | 'programs';

export type Settings = {
  workMin: number;
  pauseMin: number;
  snoozeMin: number;
  graceMin: number;
  newPerDay: number;
  newPerSession: number;
  sessionCards: number;
  engine: 'claude' | 'agy';
  claudeModel: string;
  agyModel: string;
  agentTimeoutMin: number;
  permissionMode: 'acceptEdits' | 'auto' | 'bypassPermissions';
  voiceLang: string;
  sttProvider: SttProvider;
  sttModel: string;
  sttVariant?: 'auto' | 'fp32' | 'fp16' | 'int8';
  ttsProvider: TtsProvider;
  ttsVariant?: 'auto' | 'fp32' | 'fp16' | 'int8';
  ttsProviders?: ServerTts[];
  ttsVoice: string;
  ttsRate: number;
  talkingEnabled: boolean;
  talkingEngine?: string;
  talkingModel?: string;
};

/** Shape returned by GET /api/settings. */
export type SettingsInfo = { settings: Settings; firstRun: boolean; workspace: string; nextWorkspace: string | null };

export type VoiceKeyProvider = 'groq' | 'gemini' | 'openai' | 'anthropic';
export type VoiceKeysStatus = Record<VoiceKeyProvider, { configured: boolean; source: 'saved' | 'env' | null }>;

export const ALL_TTS_PROVIDERS: { id: ServerTts; label: string }[] = [
  { id: 'kokoro', label: 'Kokoro-82M (Local)' },
  { id: 'gemini', label: 'Gemini Natural Voices (API key)' },
  { id: 'windows', label: 'Windows Voices (Server)' },
  { id: 'openai', label: 'OpenAI Neural TTS (API key)' },
];

export const DIRECT_STT_MODELS: Partial<Record<SttProvider, { id: string; label: string }[]>> = {
  parakeet: [{ id: 'parakeet-tdt-0.6b-v3', label: 'parakeet-tdt-0.6b-v3 (25 languages, auto-detect)' }],
  groq: [
    { id: 'whisper-large-v3-turbo', label: 'whisper-large-v3-turbo (fastest)' },
    { id: 'whisper-large-v3', label: 'whisper-large-v3 (most accurate)' },
  ],
  gemini: [{ id: 'gemini-3.8-flash', label: 'gemini-3.8-flash (fast inline WAV)' }],
  openai: [
    { id: 'gpt-4o-mini-transcribe', label: 'gpt-4o-mini-transcribe (fast)' },
    { id: 'whisper-1', label: 'whisper-1' },
  ],
};
