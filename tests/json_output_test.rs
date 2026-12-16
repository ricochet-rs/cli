//! `-F json` and `-F yaml` reserve stdout for the payload.
//!
//! Every test drives the real binary so it catches any status line, hint or
//! link that a command writes to stdout instead of stderr.

use mockito::{Matcher, Server, ServerGuard};
use serde::Deserialize;
use serde_json::json;
use std::{path::Path, sync::OnceLock};
use tempfile::TempDir;

const CONTENT_ID: &str = "01K66JV2Q123456789ABCDEF";
const DEPLOYMENT_ID: &str = "01KQZPF4Y5SRHES967VZEYY765";
const INSTANCE_ID: &str = "01KQZMZXE17RV7TCNF3GGG24P4";

/// A second item whose second instance refuses to stop.
const PARTIAL_STOP_ID: &str = "01KR0000000000000000000000";
const STOPPABLE_INSTANCE: &str = "01KR1111111111111111111111";
const STUCK_INSTANCE: &str = "01KR2222222222222222222222";

/// An item running nothing, so the empty rendering is exercised.
const NO_INSTANCES_ID: &str = "01KR3333333333333333333333";

/// A task run that is pending on the first poll and succeeds on the next.
const INVOCATION_ID: &str = "01KR4444444444444444444444";

/// A task whose every run fails.
const FAILING_TASK_ID: &str = "01KR5555555555555555555555";
const FAILED_INVOCATION_ID: &str = "01KR6666666666666666666666";

/// A task whose first status check meets a server fault.
const FLAKY_TASK_ID: &str = "01KR7777777777777777777777";
const FLAKY_INVOCATION_ID: &str = "01KR8888888888888888888888";

/// A task whose runs the key may start but not read.
const UNREADABLE_TASK_ID: &str = "01KR9999999999999999999999";
const UNREADABLE_INVOCATION_ID: &str = "01KRAAAAAAAAAAAAAAAAAAAAAA";

const LOG_ID: &str = "01KRBBBBBBBBBBBBBBBBBBBBBB";

/// A task whose run is followed through its log, which shares the run's ID.
const FOLLOWED_TASK_ID: &str = "01KRCCCCCCCCCCCCCCCCCCCCCC";

/// A task whose followed run fails after its log closes.
const FAILING_FOLLOWED_TASK_ID: &str = "01KRDDDDDDDDDDDDDDDDDDDDDD";

/// Test-only RSA public key, served so the env-var commands can encrypt.
const TEST_PUB_PEM: &str = "-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEAr1XuDE4bFt7TnYqAtiRQ9RvC2sG3s8N8zUsCvhM+mZD7mGTN47bk
vYxKvp5ShVnM/6XZeCfRQA2TKXnf6dWsRgcZcBMufKHfN9VLNxawLMKHddceHlLA
rFTwsPE9rU9p5p5uA6zhUnZk/skzWumqZw9WK7Lztbh6fhX9UMYXvaBzCFF1nfTM
kGl7YkRcwfL4p+1oa7uGFYaRxvBKv6q9/hm7W9Em7H0g4+icc85wkvlzJrghKakp
5wDkaY8XmSGSiOZr0U8/fPBC4SASPuT5Hy17zZwu7SEYW31JYnRvFoo8bF8N3QxT
WigXLNxbQJjhAq7Y6mU8h7yF2zWMbFGMqwIDAQAB
-----END RSA PUBLIC KEY-----
";

const REMOTE_TOML: &str = r#"[content]
id = "01K66JV2Q123456789ABCDEF"
name = "remote-app"
entrypoint = "app.R"
access_type = "external"
content_type = "shiny"

[language]
name = "r"
packages = "renv.lock"
"#;

const LOCAL_TOML: &str = r#"[content]
id = "01K66JV2Q123456789ABCDEF"
name = "local-app"
entrypoint = "app.R"
access_type = "external"
content_type = "shiny"

[language]
name = "r"
packages = "renv.lock"
"#;

