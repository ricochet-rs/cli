//! Turns a Posit bundle, as shinyapps.io and Posit Connect store it, into a deployable Ricochet directory.
//!
//! A bundle describes itself in `manifest.json`: the app mode, the entrypoint, the R version and
//! every R package with its source, or the Python version and requirements file.
//! Ricochet reads none of that, so the conversion writes the `_ricochet.toml` and the lockfile it does read.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use ricochet_core::{
    content::{AccessType, Content, ContentItem, ContentType},
    language::{Language, LanguageConfig, Package},
    settings::ServeSettings,
};
use serde::{Deserialize, Serialize};

use crate::commands::detect::find_files_by_extension;

/// Files a Posit bundle carries that a Ricochet deployment must not: deployment records, the
/// retired packrat library, and `.Renviron`, whose values move to encrypted environment variables.
const EXCLUDED_FROM_BUNDLE: [&str; 4] = [
    "packrat/**",
    "rsconnect/**",
    "rsconnect-python/**",
    ".Renviron",
];

/// The CRAN mirror a lockfile names when the manifest records no repository URL.
const DEFAULT_CRAN: &str = "https://cloud.r-project.org";

#[derive(Debug, Deserialize)]
struct Manifest {
    /// The R version the bundle was deployed with.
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

/// The subset of `renv.lock` that `renv::restore()` needs.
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
    remote_subdir: Option<String>,
}

/// Where a manifest says an R package came from, as `renv.lock` spells it.
enum PackageOrigin {
    Repository {
        name: String,
        url: Option<String>,
    },
    Bioconductor,
    Remote(&'static str),
    /// Installed from a local file or an unknown source, which nothing can restore.
    Unrestorable(String),
}

impl ManifestPackage {
    fn origin(&self) -> PackageOrigin {
        let source = self.source.clone().unwrap_or_default();
        match source.to_lowercase().as_str() {
            "github" => PackageOrigin::Remote("GitHub"),
            "gitlab" => PackageOrigin::Remote("GitLab"),
            "bitbucket" => PackageOrigin::Remote("Bitbucket"),
            lower if lower.starts_with("bioc") => PackageOrigin::Bioconductor,
            "" | "unknown" | "local" => PackageOrigin::Unrestorable(source),
            _ if self.repository.is_none() && !source.eq_ignore_ascii_case("cran") => {
                PackageOrigin::Unrestorable(source)
            }
            _ => PackageOrigin::Repository {
                name: source,
                url: self.repository.clone(),
            },
        }
    }
}

impl Manifest {
    fn read(dir: &Path) -> Result<Self> {
        let path = dir.join("manifest.json");
        let contents = std::fs::read(&path).with_context(|| {
            format!(
                "No manifest.json in {}. Is this a shinyapps.io or Posit Connect bundle?",
                dir.display()
            )
        })?;
        serde_json::from_slice(&contents)
            .with_context(|| format!("Failed to parse {}", path.display()))
    }

    fn content_type(&self) -> Result<ContentType> {
        let knitr = || {
            self.quarto
                .as_ref()
                .is_none_or(|quarto| quarto.engines.iter().any(|engine| engine == "knitr"))
        };
        Ok(match self.metadata.appmode.as_str() {
            "shiny" => ContentType::Shiny,
            "rmd-shiny" => ContentType::RmdShiny,
            "rmd-static" => ContentType::Rmd,
            "quarto-shiny" if knitr() => ContentType::QuartoRShiny,
            "quarto-static" if knitr() => ContentType::QuartoR,
            "quarto-static" => ContentType::QuartoPy,
            "api" => ContentType::Plumber,
            "python-shiny" => ContentType::ShinyPy,
            "python-api" => ContentType::Flask,
            "python-fastapi" => ContentType::FastApi,
            "python-dash" => ContentType::Dash,
            "python-streamlit" => ContentType::Streamlit,
            "jupyter-static" => ContentType::Jupyter,
            other => {
                bail!("Ricochet cannot serve `{other}` content, so this bundle cannot be migrated")
            }
        })
    }

