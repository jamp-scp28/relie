//! Adapters to the outside world: SQLite, the agent CLIs, Whisper, pandoc, Google Drive, Telegram, Windows.
pub mod cli;
pub mod db;
pub mod dpapi;
pub mod google_drive;
pub mod os;
pub mod packs;
pub mod pandoc;
pub mod secrets;
pub mod telegram_bot;
pub mod whisper;