/// Register every endpoint the exercised commands touch.
fn mock_api(server: &mut Server) {
    server
        .mock("GET", "/api/v0/check_key")
        .with_status(200)
        .create();

    server
        .mock("GET", "/api/v0/public-key")
        .with_status(200)
        .with_header("content-type", "application/x-pem-file")
        .with_body(TEST_PUB_PEM)
        .create();

    server
        .mock("GET", "/api/v0/user/items")
        .with_status(200)
        .with_body(
            json!([
                {
                    "id": CONTENT_ID,
                    "name": "Metadata Dashboard",
                    "content_type": "shiny",
                    "language": "R",
                    "visibility": "private",
                    "status": "deployed",
                    "updated_at": "2024-01-15T10:30:00Z"
                },
                {
                    "id": "01K66JV2Q987654321FEDCBA",
                    "name": "Nightly Report",
                    "content_type": "quarto-r",
                    "language": "R",
                    "visibility": "private",
                    "status": "success",
                    "updated_at": "2024-01-16T14:20:00Z"
                }
            ])
            .to_string(),
        )
        .create();

    server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::Any)
        .with_status(200)
        .with_body(
            json!([{
                "id": "credential-id",
                "user_id": "user-id",
                "name": "deploy-key",
                "type": "ssh"
            }])
            .to_string(),
        )
        .create();

    server
        .mock("GET", format!("/api/v0/content/{CONTENT_ID}/toml").as_str())
        .with_status(200)
        .with_header("content-type", "application/toml")
        .with_body(REMOTE_TOML)
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{CONTENT_ID}/instances").as_str(),
        )
        .with_status(200)
        .with_body(
            json!([{
                "instance_id": INSTANCE_ID,
                "connections": 2,
                "created_at": "2024-01-15T10:30:00Z",
                "last_connection": 0
            }])
            .to_string(),
        )
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{CONTENT_ID}/instances/{INSTANCE_ID}/stop").as_str(),
        )
        .with_status(200)
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{NO_INSTANCES_ID}/instances").as_str(),
        )
        .with_status(200)
        .with_body(json!([]).to_string())
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{PARTIAL_STOP_ID}/instances").as_str(),
        )
        .with_status(200)
        .with_body(
            json!([
                {
                    "instance_id": STOPPABLE_INSTANCE,
                    "connections": 1,
                    "created_at": "2024-01-15T10:30:00Z",
                    "last_connection": 0
                },
                {
                    "instance_id": STUCK_INSTANCE,
                    "connections": 1,
                    "created_at": "2024-01-15T10:30:00Z",
                    "last_connection": 0
                }
            ])
            .to_string(),
        )
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{PARTIAL_STOP_ID}/instances/{STOPPABLE_INSTANCE}/stop")
                .as_str(),
        )
        .with_status(200)
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{PARTIAL_STOP_ID}/instances/{STUCK_INSTANCE}/stop").as_str(),
        )
        .with_status(500)
        .with_body("instance is wedged")
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{CONTENT_ID}/deployments").as_str(),
        )
        .with_status(200)
        .with_body(json!([deployment()]).to_string())
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/deployments/{DEPLOYMENT_ID}").as_str(),
        )
        .with_status(200)
        .with_body(deployment().to_string())
        .create();

    for method in ["GET", "PATCH", "PUT"] {
        server
            .mock(
                method,
                format!("/api/v0/content/{CONTENT_ID}/env-vars").as_str(),
            )
            .with_status(200)
            .with_body(json!(["DATABASE_URL"]).to_string())
            .create();
    }

    server
        .mock(
            "DELETE",
            format!("/api/v0/content/{CONTENT_ID}/env-vars/DATABASE_URL").as_str(),
        )
        .with_status(200)
        .with_body(json!([]).to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{CONTENT_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(json!({"id": INVOCATION_ID, "content_id": CONTENT_ID}).to_string())
        .create();

    let run_path = format!("/api/v0/content/{CONTENT_ID}/invocations/{INVOCATION_ID}");
    server
        .mock("GET", run_path.as_str())
        .with_status(200)
        .with_body(invocation(INVOCATION_ID, "pending").to_string())
        .expect(1)
        .create();
    server
        .mock("GET", run_path.as_str())
        .with_status(200)
        .with_body(invocation(INVOCATION_ID, "success").to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{FAILING_TASK_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(json!({"id": FAILED_INVOCATION_ID, "content_id": FAILING_TASK_ID}).to_string())
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{FAILING_TASK_ID}/invocations/{FAILED_INVOCATION_ID}")
                .as_str(),
        )
        .with_status(200)
        .with_body(invocation(FAILED_INVOCATION_ID, "failure").to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{FLAKY_TASK_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(json!({"id": FLAKY_INVOCATION_ID, "content_id": FLAKY_TASK_ID}).to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{UNREADABLE_TASK_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(
            json!({"id": UNREADABLE_INVOCATION_ID, "content_id": UNREADABLE_TASK_ID}).to_string(),
        )
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/{UNREADABLE_TASK_ID}/invocations/{UNREADABLE_INVOCATION_ID}")
                .as_str(),
        )
        .with_status(403)
        .with_body(json!({"error": "insufficient scopes"}).to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{FOLLOWED_TASK_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(json!({"id": LOG_ID, "content_id": FOLLOWED_TASK_ID}).to_string())
        .create();
    server
        .mock(
            "GET",
            format!("/api/v0/content/{FOLLOWED_TASK_ID}/invocations/{LOG_ID}").as_str(),
        )
        .with_status(200)
        .with_body(invocation(LOG_ID, "success").to_string())
        .create();

    server
        .mock(
            "POST",
            format!("/api/v0/content/{FAILING_FOLLOWED_TASK_ID}/invoke").as_str(),
        )
        .with_status(200)
        .with_body(json!({"id": LOG_ID, "content_id": FAILING_FOLLOWED_TASK_ID}).to_string())
        .create();
    server
        .mock(
            "GET",
            format!("/api/v0/content/{FAILING_FOLLOWED_TASK_ID}/invocations/{LOG_ID}").as_str(),
        )
        .with_status(200)
        .with_body(invocation(LOG_ID, "failure").to_string())
        .create();

    let flaky_path = format!("/api/v0/content/{FLAKY_TASK_ID}/invocations/{FLAKY_INVOCATION_ID}");
    server
        .mock("GET", flaky_path.as_str())
        .with_status(503)
        .expect(1)
        .create();
    server
        .mock("GET", flaky_path.as_str())
        .with_status(200)
        .with_body(invocation(FLAKY_INVOCATION_ID, "success").to_string())
        .create();

    server
        .mock(
            "PATCH",
            format!("/api/v0/content/{CONTENT_ID}/schedule").as_str(),
        )
        .with_status(200)
        .with_body(json!({"content_id": CONTENT_ID, "schedule": "0 9 * * 1-5"}).to_string())
        .create();

    server
        .mock(
            "PATCH",
            format!("/api/v0/content/{CONTENT_ID}/settings").as_str(),
        )
        .with_status(200)
        .create();

    server
        .mock("DELETE", format!("/api/v0/content/{CONTENT_ID}").as_str())
        .with_status(200)
        .create();

    server
        .mock("POST", "/api/v0/content/upload")
        .match_body(Matcher::Any)
        .with_status(200)
        .with_body(
            json!({"id": CONTENT_ID, "deployment_id": DEPLOYMENT_ID, "status": "deployed"})
                .to_string(),
        )
        .create();

    server
        .mock("POST", "/api/v0/deploy/git")
        .match_body(Matcher::Any)
        .with_status(200)
        .with_body(json!({"id": CONTENT_ID}).to_string())
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/logs/{UNREADABLE_INVOCATION_ID}").as_str(),
        )
        .with_status(200)
        .with_body("")
        .create();
    server
        .mock("GET", format!("/api/v0/content/logs/{LOG_ID}").as_str())
        .with_status(200)
        .with_header("content-type", "text/plain; charset=utf-8")
        .with_body(
            "Execution environment: host\n[2026-10-09T13:48:04.089522Z stdout] {\"not\": \"json\"}\n[2026-10-09T13:48:06.643970Z stderr] restore complete",
        )
        .create();

    server
        .mock(
            "GET",
            format!("/api/v0/content/deployments/{DEPLOYMENT_ID}/logs").as_str(),
        )
        .with_status(200)
        .with_body(json!({"log_ids": [LOG_ID]}).to_string())
        .create();
}

fn invocation(id: &str, status: &str) -> serde_json::Value {
    json!({
        "id": id,
        "invoked_at": 1778106471,
        "status": status,
        "started": 1778106472,
        "ended": null,
        "deployment_id": DEPLOYMENT_ID,
        "display_name": "Ada",
        "invoked_by": "344509059241640593"
    })
}

fn deployment() -> serde_json::Value {
    json!({
        "id": DEPLOYMENT_ID,
        "content_id": CONTENT_ID,
        "deployed_at": 1778106471,
        "status": "success",
        "deployed_by": "344509059241640593",
        "ip_address": "127.0.0.1",
        "requested_ver": "4.5.1",
        "matched_ver": "4.5.2",
        "git_hash": null
    })
}

/// Shared read-only mock server for tests that do not rely on hit-counted responses.
fn shared_server_url() -> &'static str {
    static SERVER: OnceLock<(ServerGuard, String)> = OnceLock::new();
    &SERVER
        .get_or_init(|| {
            // Spawn outside any tokio runtime so `Server::new()` does not nest runtimes.
            std::thread::spawn(|| {
                let mut server = Server::new();
                mock_api(&mut server);
                let url = server.url();
                (server, url)
            })
            .join()
            .expect("start shared mockito server")
        })
        .1
}

/// A mock server plus the throwaway home directory the CLI stores its config in.
struct Cli {
    /// Held when a test needs its own stateful mock server.
    _server: Option<ServerGuard>,
    home: TempDir,
}

impl Cli {
    async fn new() -> Self {
        let cli = Self {
            home: TempDir::new().expect("creating a temporary home"),
            _server: None,
        };
        cli.use_server(shared_server_url());
        cli
    }

    /// Start a dedicated mock server for tests that depend on hit-counted or custom responses.
    async fn isolated() -> Self {
        let mut server = Server::new_async().await;
        mock_api(&mut server);
        let url = server.url();
        let cli = Self {
            home: TempDir::new().expect("creating a temporary home"),
            _server: Some(server),
        };
        cli.use_server(&url);
        cli
    }

    fn server_url(&self) -> String {
        self._server
            .as_ref()
            .map_or_else(|| shared_server_url().to_string(), |server| server.url())
    }

    fn server_mut(&mut self) -> &mut ServerGuard {
        self._server
            .as_mut()
            .expect("Cli::isolated() required to mutate mocks")
    }

    /// Make the server at `url` the default for every later command.
    fn use_server(&self, url: &str) {
        // The CLI reads its configuration from `$HOME/.config/ricochet`.
        let config_dir = self.home.path().join(".config").join("ricochet");
        std::fs::create_dir_all(&config_dir).expect("creating the config directory");
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "default_server = \"test\"\ndefault_format = \"table\"\n\n[servers.test]\nurl = \"{url}\"\napi_key = \"test_api_key\"\n"
            ),
        )
        .expect("writing the test config");
    }

    async fn run(&self, args: &[&str]) -> std::process::Output {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_ricochet"))
            .args(args)
            .env("HOME", self.home.path())
            .env_remove("RICOCHET_SERVER")
            .env_remove("RICOCHET_API_KEY")
            .env_remove("RUST_LOG")
            .env("RICOCHET_NO_UPDATE_CHECK", "1")
            .env("RICOCHET_POLL_INTERVAL_MS", "5")
            .env("NO_COLOR", "1")
            .output()
            .await
            .expect("running the ricochet binary")
    }

    /// Run with `input` written to stdin.
    async fn run_with_stdin(&self, args: &[&str], input: &str) -> std::process::Output {
        use tokio::io::AsyncWriteExt;

        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_ricochet"))
            .args(args)
            .env("HOME", self.home.path())
            .env_remove("RICOCHET_SERVER")
            .env_remove("RICOCHET_API_KEY")
            .env_remove("RUST_LOG")
            .env("RICOCHET_NO_UPDATE_CHECK", "1")
            .env("RICOCHET_POLL_INTERVAL_MS", "5")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawning the ricochet binary");
        let mut stdin = child.stdin.take().expect("stdin is piped");
        stdin
            .write_all(input.as_bytes())
            .await
            .expect("writing to stdin");
        drop(stdin);
        child
            .wait_with_output()
            .await
            .expect("running the ricochet binary")
    }

    /// Run with `-F json` and return the parsed stdout.
    async fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut with_format = args.to_vec();
        with_format.extend(["-F", "json"]);
        let output = self.run(&with_format).await;
        let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");

        assert!(
            output.status.success(),
            "`{}` failed: {}",
            with_format.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );

        serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!(
                "`{}` did not write JSON alone to stdout ({e}):\n{stdout}",
                with_format.join(" ")
            )
        })
    }

    /// Run `deploy <args> -F json` and return the newline-delimited events it writes to stdout.
    async fn deploy_events(
        &self,
        args: &[&str],
    ) -> (std::process::ExitStatus, Vec<serde_json::Value>) {
        let mut with_format = vec!["deploy"];
        with_format.extend(args);
        with_format.extend(["-F", "json"]);
        let output = self.run(&with_format).await;
        let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");

        let events = stdout
            .lines()
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("`{line}` is not a JSON event ({e}):\n{stdout}"))
            })
            .collect();
        (output.status, events)
    }

    /// Deploy `project` with `-F json`, require success, and return the events.
    async fn deployed_events(&self, project: &Path) -> Vec<serde_json::Value> {
        let (status, events) = self
            .deploy_events(&[project.to_str().expect("project path")])
            .await;
        assert!(status.success(), "deploy failed: {events:?}");
        events
    }

    /// Run with `-F yaml` and return the parsed stdout.
    async fn yaml(&self, args: &[&str]) -> serde_yaml::Value {
        let mut with_format = args.to_vec();
        with_format.extend(["-F", "yaml"]);
        let output = self.run(&with_format).await;
        let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");

        assert!(
            output.status.success(),
            "`{}` failed: {}",
            with_format.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );

        serde_yaml::from_str(&stdout).unwrap_or_else(|e| {
            panic!(
                "`{}` did not write YAML alone to stdout ({e}):\n{stdout}",
                with_format.join(" ")
            )
        })
    }
}

