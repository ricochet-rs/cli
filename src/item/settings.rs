use anyhow::{Context, Result};
use colored::Colorize;
use ricochet_core::{
    content::ContentItem,
    env_vars::EnvVarName,
    integrations::{AzureKeyVaultSecrets, Integrations, VaultSecrets},
};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, path::Path};

use crate::{OutputFormat, client::RicochetClient, config::Config, item::load_local, utils};

#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub field: String,
    pub from: String,
    pub to: String,
}

/// Render the change list as a human-readable diff (remote → local).
fn format_changes(id: &str, name: &str, changes: &[FieldChange]) -> String {
    let header = format!(
        "{} Local settings differ from {} ({})\n",
        "⚠".yellow().bold(),
        id.bright_cyan(),
        name
    );
    let width = changes.iter().map(|c| c.field.len()).max().unwrap_or(0);
    let rows: Vec<String> = changes
        .iter()
        .map(|c| {
            format!(
                "  {:<width$}  {} {} {}",
                c.field,
                c.from.dimmed(),
                "→".dimmed(),
                c.to,
                width = width
            )
        })
        .collect();
    format!("{header}\n{}", rows.join("\n"))
}

/// Fetch the remote item and diff it against the local one.
async fn diff_against_remote(
    client: &RicochetClient,
    id: &str,
    local: &ContentItem,
) -> Result<(Vec<FieldChange>, Value)> {
    let remote_toml = client.get_ricochet_toml(id).await?;
    let remote = ContentItem::from_toml(&remote_toml).context("parsing remote _ricochet.toml")?;
    compute_patch(&remote, local)
}

fn opt_str(o: &Option<String>) -> Value {
    match o {
        Some(s) => Value::String(s.clone()),
        None => Value::Null,
    }
}

fn opt_path(o: &Option<std::path::PathBuf>) -> Value {
    match o {
        Some(p) => Value::String(p.to_string_lossy().into_owned()),
        None => Value::Null,
    }
}

