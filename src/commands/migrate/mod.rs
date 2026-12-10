//! `ricochet migrate`: move content from another hosting service onto Ricochet.

pub mod bundle;
mod shinyapps;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use colored::Colorize;
use comfy_table::{Table, presets::UTF8_FULL};
use ricochet_core::content::AccessType;
use serde::Serialize;

use crate::{
    OutputFormat,
    commands::migrate::{
        bundle::MigratedItem,
        shinyapps::{Application, ShinyappsClient, Visibility},
    },
};

/// How to reach a shinyapps.io account, with the token and secret from Account > Tokens.
#[derive(Debug, clap::Args)]
pub struct ShinyappsAccount {
    /// shinyapps.io token
    #[arg(long, env = "SHINYAPPS_TOKEN", hide_env_values = true)]
    token: String,
    /// shinyapps.io secret
    #[arg(long, env = "SHINYAPPS_SECRET", hide_env_values = true)]
    secret: String,
    /// Account name, needed only when the token reaches several accounts
    #[arg(long, env = "SHINYAPPS_ACCOUNT")]
    account: Option<String>,
    #[arg(long, env = "SHINYAPPS_API_URL", default_value = shinyapps::API_URL, hide = true)]
    api_url: String,
}

impl ShinyappsAccount {
    async fn applications(&self) -> Result<(ShinyappsClient, Vec<Application>)> {
        let client = ShinyappsClient::new(&self.api_url, self.token.clone(), &self.secret)?;
        let account_id = client.account_id(self.account.as_deref()).await?;
        let applications = client.applications(account_id).await?;
        Ok((client, applications))
    }
}

/// List the applications of a shinyapps.io account.
pub async fn list(account: &ShinyappsAccount, format: OutputFormat) -> Result<()> {
    let (_, applications) = account.applications().await?;
    format.print(&applications, || {
        if applications.is_empty() {
            return Ok("No applications on this shinyapps.io account".to_string());
        }
        let mut table = Table::new();
        table
            .load_style(UTF8_FULL)
            .set_header(["Name", "Status", "Visibility", "URL"]);
        for app in &applications {
            table.add_row([
                app.name.clone(),
                app.status.clone().unwrap_or_default(),
                match app.visibility() {
                    Some(Visibility::Public) => "public".to_string(),
                    Some(Visibility::Private) => "private".to_string(),
                    None => String::new(),
                },
                app.url.clone().unwrap_or_default(),
            ]);
        }
        Ok(table.to_string())
    })
}

/// Which applications `pull` migrates.
pub enum Selection {
    All,
    Named(Vec<String>),
}

#[derive(Debug, Serialize)]
struct Failure {
    name: String,
    error: String,
}

#[derive(Debug, Serialize)]
struct Migration {
    migrated: Vec<MigratedItem>,
    failed: Vec<Failure>,
}

/// Download applications from shinyapps.io and convert each into `<out>/<name>`.
pub async fn pull(
    account: &ShinyappsAccount,
    selection: Selection,
    out: &Path,
    access_type: Option<AccessType>,
    format: OutputFormat,
) -> Result<()> {
    let (client, applications) = account.applications().await?;
    let selected = match selection {
        Selection::All => applications,
        Selection::Named(names) => {
            let unknown = names
                .iter()
                .filter(|name| !applications.iter().any(|app| &app.name == *name))
                .map(String::as_str)
                .collect::<Vec<_>>();
            if !unknown.is_empty() {
                bail!("No shinyapps.io application named {}", unknown.join(", "));
            }
            applications
                .into_iter()
                .filter(|app| names.contains(&app.name))
                .collect()
        }
    };

    let mut migration = Migration {
        migrated: Vec::new(),
        failed: Vec::new(),
    };
    for app in selected {
        if format == OutputFormat::Table {
            eprintln!("{} Migrating {}", "→".bright_cyan(), app.name.bold());
        }
        match pull_one(&client, &app, out, access_type).await {
            Ok(item) => migration.migrated.push(item),
            Err(e) => migration.failed.push(Failure {
                name: app.name,
                error: format!("{e:#}"),
            }),
        }
    }

    format.print(&migration, || {
        let mut lines = migration.migrated.iter().map(render).collect::<Vec<_>>();
        for failure in &migration.failed {
            lines.push(format!(
                "{} {}: {}",
                "✗".red(),
                failure.name.bold(),
                failure.error
            ));
        }
        if lines.is_empty() {
            lines.push("No applications to migrate".to_string());
        }
        Ok(lines.join("\n\n"))
    })?;
    if !migration.failed.is_empty() {
        bail!(
            "{} of the applications could not be migrated",
            migration.failed.len()
        );
    }
    Ok(())
}

async fn pull_one(
    client: &ShinyappsClient,
    app: &Application,
    out: &Path,
    access_type: Option<AccessType>,
) -> Result<MigratedItem> {
    let bundle_id = app
        .bundle_id()
        .context("The application has never been deployed, so it has no bundle")?;
    let archive = tempfile::Builder::new().suffix(".tar.gz").tempfile()?;
    client.download_bundle(bundle_id, archive.path()).await?;
    let dir = bundle::extract(archive.path(), &out.join(&app.name))?;
    let access_type = access_type.unwrap_or(match app.visibility() {
        Some(Visibility::Public) => AccessType::External,
        _ => AccessType::Private,
    });
    let mut item = bundle::convert(&dir, app.name.clone(), access_type)?;
    if app.visibility() == Some(Visibility::Private) {
        item.warnings.push(
            "The application was private on shinyapps.io. Invite its authorized users to the Ricochet instance and share the item with them"
                .to_string(),
        );
    }
    Ok(item)
}

/// Convert a downloaded bundle archive, or an extracted bundle directory in place.
pub fn convert(
    source: &Path,
    out: Option<PathBuf>,
    name: Option<String>,
    access_type: AccessType,
    format: OutputFormat,
) -> Result<()> {
    let dir = if source.is_dir() {
        if out.is_some() {
            bail!("--out applies to a bundle archive; a directory is converted in place");
        }
        source.to_path_buf()
    } else {
        let stem = source
            .file_name()
            .and_then(|file| file.to_str())
            .map(|file| {
                file.trim_end_matches(".gz")
                    .trim_end_matches(".tar")
                    .trim_end_matches(".tgz")
            })
            .filter(|stem| !stem.is_empty())
            .context("Cannot derive a directory name from the bundle's file name. Pass --out")?;
        bundle::extract(source, &out.unwrap_or_else(|| PathBuf::from(stem)))?
    };
    let name = match name {
        Some(name) => name,
        None => std::path::absolute(&dir)?
            .file_name()
            .and_then(|file| file.to_str())
            .map(ToString::to_string)
            .context("Cannot derive an item name from the directory. Pass --name")?,
    };
    let item = bundle::convert(&dir, name, access_type)?;
    format.print(&item, || Ok(render(&item)))
}

fn render(item: &MigratedItem) -> String {
    let mut lines = vec![format!(
        "{} Migrated {} as {} ({}) into {}",
        "✓".green(),
        item.name.bold(),
        toml::Value::try_from(item.content_type)
            .ok()
            .and_then(|value| value.as_str().map(ToString::to_string))
            .unwrap_or_default(),
        item.entrypoint.display(),
        item.path.display()
    )];
    for warning in &item.warnings {
        lines.push(format!("  {} {warning}", "⚠".yellow()));
    }
    lines.push(format!(
        "  Deploy it with: {}",
        item.deploy_command().bright_cyan()
    ));
    lines.join("\n")
}