/// A deployable project directory: `_ricochet.toml`, package file and entrypoint.
fn write_project(dir: &Path, toml: &str) {
    std::fs::write(dir.join("_ricochet.toml"), toml).expect("writing _ricochet.toml");
    std::fs::write(dir.join("renv.lock"), r#"{"R":{},"Packages":{}}"#).expect("writing renv.lock");
    std::fs::write(dir.join("app.R"), "shiny::shinyApp(ui, server)").expect("writing app.R");
}

#[tokio::test]
async fn list_all_preserves_owner_in_each_output_format() {
    let mut cli = Cli::isolated().await;
    let listing = cli
        .server_mut()
        .mock("GET", "/api/v0/user/items")
        .match_query(Matcher::UrlEncoded("scope".into(), "all".into()))
        .with_status(200)
        .with_body(
            json!([
                {
                    "id": CONTENT_ID,
                    "name": "Dashboard",
                    "content_type": "shiny",
                    "owner": {"display_name": "Ada"}
                },
                {
                    "id": "task-id",
                    "name": "Report",
                    "content_type": "quarto-r",
                    "owner": {"display_name": "Ada"}
                }
            ])
            .to_string(),
        )
        .expect(6)
        .create();

    for kind in ["app", "task"] {
        let args = [kind, "list", "--all"];
        let payload = cli.json(&args).await;
        assert_eq!(payload.as_array().expect("item list").len(), 1);
        assert_eq!(payload[0]["owner"]["display_name"], "Ada");
        let payload = cli.yaml(&args).await;
        assert_eq!(payload.as_sequence().expect("item list").len(), 1);
        assert_eq!(payload[0]["owner"]["display_name"].as_str(), Some("Ada"));
        let output = cli.run(&args).await;
        assert!(output.status.success());
        let table = String::from_utf8(output.stdout).expect("valid UTF-8");
        assert!(table.contains("Owner"));
        assert!(table.contains("Ada"));
    }
    listing.assert();
}

#[tokio::test]
async fn app_list_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "list"]).await;
    assert_eq!(payload[0]["id"], CONTENT_ID);
}

#[tokio::test]
async fn app_list_writes_yaml_alone() {
    let cli = Cli::new().await;
    let payload = cli.yaml(&["app", "list"]).await;
    assert_eq!(
        payload[0]["id"],
        serde_yaml::Value::String(CONTENT_ID.into())
    );
}

#[tokio::test]
async fn task_list_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["task", "list"]).await;
    assert_eq!(payload[0]["content_type"], "quarto-r");
}

#[tokio::test]
async fn app_toml_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "toml", CONTENT_ID]).await;
    assert_eq!(payload["content_id"], CONTENT_ID);
    assert!(
        payload["toml"]
            .as_str()
            .is_some_and(|t| t.contains("[content]"))
    );
}

#[tokio::test]
async fn app_instances_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "instances", CONTENT_ID]).await;
    assert_eq!(payload[0]["instance_id"], INSTANCE_ID);
}

/// The empty rendering is built inside the table closure, which `-F json` must skip.
#[tokio::test]
async fn app_instances_writes_json_alone_when_none_are_running() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["app", "instances", NO_INSTANCES_ID, "-F", "json"])
        .await;

    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let payload: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{stdout}"));

    assert_eq!(payload, json!([]));
    assert!(
        !stdout.contains("No instances found"),
        "the human rendering must not reach stdout:\n{stdout}"
    );
}

