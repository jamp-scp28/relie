import type { SettingsTabId } from './types';

/** One searchable setting on the Settings page. `id` doubles as the DOM anchor for jump-to. */
export type SettingsEntry = {
  id: string;
  tab: SettingsTabId;
  title: string;
  description: string;
  keywords: string[];
};

export const SETTINGS_TABS: { id: SettingsTabId; label: string }[] = [
  { id: 'general', label: 'General' },
  { id: 'agents', label: 'Agents' },
  { id: 'voice', label: 'Voice' },
  { id: 'learn', label: 'Learn' },
  { id: 'integrations', label: 'Integrations' },
  { id: 'programs', label: 'Programs' },
];

export const SETTINGS_REGISTRY: SettingsEntry[] = [
  // General
  { id: 'workspace', tab: 'general', title: 'Workspace folder', description: 'Where documents, study material, database, secrets and private plugins live.', keywords: ['folder', 'path', 'directory', 'library', 'data', 'location'] },
  { id: 'theme', tab: 'general', title: 'Theme', description: 'Color theme: Beige, Midnight Navy or Midnight Day.', keywords: ['appearance', 'dark', 'light', 'color', 'navy', 'beige', 'blue'] },
  { id: 'office-mode', tab: 'general', title: 'Office mode', description: 'Default dashboard view: Office (project desks) or Cockpit (radar). Toggle anytime with C.', keywords: ['office', 'cockpit', 'view', 'dashboard', 'desks', 'radar', 'layout'] },
  { id: 'work-block', tab: 'general', title: 'Work block', description: 'Minutes of focused work before a pause.', keywords: ['work clock', 'pomodoro', 'timer', 'focus', 'minutes', 'workMin'] },
  { id: 'pause', tab: 'general', title: 'Pause', description: 'Length of the break between work blocks.', keywords: ['work clock', 'break', 'rest', 'pauseMin'] },
  { id: 'snooze', tab: 'general', title: 'Snooze', description: 'Extra minutes added when you snooze a pause.', keywords: ['work clock', 'delay', 'snoozeMin'] },
  { id: 'grace', tab: 'general', title: 'Prompt waits', description: 'How long a pause prompt waits for an answer.', keywords: ['work clock', 'grace', 'timeout', 'graceMin'] },

  // Agents
  { id: 'engine', tab: 'agents', title: 'Agent engine', description: 'Which CLI runs agents: Claude or AGY.', keywords: ['claude', 'agy', 'cli', 'runner', 'backend'] },
  { id: 'claude-model', tab: 'agents', title: 'Claude model', description: 'Model used when the engine is Claude.', keywords: ['opus', 'sonnet', 'haiku', 'llm', 'ai'] },
  { id: 'agy-model', tab: 'agents', title: 'AGY model', description: 'Model used when the engine is AGY; refresh to re-read the installed model list.', keywords: ['gemini', 'llm', 'ai', 'refresh'] },
  { id: 'permission-mode', tab: 'agents', title: 'Permission mode', description: 'How much Claude may do without asking: Safe, Auto or Unrestricted.', keywords: ['acceptEdits', 'auto', 'bypass', 'security', 'approval', 'safety'] },
  { id: 'agent-timeout', tab: 'agents', title: 'Agent idle limit', description: 'Minutes without output before an agent is stopped.', keywords: ['timeout', 'idle', 'hang', 'stuck', 'agentTimeoutMin'] },

  // Voice
  { id: 'voice-lang', tab: 'voice', title: 'Voice language', description: 'Language for speech recognition and speech.', keywords: ['language', 'locale', 'spanish', 'english'] },
  { id: 'stt-provider', tab: 'voice', title: 'Speech-to-text provider', description: 'Who transcribes your voice: Parakeet (local), Groq, Gemini, OpenAI or Auto.', keywords: ['stt', 'transcription', 'dictation', 'microphone', 'whisper', 'parakeet'] },
  { id: 'stt-model', tab: 'voice', title: 'Speech-to-text model', description: 'Model used by the selected transcription provider.', keywords: ['stt', 'whisper', 'transcribe'] },
  { id: 'parakeet-local', tab: 'voice', title: 'Parakeet local model', description: 'Download and manage the local Parakeet STT model and its precision.', keywords: ['local', 'gpu', 'cpu', 'int8', 'fp32', 'download', 'offline'] },
  { id: 'tts-providers', tab: 'voice', title: 'Text-to-speech providers', description: 'Voices used to read replies: Kokoro, Gemini, Windows or OpenAI.', keywords: ['tts', 'speech', 'speak', 'read aloud', 'kokoro'] },
  { id: 'kokoro-local', tab: 'voice', title: 'Kokoro local model', description: 'Download and manage the local Kokoro TTS model and its precision.', keywords: ['local', 'tts', 'int8', 'fp32', 'download', 'offline'] },
  { id: 'tts-voice', tab: 'voice', title: 'Voice', description: 'Which voice speaks, including custom blends.', keywords: ['tts', 'voice', 'blend', 'speaker'] },
  { id: 'tts-rate', tab: 'voice', title: 'Speech rate', description: 'How fast the voice speaks.', keywords: ['tts', 'speed', 'rate', 'fast', 'slow'] },
  { id: 'voice-keys', tab: 'voice', title: 'Voice API keys', description: 'Save or forget Groq, Gemini, OpenAI and Anthropic keys for voice features.', keywords: ['api key', 'secret', 'token', 'groq', 'gemini', 'openai', 'anthropic'] },
  { id: 'talking-agent', tab: 'voice', title: 'Talking Agent', description: 'Auto-narrate events out loud, and which engine writes the narration.', keywords: ['narrate', 'announce', 'talking', 'speak events', 'haiku'] },

  // Learn
  { id: 'new-per-day', tab: 'learn', title: 'New cards per day', description: 'Maximum new study cards introduced per day.', keywords: ['study', 'cards', 'spaced repetition', 'newPerDay'] },
  { id: 'new-per-session', tab: 'learn', title: 'New cards per session', description: 'Maximum new cards in one study session.', keywords: ['study', 'cards', 'newPerSession'] },
  { id: 'session-cards', tab: 'learn', title: 'Cards per session', description: 'Total cards reviewed in one study session.', keywords: ['study', 'cards', 'review', 'sessionCards'] },

  // Integrations / Programs
  { id: 'integrations', tab: 'integrations', title: 'Integrations', description: 'Connect external services such as Jira, Google Drive and Telegram.', keywords: ['jira', 'drive', 'telegram', 'connect', 'oauth', 'service'] },
  { id: 'programs', tab: 'programs', title: 'Programs', description: 'Check which required programs are installed (git, node, pandoc and others).', keywords: ['checks', 'dependencies', 'install', 'git', 'node', 'pandoc', 'cli'] },
];
