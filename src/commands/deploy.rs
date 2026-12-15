use crate::commands::log::{Lines, LogEnd, follow_deployment_logs};
use crate::utils::{Exclusion, classify_bundle, format_size};
use crate::{
    OutputFormat,
    client::{DeployProgress, RestoreProgress, RicochetClient},
    config::Config,
    item::settings::SettingsSync,
};
use anyhow::{Context, Result, bail};
use colored::Colorize;
use dialoguer::{Confirm, theme::ColorfulTheme};
use indicatif::{ProgressBar, ProgressStyle};
use ricochet_core::{
    config::git::GitRepo,
    content::{ContentItem, ContentType},
    kinds::ServerYml,
    language::Package,
};
use serde::{Serialize, ser::SerializeStruct};
use std::path::{Path, PathBuf};

/// The one file name the server.yml standard accepts, in any directory of the bundle.
const SERVER_YML: &str = "_server.yml";

/// Apply the server.yml rules the server enforces, failing here rather than after a pointless upload.
fn verify_server_yml(dir: &Path, entrypoint: &Path) -> Result<()> {
    if entrypoint.file_name() != Some(SERVER_YML.as_ref()) {
        bail!(
            "An r-server item must declare an entrypoint named `{SERVER_YML}`, not `{}`",
            entrypoint.display()
        );
    }

    let raw = std::fs::read_to_string(dir.join(entrypoint)).with_context(|| {
        format!(
            "An r-server item needs its `{SERVER_YML}` at {}",
            entrypoint.display()
        )
    })?;
    let engine = ServerYml::from_yaml(&raw)?.engine;

    eprintln!(
        "  {} Using the {} engine, which must be in renv.lock",
        "→".bright_cyan(),
        engine.to_string().bright_cyan()
    );
    Ok(())
}

/// Record the ID the server assigned to a new content item in its `_ricochet.toml`.
fn write_content_id(toml_path: &Path, id: &str) -> Result<()> {
    let original = std::fs::read_to_string(toml_path)?;
    // FIXME: use toml-edit
    let updated = set_content_id_in_toml(&original, id);
    std::fs::write(toml_path, updated)?;
    Ok(())
}

fn set_content_id_in_toml(original: &str, id: &str) -> String {
    let mut out = String::with_capacity(original.len() + id.len() + 12);
    let mut replaced = false;
    let has_id_line = original.lines().any(|line| {
        line.trim_start()
            .strip_prefix("id")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    });

    for chunk in original.split_inclusive('\n') {
        let (line, ending) = match chunk.strip_suffix("\r\n") {
            Some(stripped) => (stripped, "\r\n"),
            None => match chunk.strip_suffix('\n') {
                Some(stripped) => (stripped, "\n"),
                None => (chunk, ""),
            },
        };

        if !replaced && has_id_line {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("id")
                && rest.trim_start().starts_with('=')
            {
                let indent = &line[..line.len() - trimmed.len()];
                out.push_str(indent);
                out.push_str("id = \"");
                out.push_str(id);
                out.push('"');
                out.push_str(ending);
                replaced = true;
                continue;
            }
        } else if !replaced && !has_id_line && line == "[content]" {
            out.push_str("[content]");
            out.push_str(if ending.is_empty() { "\n" } else { ending });
            out.push_str("id = \"");
            out.push_str(id);
            out.push('"');
            out.push_str(ending);
            replaced = true;
            continue;
        }

        out.push_str(chunk);
    }

    out
}

/// What a deploy reads and checks on disk before it contacts the server.
struct LocalDeploy {
    item: ContentItem,
    /// Files outside the deployed directory that land at the bundle root.
    extra_root_files: Vec<(PathBuf, String)>,
}