#[tokio::test]
async fn app_stop_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "stop", CONTENT_ID, INSTANCE_ID]).await;
    assert_eq!(payload["stopped"][0], INSTANCE_ID);
}

/// A stop that fails partway still has to report what it brought down.
#[tokio::test]
async fn app_stop_reports_the_instances_it_stopped_before_failing() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["app", "stop", PARTIAL_STOP_ID, "-F", "json"])
        .await;

    assert!(
        !output.status.success(),
        "a failed stop must exit non-zero, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let payload: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{stdout}"));

    assert_eq!(payload["stopped"], json!([STOPPABLE_INSTANCE]));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(STUCK_INSTANCE),
        "the error should name the instance that refused to stop"
    );
}

#[tokio::test]
async fn app_deployment_list_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "deployment", "list", CONTENT_ID]).await;
    assert_eq!(payload[0]["id"], DEPLOYMENT_ID);
}

#[tokio::test]
async fn app_deployment_get_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "deployment", "get", DEPLOYMENT_ID]).await;
    assert_eq!(payload["content_id"], CONTENT_ID);
}

#[tokio::test]
async fn app_env_vars_get_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["app", "env-vars", "get", CONTENT_ID]).await;
    assert_eq!(payload[0], "DATABASE_URL");
}

#[tokio::test]
async fn app_env_vars_set_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli
        .json(&[
            "app",
            "env-vars",
            "set",
            "DATABASE_URL=postgres://localhost",
            "-i",
            CONTENT_ID,
        ])
        .await;
    assert_eq!(payload[0], "DATABASE_URL");
}

#[tokio::test]
async fn app_env_vars_replace_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli
        .json(&[
            "app",
            "env-vars",
            "replace",
            "DATABASE_URL=postgres://localhost",
            "-i",
            CONTENT_ID,
            "-f",
        ])
        .await;
    assert_eq!(payload[0], "DATABASE_URL");
}

#[tokio::test]
async fn app_env_vars_delete_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli
        .json(&[
            "app",
            "env-vars",
            "delete",
            "DATABASE_URL",
            "-i",
            CONTENT_ID,
            "-f",
        ])
        .await;
    assert_eq!(payload, json!([]));
}

#[tokio::test]
async fn app_settings_writes_json_alone() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);
    let toml_path = project.path().join("_ricochet.toml");

    let payload = cli
        .json(&["app", "settings", "-p", toml_path.to_str().unwrap()])
        .await;
    assert_eq!(payload["content"]["name"], "local-app");
}

#[tokio::test]
async fn app_settings_update_writes_json_alone() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);
    let toml_path = project.path().join("_ricochet.toml");

    let payload = cli
        .json(&[
            "app",
            "settings",
            "update",
            "-p",
            toml_path.to_str().unwrap(),
            "-f",
        ])
        .await;
    assert_eq!(payload["content"]["name"], "local-app");
}

#[tokio::test]
async fn task_invoke_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["task", "invoke", CONTENT_ID]).await;
    assert_eq!(payload["id"], INVOCATION_ID);
}

#[tokio::test]
async fn task_invoke_reads_the_id_from_the_local_toml() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    let toml_path = project.path().join("_ricochet.toml");
    std::fs::write(
        &toml_path,
        format!(
            r#"[content]
id = "{CONTENT_ID}"
name = "local-task"
entrypoint = "task.R"
access_type = "external"
content_type = "r"

[language]
name = "r"
packages = "renv.lock"
"#
        ),
    )
    .expect("writing _ricochet.toml");

    let payload = cli
        .json(&["task", "invoke", "-p", toml_path.to_str().unwrap()])
        .await;
    assert_eq!(payload["id"], INVOCATION_ID);
}

#[tokio::test]
async fn task_invoke_wait_writes_the_finished_run_alone() {
    let cli = Cli::isolated().await;
    let payload = cli.json(&["task", "invoke", CONTENT_ID, "--wait"]).await;
    assert_eq!(payload["id"], INVOCATION_ID);
    assert_eq!(payload["status"], "success");
}

#[tokio::test]
async fn task_invoke_wait_fails_when_the_run_fails() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["task", "invoke", FAILING_TASK_ID, "--wait", "-F", "json"])
        .await;

    assert!(
        !output.status.success(),
        "a failed run must exit non-zero, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout still carries the run as JSON");
    assert_eq!(payload["status"], "failure");
}

#[tokio::test]
async fn task_invoke_wait_retries_a_server_fault() {
    let cli = Cli::isolated().await;
    let payload = cli.json(&["task", "invoke", FLAKY_TASK_ID, "--wait"]).await;
    assert_eq!(payload["status"], "success");
}

#[tokio::test]
async fn task_invoke_wait_names_the_run_it_lost() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["task", "invoke", UNREADABLE_TASK_ID, "--wait", "-F", "json"])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout must stay empty");
    assert!(
        stderr.contains(&format!(
            "ricochet task invocation get {UNREADABLE_TASK_ID} {UNREADABLE_INVOCATION_ID}"
        )),
        "{stderr}"
    );
}

#[tokio::test]
async fn task_invoke_follow_writes_one_json_object_per_log_line() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["task", "invoke", FOLLOWED_TASK_ID, "--follow", "-F", "json"])
        .await;
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    assert!(
        output.status.success(),
        "task invoke --follow failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(LOG_ID),
        "stderr does not name the run, so it cannot be looked up after Ctrl-C"
    );

    let records: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is JSON"))
        .collect();
    let (first, rest) = records.split_first().expect("stdout has records");
    let (last, logs) = rest
        .split_last()
        .expect("stdout ends with the finished run");
    assert_eq!(
        first,
        &json!({"event": "invoked", "id": LOG_ID, "content_id": FOLLOWED_TASK_ID})
    );
    assert_eq!(
        logs.iter()
            .map(|record| &record["line"])
            .collect::<Vec<_>>(),
        [
            "Execution environment: host",
            "{\"not\": \"json\"}",
            "restore complete"
        ]
    );
    assert_eq!(last["event"], "done");
    assert_eq!(last["id"], LOG_ID);
    assert_eq!(last["status"], "success");
    assert_eq!(last["started"], 1778106472);
}

#[tokio::test]
async fn task_invoke_follow_fails_when_the_run_fails() {
    let cli = Cli::new().await;
    let output = cli
        .run(&[
            "task",
            "invoke",
            FAILING_FOLLOWED_TASK_ID,
            "--follow",
            "-F",
            "json",
        ])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "task invoke --follow succeeded for a failed run"
    );
    assert!(
        stderr.contains("finished as failure"),
        "stderr does not report the failed run: {stderr}"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let last: serde_json::Value =
        serde_json::from_str(stdout.lines().last().expect("stdout has records"))
            .expect("the last stdout line is JSON");
    assert_eq!(last["event"], "done");
    assert_eq!(last["status"], "failure");
}