    /// The entrypoint relative to `dir`, read from the manifest where it names one.
    fn entrypoint(&self, dir: &Path, content_type: ContentType) -> Result<PathBuf> {
        let named = self
            .metadata
            .primary_rmd
            .clone()
            .or_else(|| self.metadata.entrypoint.as_deref().map(PathBuf::from));
        let entrypoint = match content_type {
            ContentType::Shiny if dir.join("app.R").exists() => PathBuf::from("app.R"),
            ContentType::Shiny if dir.join("ui.R").exists() && dir.join("server.R").exists() => {
                PathBuf::from(".")
            }
            ContentType::Shiny => bail!("The bundle has neither app.R nor ui.R and server.R"),
            ContentType::Plumber => ["plumber.R", "entrypoint.R"]
                .into_iter()
                .map(PathBuf::from)
                .find(|file| dir.join(file).exists())
                .context("The bundle has neither plumber.R nor entrypoint.R")?,
            ContentType::RmdShiny | ContentType::Rmd => only_file(named, dir, "Rmd")?,
            ContentType::QuartoRShiny | ContentType::QuartoR | ContentType::QuartoPy => {
                only_file(named, dir, "qmd")?
            }
            ContentType::Jupyter => only_file(named, dir, "ipynb")?,
            _ => python_entrypoint(self.metadata.entrypoint.as_deref()),
        };
        if !dir.join(&entrypoint).exists() {
            bail!(
                "The entrypoint {} is not in the bundle",
                entrypoint.display()
            );
        }
        Ok(entrypoint)
    }