impl LocalDeploy {
    fn read(path: &Path, toml_path: &Path) -> Result<Self> {
        // Read and parse _ricochet.toml
        let toml_content = std::fs::read_to_string(toml_path)?;
        let ricochet_toml = ContentItem::from_toml(&toml_content)?;

        let content_type = ricochet_toml.content.content_type;
        let kind = if content_type.is_task() {
            "task"
        } else {
            "app"
        };
        let change = if ricochet_toml.content.id.is_some() {
            "updated"
        } else {
            "new"
        };
        let name = ricochet_toml.content.name.trim();
        let name = if name.is_empty() {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        } else {
            name.into()
        };
        eprintln!(
            "\n{} ({change} {kind})\n  Path:       {}\n  Type:       {content_type}",
            name.bold(),
            path.display()
        );

        // check for existence of packages file, searching parent dirs for uv workspaces
        let pkgs = ricochet_toml.language.packages.clone();
        let pkg_path = path.join(pkgs.to_string());
        let mut extra_root_files = Vec::new();

        if !pkg_path.exists() {
            if let Package::UvLock = pkgs {
                // uv workspaces keep uv.lock at the workspace root — search parent dirs
                if let Some(found) = crate::utils::find_in_parent_dirs(path, "uv.lock") {
                    eprintln!(
                        "  {} Using {} from workspace root",
                        "→".bright_cyan(),
                        found.display().to_string().bright_cyan()
                    );
                    extra_root_files.push((found, "uv.lock".to_string()));
                } else {
                    bail!(
                        "Required package file `uv.lock` not found.\n  {} Create it by running `uv init`",
                        "Hint:".yellow().bold(),
                    );
                }
            } else {
                let hint = match pkgs {
                    Package::RenvLock => "Create it by running `renv::snapshot()` in R",
                    Package::ManifestToml => "Create it by running `Pkg.instantiate()` in Julia",
                    Package::UvLock => unreachable!(),
                };
                bail!(
                    "Required package file `{}` not found.\n  {} {}",
                    pkgs,
                    "Hint:".yellow().bold(),
                    hint
                );
            }
        }

        // if python and no .python-version, check parent dirs (workspace root)
        if let Package::UvLock = pkgs
            && !path.join(".python-version").exists()
        {
            if let Some(found) = crate::utils::find_in_parent_dirs(path, ".python-version") {
                eprintln!(
                    "  {} Using {} from workspace root",
                    "→".bright_cyan(),
                    found.display().to_string().bright_cyan()
                );
                extra_root_files.push((found, ".python-version".to_string()));
            } else {
                bail!("Please create a `.python-version` via `uv python pin`")
            }
        }

        if content_type == ContentType::RServer {
            verify_server_yml(path, &ricochet_toml.content.entrypoint)?;
        }

        Ok(Self {
            item: ricochet_toml,
            extra_root_files,
        })
    }
}

/// What `deploy` does once the server accepts the bundle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AfterUpload {
    Exit,
    /// Stream the deployment's restore logs until they end, keeping `Lines` on screen as `ricochet log` does.
    FollowLogs(Option<Lines>),
}

