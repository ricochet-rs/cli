//! `ricochet init` answered entirely by flags, as an editor or script runs it.

use std::path::Path;
use std::process::Output;
use tempfile::TempDir;

fn init(dir: &Path, args: &[&str]) -> Output {
    let home = TempDir::new().expect("creating a temporary home");
    std::process::Command::new(env!("CARGO_BIN_EXE_ricochet"))
        .arg("init")
        .arg(dir)
        .args(args)
        .env("HOME", home.path())
        .env("RICOCHET_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("running the ricochet binary")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Every content type with an entrypoint it accepts, so `validate_config` passes for each.
const CASES: &[(&str, &str)] = &[
    ("r", "job.R"),
    ("r-service", "service.R"),
    ("plumber", "api.R"),
    ("r-server", "_server.yml"),
    ("ambiorix", "app.R"),
    ("shiny", "app.R"),
    ("rmd", "report.Rmd"),
    ("rmd-shiny", "report.Rmd"),
    ("serverless-r", "handler.R"),
    ("quarto-r", "report.qmd"),
    ("quarto-r-shiny", "report.qmd"),
    ("julia", "job.jl"),
    ("julia-service", "service.jl"),
    ("genie", "app.jl"),
    ("quarto-jl", "report.qmd"),
    ("python", "job.py"),
    ("python-service", "service.py"),
    ("python-app", "app.py"),
    ("quarto-py", "report.qmd"),
    ("jupyter", "analysis.ipynb"),
    ("fast-api", "main.py"),
    ("flask", "app.py"),
    ("streamlit", "app.py"),
    ("shiny-py", "app.py"),
    ("dash", "app.py"),
];

#[test]
fn every_content_type_initializes_without_a_terminal() {
    use ricochet_cli::{
        OutputFormat,
        commands::init::{InitAnswers, init_rico_toml, parse_toml_value},
    };
    use ricochet_core::content::{AccessType, ContentType};
    use std::path::PathBuf;

    for (content_type, entrypoint) in CASES {
        let dir = TempDir::new().expect("creating project");
        std::fs::write(dir.path().join(entrypoint), "engine: plumber2\n")
            .expect("writing entrypoint");

        let parsed_type: ContentType = parse_toml_value(content_type).expect("valid content type");
        let answers = InitAnswers {
            content_type: Some(parsed_type),
            entrypoint: Some(PathBuf::from(entrypoint)),
            name: Some("Item".to_string()),
            access_type: Some(AccessType::Private),
        };
        init_rico_toml(dir.path(), false, false, answers, OutputFormat::Table)
            .unwrap_or_else(|e| panic!("{content_type}: {e}"));

        let written = std::fs::read_to_string(dir.path().join("_ricochet.toml"))
            .expect("reading _ricochet.toml");
        let item: toml::Value = toml::from_str(&written).expect("parsing _ricochet.toml");
        assert_eq!(
            item["content"]["content_type"].as_str(),
            Some(*content_type)
        );
        assert_eq!(item["content"]["entrypoint"].as_str(), Some(*entrypoint));
        assert!(
            item.get("schedule").is_none(),
            "{content_type} was scheduled"
        );
    }
}

fn answers<'a>(content_type: &'a str, entrypoint: &'a str) -> [&'a str; 8] {
    [
        "--content-type",
        content_type,
        "--entrypoint",
        entrypoint,
        "--name",
        "Item",
        "--access-type",
        "private",
    ]
}

fn written(dir: &Path) -> toml::Value {
    let text = std::fs::read_to_string(dir.join("_ricochet.toml")).expect("reading _ricochet.toml");
    toml::from_str(&text).expect("parsing _ricochet.toml")
}

#[test]
fn a_shiny_directory_with_ui_and_server_is_an_entrypoint() {
    let dir = TempDir::new().expect("creating project");
    let app = dir.path().join("dashboard");
    std::fs::create_dir(&app).expect("creating dashboard");
    std::fs::write(app.join("ui.R"), "").expect("writing ui.R");
    std::fs::write(app.join("server.R"), "").expect("writing server.R");

    let output = init(dir.path(), &answers("shiny", "dashboard"));
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        written(dir.path())["content"]["entrypoint"].as_str(),
        Some("dashboard")
    );
}

#[test]
fn a_quarto_website_is_served_from_its_output_dir_without_prompting() {
    let dir = TempDir::new().expect("creating project");
    std::fs::write(
        dir.path().join("_quarto.yml"),
        "project:\n  type: website\n  output-dir: _site\n",
    )
    .expect("writing _quarto.yml");
    std::fs::write(dir.path().join("index.qmd"), "---\ntitle: Site\n---\n")
        .expect("writing index.qmd");

    let output = init(dir.path(), &answers("quarto-r", "index.qmd"));
    assert!(output.status.success(), "{}", stderr(&output));
    let item = written(dir.path());
    assert_eq!(item["static"]["output_dir"].as_str(), Some("_site"));
    assert_eq!(item["static"]["index"].as_str(), Some("index.html"));
}

#[test]
fn a_single_quarto_document_gets_no_static_settings_without_prompting() {
    let dir = TempDir::new().expect("creating project");
    std::fs::write(dir.path().join("report.qmd"), "---\ntitle: Report\n---\n")
        .expect("writing report.qmd");

    let output = init(dir.path(), &answers("quarto-r", "report.qmd"));
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(written(dir.path()).get("static").is_none());
}

#[test]
fn missing_answers_are_named_rather_than_prompted_for() {
    let dir = TempDir::new().expect("creating project");
    let output = init(dir.path(), &["--content-type", "shiny"]);

    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("Pass --entrypoint, --name, --access-type"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("_ricochet.toml").exists());
}

#[test]
fn an_existing_config_is_kept_without_overwrite() {
    let dir = TempDir::new().expect("creating project");
    std::fs::write(dir.path().join("app.R"), "").expect("writing app.R");
    std::fs::write(dir.path().join("_ricochet.toml"), "kept").expect("writing _ricochet.toml");
    let answers = [
        "--content-type",
        "shiny",
        "--entrypoint",
        "app.R",
        "--name",
        "Item",
        "--access-type",
        "private",
    ];

    let refused = init(dir.path(), &answers);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("Pass --overwrite"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("_ricochet.toml")).expect("reading"),
        "kept"
    );

    let replaced = init(dir.path(), &[&answers[..], &["--overwrite"]].concat());
    assert!(replaced.status.success(), "{}", stderr(&replaced));
}

#[test]
fn an_entrypoint_that_does_not_fit_the_content_type_is_rejected() {
    let dir = TempDir::new().expect("creating project");
    std::fs::write(dir.path().join("app.py"), "").expect("writing app.py");

    let output = init(
        dir.path(),
        &[
            "--content-type",
            "shiny",
            "--entrypoint",
            "app.py",
            "--name",
            "Item",
            "--access-type",
            "private",
        ],
    );
    assert!(!output.status.success());
    assert!(!dir.path().join("_ricochet.toml").exists());
}