fn render(v: &Value) -> String {
    match v {
        Value::Null => "(unset)".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

struct PatchBuilder {
    changes: Vec<FieldChange>,
    patch: Map<String, Value>,
}

impl PatchBuilder {
    fn new() -> Self {
        Self {
            changes: Vec::new(),
            patch: Map::new(),
        }
    }

    /// Diff a single field within a group; always considered.
    fn field(&mut self, group: &str, name: &str, remote: Value, local: Value) {
        if remote != local {
            self.changes.push(FieldChange {
                field: format!("{group}.{name}"),
                from: render(&remote),
                to: render(&local),
            });
            self.patch
                .entry(group.to_string())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .expect("group entry is always an object")
                .insert(name.to_string(), local);
        }
    }

    /// Diff a single optional field; skipped entirely when unset locally so we
    /// never push a `null` the user did not ask for (the endpoint ignores nulls).
    fn field_opt(&mut self, group: &str, name: &str, remote: Value, local: Value) {
        if local.is_null() {
            return;
        }
        self.field(group, name, remote, local);
    }

    /// Diff a whole group value (used for `packages`).
    fn whole(&mut self, group: &str, remote: Value, local: Value) {
        if remote != local {
            self.changes.push(FieldChange {
                field: group.to_string(),
                from: "(changed)".to_string(),
                to: "(changed)".to_string(),
            });
            self.patch.insert(group.to_string(), local);
        }
    }

    fn finish(self) -> (Vec<FieldChange>, Value) {
        (self.changes, Value::Object(self.patch))
    }
}

/// Compute the patchable difference between the remote and local content items.
/// Returns a human-readable change list and the JSON body for the settings PATCH.
pub fn compute_patch(
    remote: &ContentItem,
    local: &ContentItem,
) -> Result<(Vec<FieldChange>, Value)> {
    let mut b = PatchBuilder::new();

    // content — required scalars are always compared
    b.field(
        "content",
        "name",
        Value::String(remote.content.name.clone()),
        Value::String(local.content.name.clone()),
    );
    b.field(
        "content",
        "entrypoint",
        Value::String(remote.content.entrypoint.to_string_lossy().into_owned()),
        Value::String(local.content.entrypoint.to_string_lossy().into_owned()),
    );
    b.field(
        "content",
        "access_type",
        serde_json::to_value(remote.content.access_type)?,
        serde_json::to_value(local.content.access_type)?,
    );
    b.field(
        "content",
        "content_type",
        serde_json::to_value(remote.content.content_type)?,
        serde_json::to_value(local.content.content_type)?,
    );

    // content — optional fields only when set locally
    if local.content.slug.is_some() {
        b.field(
            "content",
            "slug",
            opt_str(&remote.content.slug),
            opt_str(&local.content.slug),
        );
    }
    if local.content.summary.is_some() {
        b.field(
            "content",
            "summary",
            opt_str(&remote.content.summary),
            opt_str(&local.content.summary),
        );
    }
    if local.content.thumbnail.is_some() {
        b.field(
            "content",
            "thumbnail",
            opt_path(&remote.content.thumbnail),
            opt_path(&local.content.thumbnail),
        );
    }
    if local.content.tags.is_some() {
        b.field(
            "content",
            "tags",
            serde_json::to_value(&remote.content.tags)?,
            serde_json::to_value(&local.content.tags)?,
        );
    }
    if local.content.exec_env.is_some() {
        b.field(
            "content",
            "exec_env",
            opt_str(&remote.content.exec_env),
            opt_str(&local.content.exec_env),
        );
    }

    // serve — only when the local TOML declares a [serve] block
    if let Some(local_serve) = &local.serve {
        let remote_serve = remote.serve.clone().unwrap_or_default();
        b.field(
            "serve",
            "min_instances",
            json!(remote_serve.min_instances),
            json!(local_serve.min_instances),
        );
        b.field(
            "serve",
            "max_instances",
            json!(remote_serve.max_instances),
            json!(local_serve.max_instances),
        );
        b.field(
            "serve",
            "spawn_threshold",
            json!(remote_serve.spawn_threshold),
            json!(local_serve.spawn_threshold),
        );
        b.field(
            "serve",
            "max_connections",
            json!(remote_serve.max_connections),
            json!(local_serve.max_connections),
        );
        b.field_opt(
            "serve",
            "max_connection_age",
            json!(remote_serve.max_connection_age),
            json!(local_serve.max_connection_age),
        );
        b.field_opt(
            "serve",
            "inactive_timeout",
            json!(remote_serve.inactive_timeout),
            json!(local_serve.inactive_timeout),
        );
        b.field_opt(
            "serve",
            "connection_timeout",
            json!(remote_serve.connection_timeout),
            json!(local_serve.connection_timeout),
        );

        // deployment — maps to [serve.k8s]; only when declared locally
        if let Some(local_k8s) = &local_serve.k8s {
            let remote_k8s = remote_serve.k8s.clone().unwrap_or_default();
            b.field(
                "deployment",
                "strategy",
                serde_json::to_value(remote_k8s.strategy)?,
                serde_json::to_value(local_k8s.strategy)?,
            );
            b.field_opt(
                "deployment",
                "max_surge",
                opt_str(&remote_k8s.max_surge),
                opt_str(&local_k8s.max_surge),
            );
            b.field_opt(
                "deployment",
                "max_unavailable",
                opt_str(&remote_k8s.max_unavailable),
                opt_str(&local_k8s.max_unavailable),
            );
            b.field_opt(
                "deployment",
                "config",
                opt_str(&remote_k8s.config),
                opt_str(&local_k8s.config),
            );
        }
    }

    // resources — only when declared locally
    if let Some(local_res) = &local.resources {
        let remote_res = remote.resources.clone().unwrap_or_default();
        b.field_opt(
            "resources",
            "cpu_request",
            opt_str(&remote_res.cpu_request),
            opt_str(&local_res.cpu_request),
        );
        b.field_opt(
            "resources",
            "cpu_limit",
            opt_str(&remote_res.cpu_limit),
            opt_str(&local_res.cpu_limit),
        );
        b.field_opt(
            "resources",
            "memory_request",
            opt_str(&remote_res.memory_request),
            opt_str(&local_res.memory_request),
        );
        b.field_opt(
            "resources",
            "memory_limit",
            opt_str(&remote_res.memory_limit),
            opt_str(&local_res.memory_limit),
        );
    }

    // static — only when declared locally
    if let Some(local_static) = &local.static_ {
        let remote_static = remote.static_.clone().unwrap_or_default();
        b.field_opt(
            "static",
            "index",
            opt_str(&remote_static.index),
            opt_str(&local_static.index),
        );
        b.field_opt(
            "static",
            "output_dir",
            opt_str(&remote_static.output_dir),
            opt_str(&local_static.output_dir),
        );
    }

    // packages — only when declared locally; sent as a whole value
    if let Some(local_pkgs) = &local.repositories {
        b.whole(
            "packages",
            serde_json::to_value(&remote.repositories)?,
            serde_json::to_value(local_pkgs)?,
        );
    }

    // integrations — the server never removes a variable, so send only new or repointed ones
    if let Some(local_integrations) = &local.integrations {
        let mut remote_sources: HashMap<String, String> = HashMap::new();
        for r in remote.integrations.iter().flat_map(|i| &i.vault) {
            for s in &r.secrets {
                remote_sources.insert(
                    s.env_var.to_string(),
                    format!("{}: {}#{}", r.integration, s.path, s.key),
                );
            }
        }
        for r in remote.integrations.iter().flat_map(|i| &i.azure_key_vault) {
            for s in &r.secrets {
                remote_sources.insert(
                    s.env_var.to_string(),
                    format!("{}: {}", r.integration, s.name),
                );
            }
        }
        // Records the change and returns true when the variable is new or repointed.
        let mut is_changed = |env_var: &EnvVarName, to: String| {
            let from = remote_sources.get(&env_var.to_string());
            if from == Some(&to) {
                return false;
            }
            b.changes.push(FieldChange {
                field: format!("integrations.{env_var}"),
                from: from.cloned().unwrap_or_else(|| "(unset)".to_string()),
                to,
            });
            true
        };
        let mut changed = Integrations::default();
        for local_ref in &local_integrations.vault {
            let secrets: Vec<_> = local_ref
                .secrets
                .iter()
                .filter(|s| {
                    is_changed(
                        &s.env_var,
                        format!("{}: {}#{}", local_ref.integration, s.path, s.key),
                    )
                })
                .cloned()
                .collect();
            if !secrets.is_empty() {
                changed.vault.push(VaultSecrets {
                    integration: local_ref.integration.clone(),
                    secrets,
                });
            }
        }
        for local_ref in &local_integrations.azure_key_vault {
            let secrets: Vec<_> = local_ref
                .secrets
                .iter()
                .filter(|s| {
                    is_changed(&s.env_var, format!("{}: {}", local_ref.integration, s.name))
                })
                .cloned()
                .collect();
            if !secrets.is_empty() {
                changed.azure_key_vault.push(AzureKeyVaultSecrets {
                    integration: local_ref.integration.clone(),
                    secrets,
                });
            }
        }
        if !changed.is_empty() {
            b.patch
                .insert("integrations".to_string(), serde_json::to_value(changed)?);
        }
    }

    Ok(b.finish())
}

/// Show the diff between the local `_ricochet.toml` and the deployed item.
pub async fn preview(
    config: &Config,
    server_ref: Option<&str>,
    path: Option<&Path>,
    format: OutputFormat,
) -> Result<()> {
    let (id, local) = load_local(path)?;
    let server_config = config.resolve_server(server_ref)?;
    let client = RicochetClient::new(&server_config)?;
    client.preflight_key_check().await?;

    let (changes, patch) = diff_against_remote(&client, &id, &local).await?;

    format.print(&patch, || {
        if changes.is_empty() {
            return Ok(format!(
                "{} Settings already up to date",
                "✓".green().bold()
            ));
        }
        Ok(format!(
            "{}\n\nRun {} to apply these changes.",
            format_changes(&id, &local.content.name, &changes),
            "settings update".bright_cyan()
        ))
    })
}

/// Apply the local `_ricochet.toml` settings to the deployed item.
pub async fn update(
    config: &Config,
    server_ref: Option<&str>,
    path: Option<&Path>,
    force: bool,
    format: OutputFormat,
) -> Result<()> {
    let (id, local) = load_local(path)?;
    let server_config = config.resolve_server(server_ref)?;
    let client = RicochetClient::new(&server_config)?;
    client.preflight_key_check().await?;

    let (changes, patch) = diff_against_remote(&client, &id, &local).await?;

    if changes.is_empty() {
        return format.print(&patch, || {
            Ok(format!(
                "{} Settings already up to date",
                "✓".green().bold()
            ))
        });
    }

    eprintln!("{}", format_changes(&id, &local.content.name, &changes));
    eprintln!();

    if !force && !utils::confirm("Apply these changes?")? {
        eprintln!("{}", "Update cancelled".yellow());
        return Ok(());
    }

    client
        .update_settings(&id, &patch)
        .await
        .context("sending settings update")?;

    format.print(&patch, || {
        Ok(format!(
            "{} Settings updated for {}",
            "✓".green().bold(),
            id.bright_cyan()
        ))
    })
}

/// What a redeploy does with the settings in its `_ricochet.toml`, which the server ignores on upload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingsSync {
    /// Report settings that differ from the deployed item, leaving it unchanged.
    Warn,
    /// Apply settings that differ from the deployed item.
    Apply,
}

impl SettingsSync {
    /// Compare the redeployed item `id` against `local`, then warn about or apply the differences.
    pub async fn run(self, client: &RicochetClient, id: &str, local: &ContentItem) -> Result<()> {
        let diffed = diff_against_remote(client, id, local).await;
        let (changes, patch) = match (self, diffed) {
            (_, Ok(diff)) => diff,
            (Self::Warn, Err(e)) => {
                tracing::debug!(error = %e, "could not compare local settings with the server");
                return Ok(());
            }
            (Self::Apply, Err(e)) => {
                return Err(e.context("Deployed, but could not read the item's settings"));
            }
        };
        if changes.is_empty() {
            return Ok(());
        }

        let listed = format_changes(id, &local.content.name, &changes);
        match self {
            Self::Warn => {
                let kind = if local.content.content_type.is_task() {
                    "task"
                } else {
                    "app"
                };
                eprintln!(
                    "\n{listed}\n\n  A redeploy does not apply these. Run {} or {} to apply them.",
                    "ricochet deploy --update-settings".bright_cyan(),
                    format!("ricochet {kind} settings update").bright_cyan()
                );
            }
            Self::Apply => {
                client
                    .update_settings(id, &patch)
                    .await
                    .context("Deployed, but could not apply the settings")?;
                eprintln!("\n{listed}\n\n{} Settings updated", "✓".green().bold());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"
[content]
id = "01KE52BY41EQ7NE89K7Z5MMZ84"
name = "example-app"
entrypoint = "app.R"
access_type = "private"
content_type = "shiny"

[language]
name = "r"
packages = "renv.lock"

[serve]
min_instances = 0
max_instances = 5
spawn_threshold = 80
max_connections = 10
"#;

    const BASE_NO_SERVE: &str = r#"
[content]
id = "01KE52BY41EQ7NE89K7Z5MMZ84"
name = "example-app"
entrypoint = "app.R"
access_type = "private"
content_type = "shiny"

[language]
name = "r"
packages = "renv.lock"
"#;

    fn parse(toml: &str) -> ContentItem {
        ContentItem::from_toml(toml).unwrap()
    }

    #[test]
    fn no_changes_when_identical() {
        let item = parse(BASE);
        let (changes, patch) = compute_patch(&item, &item).unwrap();
        assert!(changes.is_empty());
        assert_eq!(patch, json!({}));
    }

    #[test]
    fn detects_serve_change() {
        let remote = parse(BASE);
        let local = parse(&BASE.replace("min_instances = 0", "min_instances = 2"));
        let (changes, patch) = compute_patch(&remote, &local).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].field, "serve.min_instances");
        assert_eq!(patch, json!({"serve": {"min_instances": 2}}));
    }

    #[test]
    fn detects_access_type_change() {
        let remote = parse(BASE);
        let local = parse(&BASE.replace("access_type = \"private\"", "access_type = \"external\""));
        let (_changes, patch) = compute_patch(&remote, &local).unwrap();
        assert_eq!(patch, json!({"content": {"access_type": "external"}}));
    }

    #[test]
    fn absent_local_serve_is_not_reset() {
        let remote = parse(BASE);
        let local = parse(BASE_NO_SERVE);
        let (changes, patch) = compute_patch(&remote, &local).unwrap();
        assert!(patch.get("serve").is_none());
        assert!(!changes.iter().any(|c| c.field.starts_with("serve")));
    }

    #[test]
    fn detects_changes_across_sections() {
        let remote = parse(BASE);
        let modified = BASE
            .replace("access_type = \"private\"", "access_type = \"external\"")
            .replace("min_instances = 0", "min_instances = 3");
        let local = parse(&modified);
        let (changes, patch) = compute_patch(&remote, &local).unwrap();
        assert_eq!(
            patch,
            json!({
                "content": {"access_type": "external"},
                "serve": {"min_instances": 3}
            })
        );
        assert_eq!(changes.len(), 2);
    }

    const VAULT: &str = r#"
[[integrations.vault]]
integration = "My Vault"
secrets = [
  { path = "myapp/db", key = "password", env_var = "DB_PASSWORD" },
  { path = "myapp/api", key = "token", env_var = "API_TOKEN" },
]

[[integrations.azure_key_vault]]
integration = "My Key Vault"
secrets = [{ name = "smtp-password", env_var = "SMTP_PASSWORD" }]
"#;

    #[test]
    fn sends_only_new_or_repointed_integration_secrets() {
        let remote = parse(&format!("{BASE}{VAULT}"));
        let local = parse(&format!(
            "{BASE}{}",
            r#"
[[integrations.vault]]
integration = "My Vault"
secrets = [
  { path = "myapp/db", key = "password", env_var = "DB_PASSWORD" },
  { path = "myapp/api-v2", key = "token", env_var = "API_TOKEN" },
  { path = "myapp/mail", key = "user", env_var = "SMTP_USER" },
]

[[integrations.azure_key_vault]]
integration = "My Key Vault"
secrets = [
  { name = "smtp-password-v2", env_var = "SMTP_PASSWORD" },
  { name = "signing-key", env_var = "SIGNING_KEY" },
]
"#
        ));
        let (changes, patch) = compute_patch(&remote, &local).unwrap();
        assert_eq!(
            patch,
            json!({"integrations": {
                "vault": [{
                    "integration": "My Vault",
                    "secrets": [
                        {"path": "myapp/api-v2", "key": "token", "env_var": "API_TOKEN"},
                        {"path": "myapp/mail", "key": "user", "env_var": "SMTP_USER"},
                    ],
                }],
                "azure_key_vault": [{
                    "integration": "My Key Vault",
                    "secrets": [
                        {"name": "smtp-password-v2", "env_var": "SMTP_PASSWORD"},
                        {"name": "signing-key", "env_var": "SIGNING_KEY"},
                    ],
                }],
            }})
        );
        let fields: Vec<&str> = changes.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(
            fields,
            [
                "integrations.API_TOKEN",
                "integrations.SMTP_USER",
                "integrations.SMTP_PASSWORD",
                "integrations.SIGNING_KEY",
            ]
        );
        assert_eq!(changes[0].from, "My Vault: myapp/api#token");
        assert_eq!(changes[1].from, "(unset)");
        assert_eq!(changes[2].from, "My Key Vault: smtp-password");
        assert_eq!(changes[2].to, "My Key Vault: smtp-password-v2");
    }

    #[test]
    fn omits_an_integration_kind_with_no_changes() {
        let remote = parse(&format!("{BASE}{VAULT}"));
        let (changes, patch) = compute_patch(&remote, &remote).unwrap();
        assert!(changes.is_empty());
        assert_eq!(patch, json!({}));
    }

    #[test]
    fn integration_secrets_missing_locally_are_not_sent() {
        let remote = parse(&format!("{BASE}{VAULT}"));
        let (changes, patch) = compute_patch(&remote, &parse(BASE)).unwrap();
        assert!(changes.is_empty());
        assert_eq!(patch, json!({}));
    }

    #[test]
    fn format_changes_pads_the_field_column() {
        colored::control::set_override(false);
        let changes = vec![
            FieldChange {
                field: "access_type".to_string(),
                from: "private".to_string(),
                to: "external".to_string(),
            },
            FieldChange {
                field: "serve.min_instances".to_string(),
                from: "0".to_string(),
                to: "3".to_string(),
            },
        ];
        let rendered = format_changes("01KE52BY41EQ7NE89K7Z5MMZ84", "example-app", &changes);
        let expected = [
            "⚠ Local settings differ from 01KE52BY41EQ7NE89K7Z5MMZ84 (example-app)",
            "",
            "  access_type          private → external",
            "  serve.min_instances  0 → 3",
        ]
        .join("\n");
        assert_eq!(rendered, expected);
        colored::control::unset_override();
    }
}