#[allow(clippy::too_many_arguments)]
pub async fn deploy(
    config: &Config,
    server_ref: Option<&str>,
    path: PathBuf,
    _name: Option<String>,
    _description: Option<String>,
    env: Vec<String>,
    after_upload: AfterUpload,
    settings: SettingsSync,
    format: OutputFormat,
    debug: bool,
) -> Result<()> {
    if !path.exists() {
        anyhow::bail!("Path does not exist: {}", path.display());
    }

    // Resolve server configuration early so we can bail before the init dialog
    // if the user has no API key configured
    let server_config = config.resolve_server(server_ref)?;
    let client = RicochetClient::new(&server_config)?;

    client.preflight_key_check().await?;

    // Check for _ricochet.toml
    let toml_path = if path.is_dir() {
        path.join("_ricochet.toml")
    } else {
        anyhow::bail!("Path must be a directory containing _ricochet.toml");
    };

    if !toml_path.exists() {
        // Check if we're in an interactive terminal (not in tests or CI)
        if !crate::utils::is_non_interactive() {
            let confirmed = Confirm::with_theme(&ColorfulTheme::default())
                .with_prompt(format!(
                    "No _ricochet.toml found. Would you like to create one? (deploying to {})",
                    server_config.url.as_str().trim_end_matches('/')
                ))
                .default(true)
                .interact()?;

            if !confirmed {
                anyhow::bail!("No _ricochet.toml provided. Please create one with `ricochet init`");
            }

            // Create _ricochet.toml using init command
            crate::commands::init::init_rico_toml(
                &path,
                false,
                false,
                crate::commands::init::InitAnswers::default(),
                OutputFormat::Table,
            )?;
        } else {
            // Non-interactive mode (tests, CI, etc.)
            anyhow::bail!(
                "No _ricochet.toml found in {}. Please create one with `ricochet init`",
                path.display()
            );
        }
    }

    let LocalDeploy {
        item: ricochet_toml,
        extra_root_files,
    } = LocalDeploy::read(&path, &toml_path)?;
    let content_id = ricochet_toml.content.id.clone();
    let (label, route) = if ricochet_toml.content.content_type.is_task() {
        ("Task:", "tasks")
    } else {
        ("App:", "apps")
    };

    // Resolve and encrypt environment variables, if any were provided.
    // Only named keys are sent; whole dotfiles are never auto-loaded.
    let env_vars = if env.is_empty() {
        None
    } else {
        let resolved = crate::env_vars::resolve_env_vars(&env, &path)?;
        let pub_key = client.get_public_key().await?;
        Some(crate::crypto::encrypt_env_vars(&pub_key, &resolved)?)
    };

    let progress = if format == OutputFormat::Json {
        DeployProgress::Events
    } else {
        let pb = ProgressBar::new_spinner();
        pb.set_style(ProgressStyle::default_spinner().template("  {spinner:.green} {msg}")?);
        pb.enable_steady_tick(std::time::Duration::from_millis(80));
        DeployProgress::Bar(pb)
    };

    match client
        .deploy(
            &path,
            content_id.clone(),
            &toml_path,
            &extra_root_files,
            env_vars,
            &progress,
            debug,
        )
        .await
    {
        Ok(response) => {
            progress.finish();

            let id = response.get("id").and_then(|v| v.as_str());
            let deployment_id = response
                .get("deployment_id")
                .or_else(|| response.get("deploymentId"))
                .and_then(|v| v.as_str());

            // A new content item only learns its ID here, so write it back.
            // The deploy already succeeded, so a failed write must not invite a retry that creates a second item.
            if let Some(id) = id
                && content_id.is_none()
                && let Err(e) = write_content_id(&toml_path, id)
            {
                eprintln!(
                    "{} Deployed, but could not record the ID in {}: {e}\n  Add `id = \"{id}\"` under [content] before deploying again, or the next deploy creates a new item.",
                    "⚠".yellow(),
                    toml_path.display()
                );
            }

            if let Some(id) = &content_id {
                settings.run(&client, id, &ricochet_toml).await?;
            }

            let follow = match after_upload {
                AfterUpload::Exit => None,
                AfterUpload::FollowLogs(lines) => Some(lines),
            };
            let followable = || {
                deployment_id.context(
                    "The server did not return a deployment ID, so its logs cannot be followed. Update the Ricochet server to use `deploy --follow`.",
                )
            };

            if let DeployProgress::Events = progress {
                // `done` ends the stream, so under `--follow` it comes after the log records, once the deployment settles.
                if let Some(lines) = follow {
                    let deployment_id = followable()?;
                    // The logs open once the restore leaves the queue, so the phase is read on either side of that wait.
                    let mut restore = RestoreProgress::default();
                    restore.report(&client, deployment_id).await?;
                    let log_ids = client.deployment_logs(deployment_id).await?;
                    restore.report_logs_opened(&client, deployment_id).await?;
                    if follow_deployment_logs(
                        &client,
                        server_ref,
                        deployment_id,
                        &log_ids,
                        lines,
                        format,
                    )
                    .await?
                        == LogEnd::ReaderGone
                    {
                        return Ok(());
                    }
                }
                DeployProgress::emit_done(&response);
                return Ok(());
            }

            let table = || {
                let Some(id) = id else {
                    return Ok(serde_json::to_string_pretty(&response)?);
                };

                let base_url = server_config.url.as_str().trim_end_matches('/');
                let mut output = format!("  {label:<12}{base_url}/{route}/{id}/overview");

                if let Some(deployment_id) = deployment_id {
                    output.push_str(&format!(
                        "\n  Deployment: {base_url}/deployments/{deployment_id}"
                    ));
                }

                Ok(output)
            };

            let Some(lines) = follow else {
                return format.print(&response, table);
            };
            // The log records that follow need the payload as a record too, so stdout stays one record per line.
            println!("{}", format.render_record(&response, table)?);
            let deployment_id = followable()?;
            let log_ids = client.deployment_logs(deployment_id).await?;
            follow_deployment_logs(&client, server_ref, deployment_id, &log_ids, lines, format)
                .await?;
            Ok(())
        }
        Err(e) => {
            progress.finish();

            // The error event's `kind` stands in for the hints, which would also discard the error's type.
            if let DeployProgress::Events = progress {
                return Err(e);
            }

            if e.to_string().contains("first deployment") {
                eprintln!("{} Deployment failed: {}\n", "✗".red().bold(), e);
                eprintln!("{}", "Hint:".yellow().bold());
                eprintln!(
                    "  Environment variables can only be set on a content item's first deployment."
                );
                eprintln!(
                    "  Re-deploy without {} and set or change variables via the web UI.",
                    "--env".bright_cyan()
                );
                anyhow::bail!("")
            }

            // Provide helpful context for 403 errors when updating existing content
            if let Some(id) = content_id.as_ref()
                && e.to_string().contains("403")
            {
                eprintln!("{} Deployment failed: {}\n", "✗".red().bold(), e);
                eprintln!("{}", "Hint:".yellow().bold());
                eprintln!(
                    "  You're trying to update content item: {}",
                    id.bright_cyan()
                );
                eprintln!("  This error usually means:");
                eprintln!("    • The content ID doesn't exist on this server");
                eprintln!("    • Your API key lacks permission to modify this content item");
                eprintln!("    • The content item was created on a different server\n");
                eprintln!("  Try:");
                eprintln!(
                    "    1. Run {} or {} to verify the content item exists",
                    "ricochet app list".bright_cyan(),
                    "ricochet task list".bright_cyan()
                );
                eprintln!(
                    "    2. Check if you're connected to the correct server: {}",
                    server_config.url.as_str().bright_cyan()
                );
                eprintln!(
                    "    3. Remove the 'id' field from _ricochet.toml to create a new content item instead"
                );
                anyhow::bail!("")
            }
            anyhow::bail!("Deployment failed: {}", e)
        }
    }
}

