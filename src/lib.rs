pub mod app;
pub mod client;
pub mod commands;
pub mod config;
pub mod crypto;
pub mod env_vars;
pub mod item;
pub(crate) mod log_stream;
pub mod output;
pub mod task;
pub mod update;
pub mod utils;

pub use output::OutputFormat;

#[cfg(test)]
pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