#[tokio::test]
async fn task_invoke_follow_ends_with_an_error_when_it_loses_the_run() {
    let cli = Cli::new().await;
    let output = cli
        .run(&[
            "task",
            "invoke",
            UNREADABLE_TASK_ID,
            "--follow",
            "-F",
            "json",
        ])
        .await;
    assert!(
        !output.status.success(),
        "task invoke --follow succeeded without reading the run"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let records: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is JSON"))
        .collect();
    let [invoked, error] = records.as_slice() else {
        panic!("expected an invoked and an error record: {stdout}");
    };
    assert_eq!(invoked["event"], "invoked");
    assert_eq!(error["event"], "error");
    assert_eq!(error["kind"], "auth");
    let message = error["message"].as_str().expect("the error has a message");
    assert!(
        message.contains(&format!(
            "ricochet task invocation get {UNREADABLE_TASK_ID} {UNREADABLE_INVOCATION_ID}"
        )),
        "{message}"
    );
}

#[tokio::test]
async fn task_invoke_follow_ends_with_an_error_without_a_task_id() {
    let cli = Cli::new().await;
    let missing = cli.home.path().join("missing").join("_ricochet.toml");
    let output = cli
        .run(&[
            "task",
            "invoke",
            "-p",
            missing.to_str().expect("the path is UTF-8"),
            "--follow",
            "-F",
            "json",
        ])
        .await;
    assert!(
        !output.status.success(),
        "task invoke --follow succeeded without a task ID"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let error: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout is one JSON record");
    assert_eq!(error["event"], "error");
    assert_eq!(error["kind"], "project");
}

#[tokio::test]
async fn task_invocation_get_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli
        .json(&["task", "invocation", "get", CONTENT_ID, INVOCATION_ID])
        .await;
    assert_eq!(payload["id"], INVOCATION_ID);
}

#[tokio::test]
async fn task_schedule_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli
        .json(&["task", "schedule", CONTENT_ID, "0 9 * * 1-5"])
        .await;
    assert_eq!(payload["schedule"], "0 9 * * 1-5");
}

#[tokio::test]
async fn deploy_writes_progress_events_ending_in_done() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);

    let events = cli.deployed_events(project.path()).await;

    assert_eq!(events[0]["event"], "bundling", "{events:?}");
    assert!(events[0]["files"].as_u64() > Some(0), "{events:?}");

    let uploads: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["event"] == "uploading")
        .collect();
    let last_upload = uploads.last().expect("an uploading event");
    assert_eq!(last_upload["bytes_sent"], last_upload["bytes_total"]);

    let done = events.last().expect("a done event");
    assert_eq!(done["event"], "done");
    assert_eq!(done["id"], CONTENT_ID);
    assert_eq!(done["deployment_id"], DEPLOYMENT_ID);
}

#[tokio::test]
async fn deploy_writes_yaml_alone() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);

    let payload = cli
        .yaml(&["deploy", project.path().to_str().unwrap()])
        .await;
    assert_eq!(payload["id"], CONTENT_ID);
    assert_eq!(payload["deployment_id"], DEPLOYMENT_ID);
}

#[tokio::test]
async fn deploy_follow_writes_the_log_between_the_upload_and_done() {
    let cli = Cli::new().await;
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);

    let (status, events) = cli
        .deploy_events(&[project.path().to_str().unwrap(), "--follow"])
        .await;
    assert!(status.success(), "deploy --follow failed: {events:?}");

    let (done, rest) = events.split_last().expect("deploy wrote events");
    assert_eq!(done["event"], "done");
    assert_eq!(done["deployment_id"], DEPLOYMENT_ID);
    let records = rest
        .iter()
        .skip_while(|event| event.get("event").is_some())
        .collect::<Vec<_>>();
    assert_eq!(
        records,
        [
            &json!({"line": "Execution environment: host", "timestamp": null, "stream": null}),
            &json!({
                "line": "{\"not\": \"json\"}",
                "timestamp": "2026-10-09T13:48:04.089522Z",
                "stream": "stdout"
            }),
            &json!({
                "line": "restore complete",
                "timestamp": "2026-10-09T13:48:06.64397Z",
                "stream": "stderr"
            }),
        ]
    );
}

/// Deploy with `--follow -F json` against a server that answers each read of the deployment with the next of `reads`.
async fn deploy_following_restore(reads: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let cli = Cli::new().await;
    let mut server = Server::new_async().await;
    // mockito serves each of these once, in order, before the settled deployment `mock_api` serves.
    for read in reads {
        server
            .mock(
                "GET",
                format!("/api/v0/content/deployments/{DEPLOYMENT_ID}").as_str(),
            )
            .with_status(200)
            .with_body(read.to_string())
            .create();
    }
    mock_api(&mut server);
    cli.use_server(&server.url());
    let project = TempDir::new().unwrap();
    write_project(project.path(), LOCAL_TOML);

    let (status, events) = cli
        .deploy_events(&[project.path().to_str().unwrap(), "--follow"])
        .await;
    assert!(status.success(), "deploy --follow failed: {events:?}");
    events
}

/// A deployment whose restore is `restore_state`, or settled when that is `null`.
fn deployment_restoring(restore_state: serde_json::Value) -> serde_json::Value {
    let mut deployment = deployment();
    if !restore_state.is_null() {
        deployment["status"] = "pending".into();
    }
    deployment["restore_state"] = restore_state;
    deployment
}

/// The names of the events between the upload and the end of the stream.
fn phase_names(events: &[serde_json::Value]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| event.get("event")?.as_str())
        .filter(|name| !["bundling", "uploading"].contains(name))
        .collect()
}

#[tokio::test]
async fn deploy_follow_reports_each_restore_phase_before_the_log() {
    let events = deploy_following_restore(&[
        deployment_restoring("queued".into()),
        deployment_restoring("restoring".into()),
    ])
    .await;

    assert_eq!(
        phase_names(&events),
        ["queued", "restoring", "done"],
        "{events:?}"
    );
    let restoring = events
        .iter()
        .position(|event| event["event"] == "restoring")
        .expect("a restoring event");
    assert_eq!(events[restoring + 1]["line"], "Execution environment: host");
}

#[tokio::test]
async fn deploy_follow_reports_a_restore_that_ended_before_it_was_read() {
    let events = deploy_following_restore(&[
        deployment_restoring("queued".into()),
        deployment_restoring(serde_json::Value::Null),
    ])
    .await;

    assert_eq!(
        phase_names(&events),
        ["queued", "restoring", "done"],
        "{events:?}"
    );
}

#[tokio::test]
async fn deploy_names_new_and_updated_apps_and_tasks() {
    let cli = Cli::new().await;
    for (content_type, kind, label, route) in [
        ("shiny", "app", "App:", "apps"),
        ("r", "task", "Task:", "tasks"),
    ] {
        for change in ["new", "updated"] {
            let project = TempDir::new().expect("creating project");
            let mut toml = LOCAL_TOML.replace(
                "content_type = \"shiny\"",
                &format!("content_type = \"{content_type}\""),
            );
            if change == "new" {
                toml = toml.replace(&format!("id = \"{CONTENT_ID}\"\n"), "");
            }
            write_project(project.path(), &toml);
            let output = cli
                .run(&["deploy", project.path().to_str().expect("project path")])
                .await;
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.starts_with(&format!(
                    "\nlocal-app ({change} {kind})\n  Path:       {}\n  Type:       ",
                    project.path().display()
                )),
                "{stderr}"
            );
            let base_url = cli.server_url();
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                format!(
                    "  {label:<12}{base_url}/{route}/{CONTENT_ID}/overview\n  Deployment: {base_url}/deployments/{DEPLOYMENT_ID}\n"
                )
            );
        }
    }
}