    fn renv_lock(&self, warnings: &mut Vec<String>) -> Result<RenvLock> {
        let version = self
            .platform
            .clone()
            .context("manifest.json does not record the R version")?;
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
                remote_subdir: None,
            };
            match package.origin() {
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
                    locked.source = source.to_string();
                    locked.remote_type = description.remote_type.clone();
                    locked.remote_host = description.remote_host.clone();
                    locked.remote_username = description.remote_username.clone();
                    locked.remote_repo = description.remote_repo.clone();
                    locked.remote_ref = description.remote_ref.clone();
                    locked.remote_sha = description.remote_sha.clone();
                    locked.remote_subdir = description.remote_subdir.clone();
                }
                PackageOrigin::Unrestorable(source) => {
                    warnings.push(format!(
                        "{name} {} was installed from `{source}`, which cannot be restored; it is locked to CRAN instead",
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
        Ok(RenvLock {
            r: RenvR {
                version,
                repositories,
            },
            packages,
        })
    }
}

/// The file `named`, or the only file with `extension` when the manifest names none.
fn only_file(named: Option<PathBuf>, dir: &Path, extension: &str) -> Result<PathBuf> {
    if let Some(named) = named {
        return Ok(named);
    }
    match find_files_by_extension(extension, dir)?.as_slice() {
        [only] => Ok(only.clone()),
        [] => bail!("The bundle has no .{extension} file"),
        several => bail!(
            "The bundle has several .{extension} files and its manifest names none of them: {}",
            several
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The file behind a Python entrypoint, which a manifest spells as `app.py`, `app` or `app:app`.
fn python_entrypoint(entrypoint: Option<&str>) -> PathBuf {
    let entrypoint = entrypoint.unwrap_or("app");
    if entrypoint.ends_with(".py") {
        return PathBuf::from(entrypoint);
    }
    let module = entrypoint.split(':').next().unwrap_or(entrypoint);
    PathBuf::from(format!("{}.py", module.replace('.', "/")))
}

/// The names `.Renviron` sets, which `ricochet deploy -e NAME` reads back from that file.
fn renviron_names(dir: &Path) -> Result<Vec<String>> {
    let path = dir.join(".Renviron");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let contents = std::fs::read_to_string(&path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    Ok(contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(name, _)| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect())
}

/// A Python project name derived from an item name, as `uv init --name` accepts it.
fn python_project_name(name: &str) -> String {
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
    if project.is_empty() {
        "app".to_string()
    } else {
        project
    }
}

/// Lock a Python bundle's requirements with uv, which Ricochet restores from `uv.lock`.
fn lock_python(dir: &Path, python: &ManifestPython, name: &str) -> Result<()> {
    let minor = python
        .version
        .split('.')
        .take(2)
        .collect::<Vec<_>>()
        .join(".");
    std::fs::write(dir.join(".python-version"), format!("{minor}\n"))?;
    if dir.join("uv.lock").exists() && dir.join("pyproject.toml").exists() {
        return Ok(());
    }
    let requirements = python
        .package_manager
        .as_ref()
        .and_then(|manager| manager.package_file.clone())
        .unwrap_or_else(|| PathBuf::from("requirements.txt"));
    if !dir.join(&requirements).exists() {
        bail!("The bundle has no {}", requirements.display());
    }
    let requirements = requirements.display().to_string();
    let project = python_project_name(name);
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
        // uv's own output goes to stderr, because stdout carries the payload under `-F json`.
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
    Ok(())
}

/// A bundle converted into a directory `ricochet deploy` accepts.
#[derive(Debug, Serialize)]
pub struct MigratedItem {
    pub name: String,
    pub path: PathBuf,
    pub content_type: ContentType,
    pub entrypoint: PathBuf,
    pub access_type: AccessType,
    /// Environment variables the bundle's `.Renviron` set, to pass to `ricochet deploy -e`.
    pub env_vars: Vec<String>,
    pub warnings: Vec<String>,
}

impl MigratedItem {
    /// The command that deploys the converted directory with its environment variables.
    pub fn deploy_command(&self) -> String {
        let mut command = format!(
            "ricochet deploy {}",
            shell_quote(&self.path.display().to_string())
        );
        for name in &self.env_vars {
            command.push_str(&format!(" -e {name}"));
        }
        command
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
    let content_type = manifest.content_type()?;
    let entrypoint = manifest.entrypoint(dir, content_type)?;
    let language = Language::from(&content_type);
    let mut warnings = Vec::new();

    match language {
        Language::R if dir.join("renv.lock").exists() => {}
        Language::R => {
            let lock = manifest.renv_lock(&mut warnings)?;
            std::fs::write(dir.join("renv.lock"), serde_json::to_vec_pretty(&lock)?)?;
        }
        Language::Python => {
            let python = manifest
                .python
                .as_ref()
                .context("manifest.json does not record the Python version")?;
            lock_python(dir, python, &name)?;
        }
        Language::Julia => bail!("Posit bundles never hold Julia content"),
    }

    let env_vars = renviron_names(dir)?;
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
    // ricochet-core resolves a Shiny directory entrypoint against the working directory.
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

/// Unpack a bundle archive into `dest`, which must not exist or be empty.
pub fn extract(archive: &Path, dest: &Path) -> Result<PathBuf> {
    if dest.exists() && std::fs::read_dir(dest)?.next().is_some() {
        bail!("{} already exists and is not empty", dest.display());
    }
    std::fs::create_dir_all(dest)?;
    let file = std::fs::File::open(archive)
        .with_context(|| format!("Failed to open {}", archive.display()))?;
    tar::Archive::new(flate2::read::GzDecoder::new(file))
        .unpack(dest)
        .with_context(|| format!("Failed to unpack {}", archive.display()))?;
    bundle_root(dest)
}

/// The directory holding `manifest.json`: `dir` itself, or its only subdirectory when the archive wraps one.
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
        _ => bail!(
            "No manifest.json in {}. Is this a shinyapps.io or Posit Connect bundle?",
            dir.display()
        ),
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
            "# secrets\nDB_URL=postgres://x\n\nAPI_KEY = abc\n",
        );

        let item = convert(dir.path(), "sales".into(), AccessType::Private).expect("convert");
        assert_eq!(item.content_type, ContentType::Shiny);
        assert_eq!(item.entrypoint, PathBuf::from("app.R"));
        assert_eq!(item.env_vars, vec!["DB_URL", "API_KEY"]);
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
        assert_eq!(python_entrypoint(Some("app:app")), PathBuf::from("app.py"));
        assert_eq!(
            python_entrypoint(Some("pkg.main:server")),
            PathBuf::from("pkg/main.py")
        );
        assert_eq!(
            python_entrypoint(Some("streamlit_app.py")),
            PathBuf::from("streamlit_app.py")
        );
        assert_eq!(python_entrypoint(None), PathBuf::from("app.py"));
    }

    #[test]
    fn derives_a_python_project_name() {
        assert_eq!(python_project_name("Sales Dashboard!"), "sales-dashboard");
        assert_eq!(python_project_name("***"), "app");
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