/// Under `-F json`, write the `error` event for a failed deploy, then pass `deployed` on.
pub fn emit_error_event(format: OutputFormat, deployed: Result<()>) -> Result<()> {
    if let Err(e) = &deployed
        && format == OutputFormat::Json
    {
        DeployProgress::emit_error(e)?;
    }
    deployed
}

/// A file `deploy --dry-run` reports, with the verdict a deploy would reach on it.
struct DryRunFile {
    /// Path inside the bundle.
    path: PathBuf,
    size: u64,
    exclusion: Option<Exclusion>,
    /// Where a file from outside the deployed directory is read from.
    source: Option<PathBuf>,
}

impl Serialize for DryRunFile {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut file = serializer.serialize_struct("DryRunFile", 5)?;
        file.serialize_field("path", &self.path)?;
        file.serialize_field("included", &self.exclusion.is_none())?;
        file.serialize_field("size", &self.size)?;
        match &self.exclusion {
            Some(reason) => file.serialize_field("reason", reason)?,
            None => file.skip_field("reason")?,
        }
        match &self.source {
            Some(source) => file.serialize_field("source", source)?,
            None => file.skip_field("source")?,
        }
        file.end()
    }
}

#[derive(Serialize)]
struct DryRun {
    files: Vec<DryRunFile>,
}

/// Count files for a person, as in "1 file" or "3 files".
fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_string()
    } else {
        format!("{count} files")
    }
}

impl DryRun {
    fn render_table(&self) -> String {
        let (included, excluded): (Vec<_>, Vec<_>) =
            self.files.iter().partition(|file| file.exclusion.is_none());

        let total: u64 = included.iter().map(|file| file.size).sum();
        let mut output = format!(
            "  {} {} ({})",
            "Would bundle".bold(),
            file_count(included.len()),
            format_size(total)
        );
        for file in &included {
            output.push_str(&format!(
                "\n    {}  {}",
                file.path.display(),
                format_size(file.size)
            ));
            if let Some(source) = &file.source {
                output.push_str(&format!("  (from {})", source.display()));
            }
        }

        if !excluded.is_empty() {
            let mut reasons: Vec<(&Exclusion, Vec<&DryRunFile>)> = Vec::new();
            for file in &excluded {
                let Some(reason) = &file.exclusion else {
                    continue;
                };
                match reasons.iter_mut().find(|(known, _)| *known == reason) {
                    Some((_, files)) => files.push(file),
                    None => reasons.push((reason, vec![file])),
                }
            }

            output.push_str(&format!(
                "\n  {} {}",
                "Would leave out".bold(),
                file_count(excluded.len())
            ));
            for (reason, files) in reasons {
                let size: u64 = files.iter().map(|file| file.size).sum();
                output.push_str(&format!(
                    "\n    {reason}  {} ({})",
                    file_count(files.len()),
                    format_size(size)
                ));
                // Caches and virtual environments run to thousands of files nobody needs listed.
                if *reason == Exclusion::AlwaysExcluded {
                    continue;
                }
                for file in files {
                    output.push_str(&format!(
                        "\n      {}  {}",
                        file.path.display(),
                        format_size(file.size)
                    ));
                }
            }
        }

        output
    }
}

