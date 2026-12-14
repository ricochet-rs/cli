//! Convert Posit Connect or shinyapps.io bundle to ricochet format
//!
//! This module converts the `manifest.json` from a Posit bundle into the correct structure for ricochet.

use crate::{commands::detect::find_files_by_extension, env_vars::parse_dotenv};
use anyhow::{Context, Result, bail};
use colored::Colorize;
use ricochet_core::{
    content::{AccessType, Content, ContentItem, ContentType},
    language::{Language, LanguageConfig, Package},
    settings::ServeSettings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

/// Paths ricochet leaves out of the deployment: Posit deployment records, packrat and `.Renviron`.
const EXCLUDED_FROM_BUNDLE: [&str; 4] = [
    "packrat/**",
    "rsconnect/**",
    "rsconnect-python/**",
    ".Renviron",
];

const DEFAULT_CRAN: &str = "https://cloud.r-project.org";

#[derive(Debug, Deserialize)]
struct Manifest {
    /// The R version.
    platform: Option<String>,
    metadata: Metadata,
    #[serde(default)]
    packages: BTreeMap<String, ManifestPackage>,
    python: Option<ManifestPython>,
    quarto: Option<ManifestQuarto>,
}

#[derive(Debug, Deserialize)]
struct Metadata {
    appmode: String,
    primary_rmd: Option<PathBuf>,
    entrypoint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ManifestPackage {
    #[serde(rename = "Source")]
    source: Option<String>,
    #[serde(rename = "Repository")]
    repository: Option<String>,
    description: PackageDescription,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PackageDescription {
    package: String,
    version: String,
    remote_type: Option<String>,
    remote_host: Option<String>,
    remote_username: Option<String>,
    remote_repo: Option<String>,
    remote_ref: Option<String>,
    remote_sha: Option<String>,
    remote_url: Option<String>,
    remote_subdir: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ManifestPython {
    version: String,
    package_manager: Option<PythonPackageManager>,
}

#[derive(Debug, Deserialize)]
struct PythonPackageManager {
    package_file: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct ManifestQuarto {
    #[serde(default)]
    engines: Vec<String>,
}

/// A minimal `renv.lock`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct RenvLock {
    r: RenvR,
    packages: BTreeMap<String, RenvPackage>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct RenvR {
    version: String,
    repositories: Vec<RenvRepository>,
}

#[derive(Debug, Serialize, PartialEq)]
struct RenvRepository {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "URL")]
    url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct RenvPackage {
    package: String,
    version: String,
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_subdir: Option<String>,
}

/// The source of an R package.
enum PackageOrigin {
    Repository {
        name: String,
        url: Option<String>,
    },
    Bioconductor,
    Remote(String),
    /// A local file or an unrecognized source.
    Unknown(String),
}

impl From<&ManifestPackage> for PackageOrigin {
    fn from(package: &ManifestPackage) -> Self {
        let source = package.source.clone().unwrap_or_default();
        // Same check as renv's `renv_record_cranlike()`, plus `local`.
        if let Some(remote_type) = package.description.remote_type.as_deref() {
            let renv_source = match remote_type.to_lowercase().as_str() {
                "cran" | "repository" | "standard" | "local" => None,
                "bioc" | "bioconductor" => return PackageOrigin::Bioconductor,
                "github" => Some("GitHub".to_string()),
                "gitlab" => Some("GitLab".to_string()),
                "bitbucket" => Some("Bitbucket".to_string()),
                "git2r" | "xgit" => Some("Git".to_string()),
                "url" => Some("URL".to_string()),
                _ => Some(remote_type.to_string()),
            };
            if let Some(renv_source) = renv_source {
                return PackageOrigin::Remote(renv_source);
            }
        }
        match source.to_lowercase().as_str() {
            lower if lower.starts_with("bioc") => PackageOrigin::Bioconductor,
            "" | "unknown" | "local" => PackageOrigin::Unknown(source),
            _ if package.repository.is_none() && !source.eq_ignore_ascii_case("cran") => {
                PackageOrigin::Unknown(source)
            }
            _ => PackageOrigin::Repository {
                name: source,
                url: package.repository.clone(),
            },
        }
    }
}

impl Manifest {
    fn read(dir: &Path) -> Result<Self> {
        let path = dir.join("manifest.json");
        let contents = std::fs::read(&path)
            .with_context(|| format!("No manifest.json in {}", dir.display()))?;
        serde_json::from_slice(&contents)
            .with_context(|| format!("Failed to parse {}", path.display()))
    }

    /// The entrypoint relative to `dir`
    fn entrypoint(&self, dir: &Path, content_type: ContentType) -> Result<PathBuf> {
        let entrypoint = self
            .metadata
            .primary_rmd
            .clone()
            .or_else(|| self.metadata.entrypoint.as_deref().map(PathBuf::from));
        let entrypoint = match content_type {
            ContentType::Shiny => {
                if dir.join("app.R").exists() {
                    PathBuf::from("app.R")
                } else if dir.join("ui.R").exists() && dir.join("server.R").exists() {
                    PathBuf::from(".")
                } else {
                    bail!("The bundle has neither app.R nor ui.R and server.R");
                }
            }
            ContentType::Plumber => entrypoint
                .into_iter()
                .chain(["plumber.R", "entrypoint.R"].map(PathBuf::from))
                .find(|file| dir.join(file).exists())
                .context("The bundle contains no entrypoint.")?,
            ContentType::RmdShiny | ContentType::Rmd => match entrypoint {
                Some(file) => file,
                None => guess_entrypoint(dir, "Rmd")?,
            },
            ContentType::QuartoRShiny | ContentType::QuartoR | ContentType::QuartoPy => {
                match entrypoint {
                    Some(file) => file,
                    None => guess_entrypoint(dir, "qmd")?,
                }
            }
            ContentType::Jupyter => match entrypoint {
                Some(file) => file,
                None => guess_entrypoint(dir, "ipynb")?,
            },
            ContentType::ShinyPy
            | ContentType::PythonService
            | ContentType::FastApi
            | ContentType::Flask
            | ContentType::Dash
            | ContentType::Streamlit => {
                // Accept a Python entrypoint written as `app.py`, `app` or `app:app`.
                let entrypoint = self.metadata.entrypoint.as_deref().unwrap_or("app");
                if entrypoint.ends_with(".py") {
                    PathBuf::from(entrypoint)
                } else {
                    let module = entrypoint.split(':').next().unwrap_or(entrypoint);
                    PathBuf::from(format!("{}.py", module.replace('.', "/")))
                }
            }
            other => bail!("ricochet cannot migrate `{}` content", other.as_str()),
        };
        if !dir.join(&entrypoint).exists() {
            bail!(
                "The entrypoint {} is not in the bundle",
                entrypoint.display()
            );
        }
        Ok(entrypoint)
    }

    fn as_renv_lock(&self) -> Result<(RenvLock, Vec<String>)> {
        let version = self
            .platform
            .clone()
            .context("manifest.json does not record the R version")?;
        let mut warnings = Vec::new();
        let mut repositories = Vec::new();
        let mut packages = BTreeMap::new();
        for (name, package) in &self.packages {
            let description = &package.description;
            let mut locked = RenvPackage {
                package: description.package.clone(),
                version: description.version.clone(),
                source: String::new(),
                repository: None,
                remote_type: None,
                remote_host: None,
                remote_username: None,
                remote_repo: None,
                remote_ref: None,
                remote_sha: None,
                remote_url: None,
                remote_subdir: None,
            };
            match PackageOrigin::from(package) {
                PackageOrigin::Repository {
                    name: repository,
                    url,
                } => {
                    let url = url.unwrap_or_else(|| DEFAULT_CRAN.to_string());
                    let entry = RenvRepository {
                        name: repository.clone(),
                        url: url.trim_end_matches('/').to_string(),
                    };
                    if !repositories
                        .iter()
                        .any(|known: &RenvRepository| known.name == entry.name)
                    {
                        repositories.push(entry);
                    }
                    locked.source = "Repository".to_string();
                    locked.repository = Some(repository);
                }
                PackageOrigin::Bioconductor => locked.source = "Bioconductor".to_string(),
                PackageOrigin::Remote(source) => {
                    locked.source = source;
                    locked.remote_type = description.remote_type.clone();
                    locked.remote_host = description.remote_host.clone();
                    locked.remote_username = description.remote_username.clone();
                    locked.remote_repo = description.remote_repo.clone();
                    locked.remote_ref = description.remote_ref.clone();
                    locked.remote_sha = description.remote_sha.clone();
                    locked.remote_url = description.remote_url.clone();
                    locked.remote_subdir = description.remote_subdir.clone();
                }
                PackageOrigin::Unknown(source) => {
                    warnings.push(format!(
                        "ricochet locked {name} {} (source `{source}`) to CRAN.",
                        description.version
                    ));
                    locked.source = "Repository".to_string();
                    locked.repository = Some("CRAN".to_string());
                }
            }
            packages.insert(name.clone(), locked);
        }
        let cran = RenvRepository {
            name: "CRAN".to_string(),
            url: DEFAULT_CRAN.to_string(),
        };
        if !repositories.iter().any(|known| known.name == cran.name) {
            repositories.push(cran);
        }
        let lock = RenvLock {
            r: RenvR {
                version,
                repositories,
            },
            packages,
        };
        Ok((lock, warnings))
    }
}

impl TryFrom<&Manifest> for ContentType {
    type Error = anyhow::Error;

    fn try_from(manifest: &Manifest) -> Result<Self> {
        let has_knitr = manifest
            .quarto
            .as_ref()
            .is_none_or(|quarto| quarto.engines.iter().any(|engine| engine == "knitr"));
        Ok(match manifest.metadata.appmode.as_str() {
            "shiny" => ContentType::Shiny,
            "rmd-shiny" => ContentType::RmdShiny,
            "rmd-static" => ContentType::Rmd,
            "quarto-shiny" if has_knitr => ContentType::QuartoRShiny,
            "quarto-static" if has_knitr => ContentType::QuartoR,
            "quarto-static" => ContentType::QuartoPy,
            "api" => ContentType::Plumber,
            "python-shiny" => ContentType::ShinyPy,
            "python-api" => ContentType::PythonService,
            "python-fastapi" => ContentType::FastApi,
            "python-dash" => ContentType::Dash,
            "python-streamlit" => ContentType::Streamlit,
            "jupyter-static" => ContentType::Jupyter,
            other => {
                bail!("Ricochet cannot serve `{other}` content, so this bundle cannot be migrated")
            }
        })
    }
}

/// Use the only file in `dir` with `extension` as the entrypoint.
fn guess_entrypoint(dir: &Path, extension: &str) -> Result<PathBuf> {
    let mut files = find_files_by_extension(extension, dir)?;
    match files.len() {
        0 => bail!("The bundle has no .{extension} file"),
        1 => Ok(files.remove(0)),
        count => bail!("The bundle has {count} .{extension} files and no entrypoint"),
    }
}

#[derive(Debug, Serialize)]
pub struct MigratedItem {
    pub name: String,
    pub path: PathBuf,
    pub content_type: ContentType,
    pub entrypoint: PathBuf,
    pub access_type: AccessType,
    /// Names from `.Renviron`, for `ricochet deploy -e`.
    pub env_vars: Vec<String>,
    pub warnings: Vec<String>,
}

impl MigratedItem {
    pub fn deploy_command(&self) -> String {
        let mut command = format!(
            "ricochet deploy {}",
            shell_quote(&self.path.display().to_string())
        );
        for name in &self.env_vars {
            command.push_str(&format!(" -e {}", shell_quote(name)));
        }
        command
    }

    pub fn format_summary(&self) -> String {
        let content_type = toml::Value::try_from(self.content_type)
            .ok()
            .and_then(|value| value.as_str().map(ToString::to_string))
            .unwrap_or_default();
        let mut lines = vec![format!(
            "{} Migrated {} as {content_type} at {}",
            "✓".green(),
            self.name.bold(),
            self.path.display()
        )];
        for warning in &self.warnings {
            lines.push(format!("  {} {warning}", "⚠".yellow()));
        }
        lines.push(format!(
            "  Deploy it with: {}",
            self.deploy_command().bright_cyan()
        ));
        lines.join("\n")
    }
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// Write the `_ricochet.toml` and lockfile for the extracted bundle in `dir`.
pub fn convert(dir: &Path, name: String, access_type: AccessType) -> Result<MigratedItem> {
    let toml_path = dir.join("_ricochet.toml");
    if toml_path.exists() {
        bail!(
            "{} already exists, so this directory was already migrated",
            toml_path.display()
        );
    }
    let manifest = Manifest::read(dir)?;
    let content_type = ContentType::try_from(&manifest)?;
    let entrypoint = manifest.entrypoint(dir, content_type)?;
    let language = Language::from(&content_type);

    let mut warnings = match language {
        Language::R if dir.join("renv.lock").exists() => Vec::new(),
        Language::R => {
            let (lock, warnings) = manifest.as_renv_lock()?;
            std::fs::write(dir.join("renv.lock"), serde_json::to_vec_pretty(&lock)?)?;
            warnings
        }
        Language::Python => {
            let python = manifest
                .python
                .as_ref()
                .context("manifest.json does not record the Python version")?;
            let minor = python
                .version
                .split('.')
                .take(2)
                .collect::<Vec<_>>()
                .join(".");
            std::fs::write(dir.join(".python-version"), format!("{minor}\n"))?;
            if !(dir.join("uv.lock").exists() && dir.join("pyproject.toml").exists()) {
                // Lock the requirements with uv, because ricochet restores Python packages from `uv.lock`.
                let requirements = python
                    .package_manager
                    .as_ref()
                    .and_then(|manager| manager.package_file.clone())
                    .unwrap_or_else(|| PathBuf::from("requirements.txt"));
                if !dir.join(&requirements).exists() {
                    bail!("The bundle has no {}", requirements.display());
                }
                let requirements = requirements.display().to_string();
                // Lowercase and dash-separate the name for `uv init --name`.
                let project = name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() {
                            c.to_ascii_lowercase()
                        } else {
                            '-'
                        }
                    })
                    .collect::<String>()
                    .trim_matches('-')
                    .to_string();
                let project = if project.is_empty() {
                    "app".to_string()
                } else {
                    project
                };
                let mut steps = Vec::new();
                if !dir.join("pyproject.toml").exists() {
                    steps.push(vec![
                        "init",
                        "--bare",
                        "--no-workspace",
                        "--name",
                        &project,
                        "--python",
                        &minor,
                    ]);
                }
                steps.push(vec!["add", "--no-sync", "-r", &requirements]);
                for args in steps {
                    // Keep stdout clean for `-F json`.
                    let status = Command::new("uv")
                        .args(&args)
                        .current_dir(dir)
                        .stdout(std::io::stderr())
                        .status();
                    match status {
                        Ok(status) if status.success() => {}
                        Ok(_) => bail!(
                            "`uv {}` failed in {}. Fix the requirements and run it again there.",
                            args.join(" "),
                            dir.display()
                        ),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
                            "Locking a Python bundle needs uv (https://docs.astral.sh/uv/). Install it and run the migration again."
                        ),
                        Err(e) => return Err(e).context("Failed to run uv"),
                    }
                }
            }
            Vec::new()
        }
        Language::Julia => bail!("Julia is not supported by Posit"),
    };
    if content_type == ContentType::PythonService && !starts_own_server(&dir.join(&entrypoint)) {
        warnings.push(format!(
            "{} never reads PORT, so it likely relies on Posit's WSGI server. Start a server on PORT in it, or the app exits after deployment.",
            entrypoint.display()
        ));
    }

    // List the names in `.Renviron`, so the user can pass each one to `ricochet deploy -e`.
    let renviron = dir.join(".Renviron");
    let mut env_vars = if renviron.exists() {
        let contents = std::fs::read_to_string(&renviron)
            .with_context(|| format!("Failed to read {}", renviron.display()))?;
        parse_dotenv(&contents).into_keys().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    env_vars.sort();
    let item = ContentItem {
        content: Content {
            id: None,
            name: name.clone(),
            slug: None,
            entrypoint: entrypoint.clone(),
            access_type,
            content_type,
            summary: None,
            thumbnail: None,
            tags: None,
            include: None,
            exclude: Some(
                EXCLUDED_FROM_BUNDLE
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            ),
            exec_env: None,
        },
        language: LanguageConfig {
            packages: Package::from(&language),
            name: language,
        },
        env_vars: None,
        schedule: None,
        serve: content_type.is_app().then(ServeSettings::default),
        static_: None,
        resources: None,
        repositories: None,
        retention: None,
        integrations: None,
    };
    // Join `dir` to the entrypoint before validating a Shiny directory.
    let mut located = item.clone();
    located.content.entrypoint = dir.join(&entrypoint);
    located.validate_config()?;
    std::fs::write(&toml_path, toml::to_string_pretty(&item)?)?;

    Ok(MigratedItem {
        name,
        path: dir.to_path_buf(),
        content_type,
        entrypoint,
        access_type,
        env_vars,
        warnings,
    })
}

/// Whether a Python API's entrypoint serves on its own, judged by whether it reads `PORT`.
fn starts_own_server(entrypoint: &Path) -> bool {
    std::fs::read_to_string(entrypoint).is_ok_and(|source| source.contains("PORT"))
}

/// Unpack a bundle archive and convert it into `dest`, which must not exist or be empty.
///
/// Convert in a staging directory beside `dest`, so you can rerun the command after a failure.
pub fn convert_archive(
    archive: &Path,
    dest: &Path,
    name: String,
    access_type: AccessType,
) -> Result<MigratedItem> {
    if dest.exists() && std::fs::read_dir(dest)?.next().is_some() {
        bail!("{} already exists and is not empty", dest.display());
    }
    let parent = match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".ricochet-migrate-")
        .tempdir_in(parent)?;
    let file = std::fs::File::open(archive)
        .with_context(|| format!("Failed to open {}", archive.display()))?;
    tar::Archive::new(flate2::read::GzDecoder::new(file))
        .unpack(staging.path())
        .with_context(|| format!("Failed to unpack {}", archive.display()))?;
    let root = bundle_root(staging.path())?;
    let mut item = convert(&root, name, access_type)?;
    if dest.exists() {
        std::fs::remove_dir(dest)?;
    }
    std::fs::rename(&root, dest)
        .with_context(|| format!("Failed to move the migrated bundle to {}", dest.display()))?;
    item.path = dest.to_path_buf();
    Ok(item)
}

/// Find `manifest.json` in `dir` or in its only subdirectory.
fn bundle_root(dir: &Path) -> Result<PathBuf> {
    if dir.join("manifest.json").exists() {
        return Ok(dir.to_path_buf());
    }
    let entries = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    match entries.as_slice() {
        [only] if only.join("manifest.json").exists() => Ok(only.clone()),
        _ => bail!("No manifest.json in {}", dir.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, file: &str, contents: &str) {
        let path = dir.join(file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, contents).expect("write file");
    }

    const SHINY_MANIFEST: &str = r#"{
      "version": 1,
      "platform": "4.3.2",
      "metadata": {"appmode": "shiny", "primary_rmd": null, "entrypoint": null},
      "packages": {
        "shiny": {
          "Source": "CRAN",
          "Repository": "https://cran.rstudio.com/",
          "description": {"Package": "shiny", "Version": "1.8.0"}
        },
        "BiocGenerics": {
          "Source": "Bioconductor",
          "Repository": null,
          "description": {"Package": "BiocGenerics", "Version": "0.48.1"}
        },
        "gh.pkg": {
          "Source": "github",
          "Repository": null,
          "description": {
            "Package": "gh.pkg", "Version": "0.1.0", "RemoteType": "github",
            "RemoteHost": "api.github.com", "RemoteUsername": "acme", "RemoteRepo": "gh.pkg",
            "RemoteRef": "main", "RemoteSha": "abc123"
          }
        },
        "cb.pkg": {
          "Source": "unknown",
          "Repository": null,
          "description": {
            "Package": "cb.pkg", "Version": "0.2.0", "RemoteType": "xgit",
            "RemoteUrl": "https://codeberg.org/acme/cb.pkg.git", "RemoteSha": "def456"
          }
        },
        "mine": {
          "Source": "unknown",
          "Repository": null,
          "description": {"Package": "mine", "Version": "0.0.1"}
        }
      },
      "files": {"app.R": {"checksum": "x"}}
    }"#;

    #[test]
    fn converts_a_shiny_bundle_into_a_deployable_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "manifest.json", SHINY_MANIFEST);
        write(dir.path(), "app.R", "shiny::shinyApp(NULL, NULL)");
        write(
            dir.path(),
            ".Renviron",
            "# secrets\nDB_URL=postgres://x\n\nexport API_KEY=abc\n$(id)=x\n",
        );

        let item = convert(dir.path(), "sales".into(), AccessType::Private).expect("convert");
        assert_eq!(item.content_type, ContentType::Shiny);
        assert_eq!(item.entrypoint, PathBuf::from("app.R"));
        assert_eq!(item.env_vars, vec!["API_KEY", "DB_URL"]);
        assert_eq!(item.warnings.len(), 1);
        assert!(item.warnings[0].contains("mine"));

        let toml = std::fs::read_to_string(dir.path().join("_ricochet.toml")).expect("toml");
        let parsed: ContentItem = toml::from_str(&toml).expect("parse toml");
        assert_eq!(parsed.content.content_type, ContentType::Shiny);
        assert!(parsed.content.id.is_none());
        assert!(
            parsed
                .content
                .exclude
                .is_some_and(|exclude| exclude.contains(&".Renviron".to_string()))
        );

        let lock: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("renv.lock")).expect("lock"))
                .expect("parse lock");
        assert_eq!(lock["R"]["Version"], "4.3.2");
        assert_eq!(
            lock["R"]["Repositories"],
            serde_json::json!([{"Name": "CRAN", "URL": "https://cran.rstudio.com"}])
        );
        assert_eq!(lock["Packages"]["shiny"]["Source"], "Repository");
        assert_eq!(lock["Packages"]["shiny"]["Repository"], "CRAN");
        assert_eq!(lock["Packages"]["BiocGenerics"]["Source"], "Bioconductor");
        assert_eq!(lock["Packages"]["gh.pkg"]["Source"], "GitHub");
        assert_eq!(lock["Packages"]["gh.pkg"]["RemoteSha"], "abc123");
        assert_eq!(lock["Packages"]["cb.pkg"]["Source"], "Git");
        assert_eq!(
            lock["Packages"]["cb.pkg"]["RemoteUrl"],
            "https://codeberg.org/acme/cb.pkg.git"
        );
        assert_eq!(lock["Packages"]["mine"]["Repository"], "CRAN");
    }

    #[test]
    fn keeps_a_bundled_renv_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "manifest.json", SHINY_MANIFEST);
        write(dir.path(), "app.R", "");
        write(dir.path(), "renv.lock", "original");

        convert(dir.path(), "sales".into(), AccessType::Private).expect("convert");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("renv.lock")).expect("lock"),
            "original"
        );
    }

    #[test]
    fn uses_a_ui_and_server_directory_as_the_shiny_entrypoint() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "manifest.json", SHINY_MANIFEST);
        write(dir.path(), "ui.R", "");
        write(dir.path(), "server.R", "");

        let item = convert(dir.path(), "sales".into(), AccessType::External).expect("convert");
        assert_eq!(item.entrypoint, PathBuf::from("."));
    }

    #[test]
    fn reads_the_primary_document_of_an_rmd_shiny_bundle() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "manifest.json",
            r#"{"platform": "4.4.0", "metadata": {"appmode": "rmd-shiny", "primary_rmd": "report.Rmd"}, "packages": {}}"#,
        );
        write(dir.path(), "report.Rmd", "");
        write(dir.path(), "other.Rmd", "");

        let item = convert(dir.path(), "report".into(), AccessType::Private).expect("convert");
        assert_eq!(item.content_type, ContentType::RmdShiny);
        assert_eq!(item.entrypoint, PathBuf::from("report.Rmd"));
    }

    #[test]
    fn prefers_the_plumber_entrypoint_the_manifest_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "manifest.json",
            r#"{"platform": "4.4.0", "metadata": {"appmode": "api", "entrypoint": "service.R"}, "packages": {}}"#,
        );
        write(dir.path(), "service.R", "");
        write(dir.path(), "plumber.R", "");

        let item = convert(dir.path(), "api".into(), AccessType::Private).expect("convert");
        assert_eq!(item.content_type, ContentType::Plumber);
        assert_eq!(item.entrypoint, PathBuf::from("service.R"));
    }

    fn archive(dir: &Path, files: &[(&str, &str)]) -> PathBuf {
        let path = dir.join("bundle.tar.gz");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            std::fs::File::create(&path).expect("create archive"),
            flate2::Compression::default(),
        ));
        for (name, contents) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, contents.as_bytes())
                .expect("append");
        }
        builder
            .into_inner()
            .expect("finish tar")
            .finish()
            .expect("finish gzip");
        path
    }

    #[test]
    fn a_failed_archive_conversion_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let static_bundle = archive(
            dir.path(),
            &[("manifest.json", r#"{"metadata": {"appmode": "static"}}"#)],
        );
        let dest = dir.path().join("out").join("site");

        convert_archive(&static_bundle, &dest, "site".into(), AccessType::Private)
            .expect_err("static");
        assert!(!dest.exists());
        let leftovers = std::fs::read_dir(dir.path().join("out"))
            .expect("out")
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn converts_an_archive_into_place_after_a_failed_attempt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bundle = archive(
            dir.path(),
            &[("manifest.json", SHINY_MANIFEST), ("app.R", "")],
        );
        let dest = dir.path().join("sales");
        std::fs::create_dir(&dest).expect("empty dest");

        let item =
            convert_archive(&bundle, &dest, "sales".into(), AccessType::Private).expect("convert");
        assert_eq!(item.path, dest);
        assert!(dest.join("_ricochet.toml").exists());
        assert!(dest.join("renv.lock").exists());
    }

    #[test]
    fn refuses_static_html() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "manifest.json",
            r#"{"metadata": {"appmode": "static"}}"#,
        );

        let error = convert(dir.path(), "site".into(), AccessType::Private).expect_err("static");
        assert!(error.to_string().contains("`static`"));
    }

    #[test]
    fn refuses_a_directory_that_was_already_migrated() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "manifest.json", SHINY_MANIFEST);
        write(dir.path(), "app.R", "");
        write(dir.path(), "_ricochet.toml", "");

        let error = convert(dir.path(), "sales".into(), AccessType::Private).expect_err("twice");
        assert!(error.to_string().contains("already migrated"));
    }

    #[test]
    fn spells_python_entrypoints_as_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "app.py", "");
        write(dir.path(), "pkg/main.py", "");
        write(dir.path(), "streamlit_app.py", "");
        let cases = [
            (serde_json::json!("app:app"), "app.py"),
            (serde_json::json!("pkg.main:server"), "pkg/main.py"),
            (serde_json::json!("streamlit_app.py"), "streamlit_app.py"),
            (serde_json::Value::Null, "app.py"),
        ];
        for (entrypoint, file) in cases {
            let manifest = serde_json::from_value::<Manifest>(serde_json::json!({
                "metadata": {"appmode": "python-fastapi", "entrypoint": entrypoint}
            }))
            .expect("manifest");
            assert_eq!(
                manifest
                    .entrypoint(dir.path(), ContentType::FastApi)
                    .expect("entrypoint"),
                PathBuf::from(file)
            );
        }
    }

    #[test]
    fn warns_when_a_python_api_does_not_serve_on_port() {
        let manifest = r#"{"metadata": {"appmode": "python-api", "entrypoint": "app:app"},
            "python": {"version": "3.12.1"}}"#;
        let cases = [
            ("from flask import Flask\napp = Flask(__name__)\n", 1),
            (
                "import os\nfrom flask import Flask\napp = Flask(__name__)\napp.run(port=int(os.environ[\"PORT\"]))\n",
                0,
            ),
        ];
        for (source, expected) in cases {
            let dir = tempfile::tempdir().expect("tempdir");
            write(dir.path(), "manifest.json", manifest);
            write(dir.path(), "app.py", source);
            write(dir.path(), "pyproject.toml", "[project]\nname = \"x\"\n");
            write(dir.path(), "uv.lock", "");

            let item = convert(dir.path(), "api".into(), AccessType::Private).expect("convert");
            assert_eq!(item.content_type, ContentType::PythonService);
            assert_eq!(item.warnings.len(), expected, "{:?}", item.warnings);
        }
    }

    #[test]
    fn writes_python_version_and_keeps_an_existing_uv_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "manifest.json",
            r#"{"metadata": {"appmode": "python-shiny", "entrypoint": "app:app"},
                "python": {"version": "3.11.4", "package_manager": {"name": "pip", "package_file": "requirements.txt"}}}"#,
        );
        write(dir.path(), "app.py", "");
        write(dir.path(), "pyproject.toml", "[project]\nname = \"x\"\n");
        write(dir.path(), "uv.lock", "");

        let item = convert(dir.path(), "py".into(), AccessType::Private).expect("convert");
        assert_eq!(item.content_type, ContentType::ShinyPy);
        assert_eq!(item.entrypoint, PathBuf::from("app.py"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".python-version")).expect("version"),
            "3.11\n"
        );
    }

    #[test]
    fn finds_the_manifest_inside_a_wrapping_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "bundle/manifest.json", SHINY_MANIFEST);
        assert_eq!(
            bundle_root(dir.path()).expect("root"),
            dir.path().join("bundle")
        );
    }

    #[test]
    fn quotes_paths_in_the_deploy_command() {
        let item = MigratedItem {
            name: "x".into(),
            path: PathBuf::from("my apps/sales"),
            content_type: ContentType::Shiny,
            entrypoint: PathBuf::from("app.R"),
            access_type: AccessType::Private,
            env_vars: vec!["DB_URL".into()],
            warnings: Vec::new(),
        };
        assert_eq!(
            item.deploy_command(),
            "ricochet deploy 'my apps/sales' -e DB_URL"
        );
    }
}
