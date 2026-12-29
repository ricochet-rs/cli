//! Background update checking and notification.
//!
//! Checks for new CLI versions via the GitHub Releases API every 24 hours and
//! notifies the user via stderr. Skipped when a package manager such as Homebrew
//! installed the binary (it manages updates there), when RICOCHET_NO_UPDATE_CHECK is set, or when
//! skip_update_check is set in the config (auto-set after repeated GitHub API failures).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::config::Config;

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_API_URL: &str = "https://api.github.com/repos/ricochet-rs/cli/releases/latest";
const RELEASE_NOTES_BASE: &str = "https://github.com/ricochet-rs/cli/releases/tag";
const CHECK_INTERVAL_SECS: u64 = 60 * 60 * 24; // 24 hours
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// A package manager that owns the installed binary and therefore its updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageManager {
    Homebrew,
    Nix,
}

impl PackageManager {
    /// Detect the package manager owning the binary at `exe`, which must be fully resolved.
    pub(crate) fn detect(exe: &Path) -> Option<Self> {
        if exe.starts_with("/nix/store") {
            return Some(Self::Nix);
        }
        if exe.starts_with("/opt/homebrew")
            || exe
                .components()
                .any(|component| component.as_os_str() == "Cellar")
        {
            return Some(Self::Homebrew);
        }
        None
    }

    /// Detect the package manager owning the running binary.
    pub(crate) fn detect_current() -> Option<Self> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        Self::detect(&exe)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Homebrew => "Homebrew",
            Self::Nix => "Nix",
        }
    }

    /// The command that updates the binary through this package manager.
    pub(crate) fn upgrade_hint(self) -> &'static str {
        match self {
            Self::Homebrew => "brew upgrade ricochet",
            Self::Nix => "update the ricochet package through Nix",
        }
    }
}

/// Result of a background update check for the caller to apply to its own `Config`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    Done,
    DisableChecks(u32),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateCache {
    pub(crate) last_checked: chrono::DateTime<chrono::Utc>,
    pub(crate) latest_version: String,
    #[serde(default)]
    pub(crate) consecutive_failures: u32,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
}

impl UpdateCache {
    /// Construct a fresh cache entry for a successfully fetched version.
    pub(crate) fn for_version(latest_version: String) -> Self {
        Self {
            last_checked: chrono::Utc::now(),
            latest_version,
            consecutive_failures: 0,
        }
    }

    /// Returns true if `latest_version` is newer than the currently running binary.
    pub(crate) fn is_update_available(&self) -> bool {
        is_newer(CURRENT_VERSION, &self.latest_version)
    }

    pub(crate) fn path() -> Result<PathBuf> {
        let cache_dir = dirs::cache_dir().context("Failed to get cache directory")?;
        Ok(cache_dir.join("ricochet").join("update-check.json"))
    }

    pub fn load() -> Option<UpdateCache> {
        let path = Self::path().ok()?;
        let content = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&content).ok()
    }

    pub(crate) fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("Failed to create cache directory")?;
        }
        let content =
            serde_json::to_string_pretty(self).context("Failed to serialize update cache")?;
        std::fs::write(&path, content).context("Failed to write update cache")?;
        Ok(())
    }

    /// Advance the failure counter and return whether automatic checks should be disabled.
    fn record_failure(&mut self) -> UpdateCheckOutcome {
        self.last_checked = chrono::Utc::now();
        self.consecutive_failures += 1;
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            UpdateCheckOutcome::DisableChecks(MAX_CONSECUTIVE_FAILURES)
        } else {
            UpdateCheckOutcome::Done
        }
    }

    /// Background task: fetch latest version and update only the cache file.
    pub(crate) async fn check_for_update() -> UpdateCheckOutcome {
        let previous = Self::load();

        match fetch_latest_version().await {
            Ok(latest) => {
                let cache = Self::for_version(latest);
                let _ = cache.save();
                UpdateCheckOutcome::Done
            }
            Err(_) => {
                let mut cache =
                    previous.unwrap_or_else(|| Self::for_version(CURRENT_VERSION.to_string()));
                let outcome = cache.record_failure();
                let _ = cache.save();
                outcome
            }
        }
    }

    /// Print a one-line stderr notice if a newer version is recorded in the cache.
    /// Reads the on-disk cache synchronously — no network call.
    pub fn maybe_notify(&self, config: &Config) {
        if config.suppresses_update_checks() {
            return;
        }
        use colored::Colorize;
        if self.is_update_available() {
            eprintln!(
                "\n{} A new version of ricochet is available: {} -> {}\n  Update with: {}\n  Release notes: {}",
                "notice:".yellow().bold(),
                CURRENT_VERSION.dimmed(),
                self.latest_version.green().bold(),
                "ricochet self update".bright_cyan(),
                release_notes_url(&self.latest_version).dimmed(),
            );
        }
    }

    /// If the last update check was more than 24h ago (or never), spawn a background
    /// tokio task to fetch the latest version and refresh the cache.
    /// Returns the JoinHandle so the caller can await it and apply any config change.
    pub fn trigger_background_check(
        config: &Config,
    ) -> Option<tokio::task::JoinHandle<UpdateCheckOutcome>> {
        if config.suppresses_update_checks() {
            return None;
        }

        let should_check = match Self::load() {
            None => true,
            Some(cache) => {
                let age = chrono::Utc::now()
                    .signed_duration_since(cache.last_checked)
                    .num_seconds()
                    .unsigned_abs();
                age >= CHECK_INTERVAL_SECS
            }
        };

        if should_check {
            Some(tokio::spawn(Self::check_for_update()))
        } else {
            None
        }
    }
}