/// Report the files a deploy of `path` would bundle, without contacting a server.
pub fn deploy_dry_run(path: &Path, format: OutputFormat) -> Result<()> {
    if !path.is_dir() {
        bail!("Path must be a directory containing _ricochet.toml");
    }
    let toml_path = path.join("_ricochet.toml");
    if !toml_path.exists() {
        bail!(
            "No _ricochet.toml found in {}. Please create one with `ricochet init`",
            path.display()
        );
    }

    let LocalDeploy {
        item,
        extra_root_files,
    } = LocalDeploy::read(path, &toml_path)?;

    let mut files = Vec::new();
    for candidate in classify_bundle(path, item.content.include, item.content.exclude)? {
        files.push(DryRunFile {
            size: std::fs::metadata(path.join(&candidate.path))?.len(),
            path: candidate.path,
            exclusion: candidate.exclusion,
            source: None,
        });
    }
    for (source, name) in extra_root_files {
        files.push(DryRunFile {
            path: name.into(),
            size: std::fs::metadata(&source)?.len(),
            exclusion: None,
            source: Some(source),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let report = DryRun { files };
    format.print(&report, || Ok(report.render_table()))
}

/// The Git URL formats the server can clone, listed in errors and warnings.
const GIT_URL_FORMATS: &str =
    "`https://host/owner/repo`, `ssh://git@host/owner/repo` or `git@host:owner/repo`";

/// Reject a Git URL the server cannot clone with a credential, and warn about one it may fail to clone.
fn check_git_url(repo: &GitRepo, credential: Option<&str>) -> Result<Vec<String>> {
    let url = &repo.url;
    let mut warnings = Vec::new();

    if repo.detect_protocol().is_err() {
        if credential.is_some() {
            bail!(
                "ricochet cannot clone `{url}` with embedded credential. Use one of the following formats {GIT_URL_FORMATS}."
            );
        }
        warnings.push(format!(
            "ricochet supports Git URLs in the formats {GIT_URL_FORMATS}, so cloning `{url}` may fail."
        ));
    }

    Ok(warnings)
}

#[allow(clippy::too_many_arguments)]
pub async fn deploy_git(
    config: &Config,
    server_ref: Option<&str>,
    git: String,
    branch: Option<String>,
    repo_path: Option<String>,
    config_path: Option<PathBuf>,
    credential: Option<String>,
    format: OutputFormat,
) -> Result<()> {
    let mut repo = GitRepo::from(git.as_str());
    repo.branch = branch.or(repo.branch);
    repo.path = repo_path.or(repo.path);
    for warning in check_git_url(&repo, credential.as_deref())? {
        eprintln!("{} {warning}", "⚠".yellow());
    }

    let server_config = config.resolve_server(server_ref)?;
    let client = RicochetClient::new(&server_config)?;
    client.preflight_key_check().await?;

    let toml_content = match config_path {
        Some(path) => Some(tokio::fs::read_to_string(path).await?),
        None => None,
    };

    eprintln!(
        "📦 Deploying Git-backed content item from {}\n",
        repo.url.bright_cyan()
    );

    let progress = if format == OutputFormat::Json {
        DeployProgress::Events
    } else {
        let pb = ProgressBar::new_spinner();
        pb.set_style(ProgressStyle::default_spinner().template("{spinner:.green} {msg}")?);
        pb.enable_steady_tick(std::time::Duration::from_millis(80));
        pb.set_message("Creating content item and starting deployment");
        DeployProgress::Bar(pb)
    };

    match client.deploy_git(&repo, toml_content, credential).await {
        Ok(response) => {
            progress.finish();

            if let DeployProgress::Events = progress {
                DeployProgress::emit_done(&response);
                return Ok(());
            }

            format.print(&response, || {
                let mut output = format!("{} Deployment successful!", "✓".green().bold());

                match response.get("id").and_then(|v| v.as_str()) {
                    Some(id) => {
                        let base_url = server_config.url.as_str().trim_end_matches('/');
                        output.push_str(&format!(
                            "\n\n{}\n  App Overview: {base_url}/apps/{id}/overview",
                            "Links:".bold()
                        ));
                    }
                    None => {
                        output
                            .push_str(&format!("\n\n{}", serde_json::to_string_pretty(&response)?));
                    }
                }
                Ok(output)
            })
        }
        Err(e) => {
            progress.finish();
            if let DeployProgress::Events = progress {
                return Err(e);
            }
            anyhow::bail!("Deployment failed: {}", e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn bundle(contents: &str) -> TempDir {
        let dir = TempDir::new().expect("tempdir");
        std::fs::write(dir.path().join(SERVER_YML), contents).expect("write _server.yml");
        dir
    }

    #[test]
    fn https_ssh_and_scp_like_git_urls_pass_without_warnings() {
        for url in [
            "https://github.com/org/repo",
            "ssh://git@github.com/org/repo.git",
            "git@github.com:org/repo.git",
        ] {
            let warnings = check_git_url(&GitRepo::from(url), Some("cred")).expect(url);
            assert!(warnings.is_empty(), "{url}: {warnings:?}");
        }
    }

    #[test]
    fn an_unsupported_scheme_with_a_credential_is_rejected() {
        let err = check_git_url(
            &GitRepo::from("http://git.example.com/org/repo"),
            Some("cred"),
        )
        .expect_err("http with a credential");
        assert!(err.to_string().contains("cannot clone"));
    }

    #[test]
    fn an_unsupported_scheme_without_a_credential_warns() {
        let warnings = check_git_url(&GitRepo::from("git://git.example.com/org/repo"), None)
            .expect("no credential");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn a_root_server_yml_naming_an_engine_passes() {
        let dir = bundle("engine: plumber2\nroutes:\n  - api.R\n");

        assert!(verify_server_yml(dir.path(), Path::new(SERVER_YML)).is_ok());
    }

    #[test]
    fn another_entrypoint_is_rejected_before_the_upload() {
        let dir = bundle("engine: plumber2\n");

        let err = verify_server_yml(dir.path(), Path::new("api.R")).expect_err("wrong entrypoint");
        assert!(err.to_string().contains("must declare an entrypoint named"));
    }

    #[test]
    fn a_missing_server_yml_is_rejected_before_the_upload() {
        let dir = TempDir::new().expect("tempdir");

        let err = verify_server_yml(dir.path(), Path::new(SERVER_YML)).expect_err("no _server.yml");
        assert!(err.to_string().contains("needs its `_server.yml`"));
    }

    /// The standard fixes the file name, not the directory it sits in.
    #[test]
    fn a_nested_server_yml_passes() {
        let dir = TempDir::new().expect("tempdir");
        std::fs::create_dir(dir.path().join("api")).expect("create api");
        std::fs::write(
            dir.path().join("api").join(SERVER_YML),
            "engine: plumber2\n",
        )
        .expect("write _server.yml");

        assert!(verify_server_yml(dir.path(), Path::new("api/_server.yml")).is_ok());
    }

    #[test]
    fn an_engine_that_is_not_a_package_name_is_rejected_before_the_upload() {
        let dir = bundle("engine: \"../evil\"\n");

        assert!(verify_server_yml(dir.path(), Path::new(SERVER_YML)).is_err());
    }

    #[test]
    fn set_content_id_inserts_under_content_and_replaces_existing() {
        let inserted = set_content_id_in_toml("[content]\nname = \"app\"\n", "01ABC");
        assert_eq!(inserted, "[content]\nid = \"01ABC\"\nname = \"app\"\n");

        let replaced =
            set_content_id_in_toml("[content]\n  id = \"01OLD\"\nname = \"app\"\n", "01NEW");
        assert_eq!(replaced, "[content]\n  id = \"01NEW\"\nname = \"app\"\n");
    }
}