#[tokio::test]
async fn deploy_identifies_the_project_before_package_validation_fails() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);
    std::fs::remove_file(project.path().join("renv.lock")).expect("removing package file");
    let output = cli
        .run(&["deploy", project.path().to_str().expect("project path")])
        .await;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let heading = stderr
        .find("local-app (updated app)")
        .expect("named heading");
    let error = stderr
        .find("Required package file `renv.lock` not found")
        .expect("validation error");
    assert!(heading < error, "{stderr}");
}

#[tokio::test]
async fn deploy_uses_directory_name_when_configured_name_is_empty() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), &LOCAL_TOML.replace("local-app", ""));
    let output = cli
        .run(&["deploy", project.path().to_str().expect("project path")])
        .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let name = project
        .path()
        .file_name()
        .expect("directory name")
        .to_string_lossy();
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with(&format!("\n{name} (updated app)\n"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn deploy_uses_symlink_name_when_configured_name_is_empty() {
    let cli = Cli::new().await;
    let workspace = TempDir::new().expect("creating workspace");
    let target = workspace.path().join("app");
    let link = workspace.path().join("sales");
    std::fs::create_dir(&target).expect("creating project");
    write_project(&target, &LOCAL_TOML.replace("local-app", ""));
    std::os::unix::fs::symlink(&target, &link).expect("creating project symlink");

    let output = cli
        .run(&["deploy", link.to_str().expect("symlink path")])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "\nsales (updated app)\n  Path:       {}\n",
            link.display()
        )),
        "{stderr}"
    );
}

#[tokio::test]
async fn deploy_task_writes_yaml_alone() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(
        project.path(),
        &LOCAL_TOML.replace("content_type = \"shiny\"", "content_type = \"r\""),
    );
    let payload = cli
        .yaml(&["deploy", project.path().to_str().expect("project path")])
        .await;
    assert_eq!(payload["id"], CONTENT_ID);
    assert_eq!(payload["deployment_id"], DEPLOYMENT_ID);
}

#[tokio::test]
async fn deploy_server_engine_hint_keeps_json_stdout_clean() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(
        project.path(),
        &LOCAL_TOML
            .replace("content_type = \"shiny\"", "content_type = \"r-server\"")
            .replace("entrypoint = \"app.R\"", "entrypoint = \"_server.yml\""),
    );
    std::fs::write(project.path().join("_server.yml"), "engine: plumber2\n")
        .expect("writing server config");
    let events = cli.deployed_events(project.path()).await;
    let done = events.last().expect("a done event");
    assert_eq!(done["event"], "done");
    assert_eq!(done["id"], CONTENT_ID);
}

#[tokio::test]
async fn deploy_git_writes_a_done_event_alone() {
    let cli = Cli::new().await;
    let (status, events) = cli
        .deploy_events(&["--git", "https://github.com/org/repo"])
        .await;
    assert!(status.success(), "{events:?}");
    assert_eq!(events, [json!({"event": "done", "id": CONTENT_ID})]);
}

#[tokio::test]
async fn deploy_reports_a_rejected_upload_as_an_error_event() {
    let cli = Cli::new().await;
    let mut rejecting = Server::new_async().await;
    rejecting
        .mock("GET", "/api/v0/check_key")
        .with_status(200)
        .create();
    rejecting
        .mock("POST", "/api/v0/content/upload")
        .match_body(Matcher::Any)
        .with_status(422)
        .with_body("entrypoint not found")
        .create();
    cli.use_server(&rejecting.url());
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);

    let (status, events) = cli
        .deploy_events(&[project.path().to_str().expect("project path")])
        .await;
    assert!(!status.success());
    let error = events.last().expect("an error event");
    assert_eq!(error["event"], "error");
    assert_eq!(error["kind"], "rejected");
    assert_eq!(error["status"], 422);
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("entrypoint not found")),
        "{error}"
    );
}

#[tokio::test]
async fn deploy_reports_a_failing_credential_check_as_a_server_error_event() {
    let cli = Cli::new().await;
    let mut failing = Server::new_async().await;
    failing
        .mock("GET", "/api/v0/check_key")
        .with_status(503)
        .create();
    cli.use_server(&failing.url());
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);

    let (status, events) = cli
        .deploy_events(&[project.path().to_str().expect("project path")])
        .await;
    assert!(!status.success());
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["kind"], "server");
    assert_eq!(events[0]["status"], 503);
}

#[tokio::test]
async fn deploy_reports_an_invalid_public_key_as_a_server_error_event() {
    let cli = Cli::new().await;
    let mut misconfigured = Server::new_async().await;
    misconfigured
        .mock("GET", "/api/v0/check_key")
        .with_status(200)
        .create();
    misconfigured
        .mock("GET", "/api/v0/public-key")
        .with_status(200)
        .with_body("not a key")
        .create();
    cli.use_server(&misconfigured.url());
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);

    let (status, events) = cli
        .deploy_events(&[
            project.path().to_str().expect("project path"),
            "--env",
            "TOKEN=secret",
        ])
        .await;
    assert!(!status.success());
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["kind"], "server");
    assert!(events[0].get("status").is_none(), "{events:?}");
}

#[tokio::test]
async fn deploy_ends_in_done_when_the_new_id_cannot_be_recorded() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    let toml = LOCAL_TOML.replace(&format!("id = \"{CONTENT_ID}\"\n"), "");
    write_project(project.path(), &toml);

    // Swap `_ricochet.toml` for a directory while the upload is in flight, a write failure even root cannot bypass.
    let toml_path = project.path().join("_ricochet.toml");
    let set_aside = project.path().join("original.toml");
    let mut accepting = Server::new_async().await;
    accepting
        .mock("GET", "/api/v0/check_key")
        .with_status(200)
        .create();
    {
        let (toml_path, set_aside) = (toml_path.clone(), set_aside.clone());
        accepting
            .mock("POST", "/api/v0/content/upload")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body_from_request(move |_| {
                std::fs::rename(&toml_path, &set_aside).expect("setting _ricochet.toml aside");
                std::fs::create_dir(&toml_path).expect("blocking _ricochet.toml");
                json!({"id": CONTENT_ID, "deployment_id": DEPLOYMENT_ID})
                    .to_string()
                    .into()
            })
            .create();
    }
    cli.use_server(&accepting.url());

    let output = cli
        .run(&[
            "deploy",
            project.path().to_str().expect("project path"),
            "-F",
            "json",
        ])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    let done: serde_json::Value =
        serde_json::from_str(stdout.lines().last().expect("a done event")).expect("a JSON event");
    assert_eq!(done["event"], "done");
    assert_eq!(done["id"], CONTENT_ID);

    assert!(
        stderr.contains("could not record the ID")
            && stderr.contains(&format!("id = \"{CONTENT_ID}\"")),
        "{stderr}"
    );
    assert!(
        toml_path.is_dir(),
        "the ID was written over the blocked path"
    );
    assert_eq!(
        std::fs::read_to_string(&set_aside).expect("reading the original _ricochet.toml"),
        toml
    );
}

#[tokio::test]
async fn deploy_reports_a_local_problem_as_a_project_error_event() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);
    std::fs::remove_file(project.path().join("renv.lock")).expect("removing renv.lock");

    let (status, events) = cli
        .deploy_events(&[project.path().to_str().expect("project path")])
        .await;
    assert!(!status.success());
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["event"], "error");
    assert_eq!(events[0]["kind"], "project");
}

