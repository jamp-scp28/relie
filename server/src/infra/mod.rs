//! Adapters to the outside world: SQLite, the agent CLIs (ACP), Whisper, pandoc, Google Drive, Telegram, Windows.
pub mod acp;
pub mod checks;
pub mod cli;
pub mod codemap;
pub mod db;
pub mod dpapi;
pub mod gitstatus;
pub mod google_drive;
pub mod mcp;
pub mod os;
pub mod plugins;
pub mod pandoc;
pub mod secrets;
pub mod settings;
pub mod telegram_bot;
pub mod voice;
pub mod whisper;