pub(crate) fn release_notes_url(version: &str) -> String {
    format!("{}/v{}", RELEASE_NOTES_BASE, version)
}

/// Fetch the latest release version string (without leading 'v') from GitHub.
pub(crate) async fn fetch_latest_version() -> Result<String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("ricochet-cli/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(10))
        .build()?;

    let release: GitHubRelease = client
        .get(GITHUB_API_URL)
        .send()
        .await
        .context("Failed to contact GitHub API")?
        .error_for_status()
        .context("GitHub API returned error")?
        .json()
        .await
        .context("Failed to parse GitHub API response")?;

    Ok(release.tag_name.trim_start_matches('v').to_string())
}

/// Returns true if `candidate` is a newer version than `current`.
fn is_newer(current: &str, candidate: &str) -> bool {
    fn parse(v: &str) -> Option<(u64, u64, u64)> {
        let v = v.split('-').next()?;
        let parts: Vec<u64> = v.split('.').filter_map(|p| p.parse().ok()).collect();
        if parts.len() >= 3 {
            Some((parts[0], parts[1], parts[2]))
        } else {
            None
        }
    }
    match (parse(current), parse(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_package_manager_from_resolved_path() {
        let cases = [
            (
                "/opt/homebrew/Cellar/ricochet/1.3.0/bin/ricochet",
                Some(PackageManager::Homebrew),
            ),
            (
                "/usr/local/Cellar/ricochet/1.3.0/bin/ricochet",
                Some(PackageManager::Homebrew),
            ),
            (
                "/home/linuxbrew/.linuxbrew/Cellar/ricochet/1.3.0/bin/ricochet",
                Some(PackageManager::Homebrew),
            ),
            (
                "/nix/store/abc-ricochet-1.3.0/bin/ricochet",
                Some(PackageManager::Nix),
            ),
            ("/usr/local/bin/ricochet", None),
            ("/home/user/.local/bin/ricochet", None),
        ];
        for (path, expected) in cases {
            assert_eq!(PackageManager::detect(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn test_is_newer_basic() {
        assert!(is_newer("0.3.0", "0.4.0"));
        assert!(is_newer("0.3.0", "0.3.1"));
        assert!(is_newer("0.3.0", "1.0.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.4.0", "0.3.0"));
    }

    #[test]
    fn test_is_newer_double_digit() {
        assert!(is_newer("0.9.0", "0.10.0"));
        assert!(!is_newer("0.10.0", "0.9.0"));
    }

    #[test]
    fn test_is_newer_with_prerelease() {
        assert!(is_newer("0.3.0-abc1234", "0.4.0"));
        assert!(!is_newer("0.4.0", "0.3.0-abc1234"));
    }

    #[test]
    fn test_is_newer_unparseable_returns_false() {
        assert!(!is_newer("0.3.0", "garbage"));
        assert!(!is_newer("garbage", "0.4.0"));
        assert!(!is_newer("garbage", "also-garbage"));
    }

    #[test]
    fn test_release_notes_url() {
        assert_eq!(
            release_notes_url("0.4.0"),
            "https://github.com/ricochet-rs/cli/releases/tag/v0.4.0"
        );
    }

    #[test]
    fn test_cache_roundtrip_with_failures() {
        let cache = UpdateCache {
            last_checked: chrono::Utc::now(),
            latest_version: "0.4.0".to_string(),
            consecutive_failures: 2,
        };
        let json = serde_json::to_string(&cache).unwrap();
        let loaded: UpdateCache = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.consecutive_failures, 2);
        assert_eq!(loaded.latest_version, "0.4.0");
    }

    #[test]
    fn test_cache_deserializes_without_failures_field() {
        // Backward compat: old cache files won't have consecutive_failures
        let json = r#"{"last_checked":"2026-02-20T00:00:00Z","latest_version":"0.3.0"}"#;
        let loaded: UpdateCache = serde_json::from_str(json).unwrap();
        assert_eq!(loaded.consecutive_failures, 0);
    }

    #[test]
    fn test_record_failure_disables_after_threshold() {
        let mut cache = UpdateCache::for_version(CURRENT_VERSION.to_string());

        assert_eq!(cache.record_failure(), UpdateCheckOutcome::Done);
        assert_eq!(cache.consecutive_failures, 1);

        assert_eq!(cache.record_failure(), UpdateCheckOutcome::Done);
        assert_eq!(cache.consecutive_failures, 2);

        assert_eq!(
            cache.record_failure(),
            UpdateCheckOutcome::DisableChecks(MAX_CONSECUTIVE_FAILURES)
        );
        assert_eq!(cache.consecutive_failures, MAX_CONSECUTIVE_FAILURES);
    }
}