#[tokio::test]
async fn delete_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["delete", CONTENT_ID, "-f"]).await;
    assert_eq!(payload["id"], CONTENT_ID);
}

#[tokio::test]
async fn user_credentials_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["user", "credentials"]).await;
    assert_eq!(payload[0]["name"], "deploy-key");
}

#[tokio::test]
async fn config_writes_json_alone() {
    let cli = Cli::new().await;
    let payload = cli.json(&["config"]).await;
    assert!(payload["config_file"].as_str().is_some());
}

#[tokio::test]
async fn server_commands_write_json_alone() {
    let cli = Cli::new().await;

    let listed = cli.json(&["server", "list"]).await;
    assert!(listed.is_array());

    let added = cli
        .json(&["server", "add", "staging", "https://staging.example.com"])
        .await;
    assert_eq!(added["name"], "staging");

    let defaulted = cli.json(&["server", "set-default", "staging"]).await;
    assert_eq!(defaulted["default_server"], "staging");

    let removed = cli.json(&["server", "remove", "staging", "-f"]).await;
    assert_eq!(removed["name"], "staging");

    cli.json(&[
        "server",
        "add",
        "proxied",
        "https://proxied.example.com",
        "--proxy",
        "http://alice:secret@proxy.internal:3128",
        "--no-proxy",
        "localhost,.internal",
    ])
    .await;
    let listed = cli.json(&["server", "list"]).await;
    let proxied = listed
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["name"] == "proxied"))
        .expect("the proxied server is listed");
    assert_eq!(proxied["proxy"], "http://alice:***@proxy.internal:3128/");
}

#[tokio::test]
async fn login_and_logout_write_json_alone() {
    let cli = Cli::new().await;

    let logout = cli.json(&["logout"]).await;
    assert_eq!(logout["logged_out"], true);

    let login = cli.json(&["login", "-k", "rico_testkey123456"]).await;
    assert_eq!(login["server"], "test");
    assert_eq!(login["api_key"], "rico_tes...3456");
}

#[tokio::test]
async fn debug_logs_to_stderr_and_keeps_json_stdout_clean() {
    let cli = Cli::new().await;
    let debug_event = "api key check responded";

    let output = cli.run(&["login", "--debug", "-F", "json"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "login --debug failed: {stderr}");
    assert!(
        stderr.contains(debug_event),
        "--debug wrote no debug event to stderr:\n{stderr}"
    );
    let login: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout is JSON alone");
    assert_eq!(login["server"], "test");

    let output = cli.run(&["login", "-F", "json"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "login failed: {stderr}");
    assert!(
        !stderr.contains(debug_event),
        "debug event written without --debug:\n{stderr}"
    );
}

/// `deploy --dry-run` reads only the directory, so it works before `ricochet login`.
#[tokio::test]
async fn init_writes_the_item_alone() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    std::fs::write(project.path().join("app.R"), "").expect("writing app.R");

    let payload = cli
        .json(&[
            "init",
            project.path().to_str().expect("project path"),
            "--content-type",
            "shiny",
            "--entrypoint",
            "app.R",
            "--name",
            "Dashboard",
            "--access-type",
            "private",
        ])
        .await;
    assert_eq!(payload["content"]["name"], "Dashboard");
    assert_eq!(payload["content"]["content_type"], "shiny");
}

#[tokio::test]
async fn deploy_dry_run_reports_each_file_without_a_server() {
    let home = TempDir::new().expect("creating a temporary home");
    let project = TempDir::new().expect("creating a project directory");
    write_project(
        project.path(),
        &LOCAL_TOML.replace("[language]", "exclude = [\"data/**\"]\n\n[language]"),
    );
    std::fs::create_dir_all(project.path().join("data")).expect("creating data/");
    std::fs::write(project.path().join("data").join("big.parquet"), "rows")
        .expect("writing data/big.parquet");
    std::fs::create_dir_all(project.path().join(".renv")).expect("creating .renv/");
    std::fs::write(project.path().join(".renv").join("activate.R"), "")
        .expect("writing .renv/activate.R");

    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_ricochet"))
        .args(["deploy", "--dry-run", "-F", "json"])
        .arg(project.path())
        .env("HOME", home.path())
        .env_remove("RICOCHET_SERVER")
        .env_remove("RICOCHET_API_KEY")
        .env("RICOCHET_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .output()
        .await
        .expect("running the ricochet binary");
    assert!(
        output.status.success(),
        "deploy --dry-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout carries JSON alone");
    let verdict = |path: &str| {
        report["files"]
            .as_array()
            .expect("files is an array")
            .iter()
            .find(|file| {
                file["path"]
                    .as_str()
                    .map(|p| p.replace('\\', "/"))
                    .as_deref()
                    == Some(path)
            })
            .unwrap_or_else(|| panic!("{path} is missing from {report}"))
            .clone()
    };

    assert_eq!(verdict("app.R")["included"], true);
    assert!(verdict("app.R").get("reason").is_none());
    assert_eq!(verdict("data/big.parquet")["included"], false);
    assert_eq!(verdict("data/big.parquet")["reason"], "exclude:data/**");
    assert_eq!(verdict("data/big.parquet")["size"], 4);
    assert_eq!(verdict(".renv/activate.R")["reason"], "always-excluded");
}

#[tokio::test]
async fn login_without_browser_reads_the_key_from_stdin() {
    let cli = Cli::new().await;
    cli.json(&["logout"]).await;

    let output = cli
        .run_with_stdin(
            &["login", "--no-browser", "-F", "json"],
            "rico_pastedkey123456\n",
        )
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "login failed: {stderr}");
    assert!(
        stderr.contains("/credentials"),
        "credentials page not shown: {stderr}"
    );

    let login: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout is JSON alone");
    assert_eq!(login["server"], "test");
    assert_eq!(login["api_key"], "rico_pas...3456");
}

#[tokio::test]
async fn login_without_browser_rejects_empty_stdin() {
    let cli = Cli::new().await;
    cli.json(&["logout"]).await;

    let output = cli.run_with_stdin(&["login", "--no-browser"], "").await;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("No API key was provided on stdin"));
}

#[tokio::test]
async fn log_writes_one_json_object_per_line() {
    let cli = Cli::new().await;
    let output = cli.run(&["log", LOG_ID, "-F", "json"]).await;
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    assert!(
        output.status.success(),
        "log failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is JSON"))
        .collect();
    assert_eq!(
        lines,
        [
            json!({"line": "Execution environment: host", "timestamp": null, "stream": null}),
            json!({
                "line": "{\"not\": \"json\"}",
                "timestamp": "2026-10-09T13:48:04.089522Z",
                "stream": "stdout"
            }),
            json!({
                "line": "restore complete",
                "timestamp": "2026-10-09T13:48:06.64397Z",
                "stream": "stderr"
            }),
        ]
    );
}

#[tokio::test]
async fn log_deployment_writes_each_restore_log_as_json_lines() {
    let cli = Cli::new().await;
    let output = cli
        .run(&["log", "--deployment", DEPLOYMENT_ID, "-F", "json"])
        .await;
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    assert!(
        output.status.success(),
        "log --deployment failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<String> = stdout
        .lines()
        .map(|line| {
            let record: serde_json::Value =
                serde_json::from_str(line).expect("each stdout line is JSON");
            record["line"]
                .as_str()
                .expect("each record has a line")
                .to_string()
        })
        .collect();
    assert_eq!(
        lines,
        [
            "Execution environment: host",
            "{\"not\": \"json\"}",
            "restore complete"
        ]
    );
}

#[tokio::test]
async fn log_deployment_reports_an_unknown_deployment_as_not_found() {
    let cli = Cli::new().await;
    let mut server = Server::new_async().await;
    for path in [
        format!("/api/v0/content/deployments/{DEPLOYMENT_ID}/logs"),
        format!("/api/v0/content/deployments/{DEPLOYMENT_ID}"),
    ] {
        server
            .mock("GET", path.as_str())
            .with_status(404)
            .with_body("deployment not found")
            .create();
    }
    cli.use_server(&server.url());

    let output = cli
        .run(&["log", "--deployment", DEPLOYMENT_ID, "-F", "json"])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout is not empty");
    assert!(stderr.contains("deployment not found"), "{stderr}");
    assert!(!stderr.contains("Update the server"), "{stderr}");
}

#[tokio::test]
async fn log_writes_one_yaml_document_per_line() {
    let cli = Cli::new().await;
    let output = cli.run(&["log", LOG_ID, "-F", "yaml"]).await;
    let stdout = String::from_utf8(output.stdout).expect("stdout is valid UTF-8");
    assert!(
        output.status.success(),
        "log failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<String> = serde_yaml::Deserializer::from_str(&stdout)
        .map(|document| {
            let record = serde_yaml::Value::deserialize(document).expect("each document is YAML");
            record["line"]
                .as_str()
                .expect("each record has a line")
                .to_string()
        })
        .collect();
    assert_eq!(
        lines,
        [
            "Execution environment: host",
            "{\"not\": \"json\"}",
            "restore complete"
        ]
    );
}

#[tokio::test]
async fn a_redeploy_warns_about_settings_it_does_not_apply() {
    let cli = Cli::new().await;
    let project = TempDir::new().expect("creating project");
    write_project(project.path(), LOCAL_TOML);

    let output = cli
        .run(&["deploy", project.path().to_str().expect("project path")])
        .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    for expected in [
        "content.name  remote-app → local-app",
        "ricochet deploy --update-settings",
        "ricochet app settings update",
    ] {
        assert!(
            stderr.contains(expected),
            "missing {expected:?} in {stderr}"
        );
    }
}

const SHINYAPPS_MANIFEST: &str = r#"{
  "platform": "4.4.1",
  "metadata": {"appmode": "shiny"},
  "packages": {
    "shiny": {
      "Source": "CRAN",
      "Repository": "https://cloud.r-project.org",
      "description": {"Package": "shiny", "Version": "1.9.1"}
    }
  }
}"#;

/// A shinyapps.io bundle archive holding a Shiny app.
fn shinyapps_bundle() -> Vec<u8> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (path, contents) in [
        ("manifest.json", SHINYAPPS_MANIFEST),
        ("app.R", "shiny::shinyApp(ui, server)"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, path, contents.as_bytes())
            .expect("appending to the bundle");
    }
    archive
        .into_inner()
        .expect("finishing the bundle")
        .finish()
        .expect("compressing the bundle")
}

/// A shinyapps.io API with one public application whose bundle download redirects to storage.
async fn mock_shinyapps() -> ServerGuard {
    let mut server = Server::new_async().await;
    server
        .mock("GET", "/v1/accounts/")
        .match_query(Matcher::Any)
        .match_header("x-auth-token", "TOKEN")
        .match_header("x-auth-signature", Matcher::Regex("; version=1$".into()))
        .with_header("content-type", "application/json")
        .with_body(r#"{"accounts":[{"id":11,"name":"acme"}],"count":1,"total":1}"#)
        .create();
    server
        .mock("GET", "/v1/applications/")
        .match_query(Matcher::Regex("filter=account_id%3A11".into()))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "applications": [{
                    "id": 7,
                    "name": "sales",
                    "url": "https://acme.shinyapps.io/sales/",
                    "status": "running",
                    "deployment": {
                        "image": {"bundle_id": 42, "bundle": {"id": 42}},
                        "properties": {"application.visibility": "public"}
                    }
                }],
                "count": 1,
                "total": 1
            })
            .to_string(),
        )
        .create();
    server
        .mock("GET", "/v1/bundles/42/download")
        .with_status(302)
        .with_header("location", "/storage/bundle-42.tar.gz")
        .create();
    server
        .mock("GET", "/storage/bundle-42.tar.gz")
        .match_header("x-auth-token", Matcher::Missing)
        .with_body(shinyapps_bundle())
        .create();
    server
}

#[tokio::test]
async fn migrate_shinyapps_list_writes_json_alone() {
    let shinyapps = mock_shinyapps().await;
    let cli = Cli::new().await;
    let secret = base64_secret();
    let apps = cli
        .json(&[
            "migrate",
            "shinyapps",
            "list",
            "--token",
            "TOKEN",
            "--secret",
            &secret,
            "--api-url",
            &shinyapps.url(),
        ])
        .await;
    assert_eq!(apps[0]["name"], "sales");
}

#[tokio::test]
async fn migrate_shinyapps_pull_writes_json_alone() {
    let shinyapps = mock_shinyapps().await;
    let cli = Cli::new().await;
    let out = TempDir::new().expect("creating the output directory");
    let secret = base64_secret();
    let output = cli
        .run(&[
            "migrate",
            "shinyapps",
            "pull",
            "sales",
            "-o",
            out.path().to_str().expect("out path"),
            "--token",
            "TOKEN",
            "--secret",
            &secret,
            "--api-url",
            &shinyapps.url(),
            "-F",
            "json",
        ])
        .await;
    let migration: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("pull did not write JSON alone to stdout ({e})"));
    assert!(output.status.success(), "pull failed: {migration}");
    assert_eq!(migration["failed"], json!([]), "{migration}");
    assert_eq!(migration["migrated"][0]["name"], "sales");
    assert_eq!(migration["migrated"][0]["access_type"], "external");
    let toml = std::fs::read_to_string(out.path().join("sales").join("_ricochet.toml"))
        .expect("reading the migrated _ricochet.toml");
    assert!(toml.contains("content_type = \"shiny\""), "{toml}");
    assert!(out.path().join("sales").join("renv.lock").exists());
}

#[tokio::test]
async fn migrate_shinyapps_convert_writes_json_alone() {
    let cli = Cli::new().await;
    let bundle = TempDir::new().expect("creating the bundle directory");
    std::fs::write(bundle.path().join("manifest.json"), SHINYAPPS_MANIFEST)
        .expect("writing manifest.json");
    std::fs::write(bundle.path().join("app.R"), "shiny::shinyApp(ui, server)")
        .expect("writing app.R");
    let item = cli
        .json(&[
            "migrate",
            "shinyapps",
            "convert",
            bundle.path().to_str().expect("bundle path"),
            "--name",
            "sales",
        ])
        .await;
    assert_eq!(item["content_type"], "shiny");
    assert_eq!(item["access_type"], "private");
}

fn base64_secret() -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode("secret")
}
