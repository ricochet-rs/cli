use mockito::{Matcher, Server};
use ricochet_cli::OutputFormat;
use ricochet_cli::config::{Config, ServerConfig};
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use url::Url;

const TEST_PUB_PEM: &str = "-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEAr1XuDE4bFt7TnYqAtiRQ9RvC2sG3s8N8zUsCvhM+mZD7mGTN47bk
vYxKvp5ShVnM/6XZeCfRQA2TKXnf6dWsRgcZcBMufKHfN9VLNxawLMKHddceHlLA
rFTwsPE9rU9p5p5uA6zhUnZk/skzWumqZw9WK7Lztbh6fhX9UMYXvaBzCFF1nfTM
kGl7YkRcwfL4p+1oa7uGFYaRxvBKv6q9/hm7W9Em7H0g4+icc85wkvlzJrghKakp
5wDkaY8XmSGSiOZr0U8/fPBC4SASPuT5Hy17zZwu7SEYW31JYnRvFoo8bF8N3QxT
WigXLNxbQJjhAq7Y6mU8h7yF2zWMbFGMqwIDAQAB
-----END RSA PUBLIC KEY-----
";

#[cfg(test)]
mod deploy_tests {
    use super::*;

    /// Create a multi-server config for testing --server parameter
    fn create_multi_server_config(prod_url: &str, staging_url: &str) -> Config {
        let mut servers = HashMap::new();
        servers.insert(
            "prod".to_string(),
            ServerConfig {
                url: Url::parse(prod_url).unwrap(),
                api_key: Some("prod_api_key".to_string()),
                proxy: None,
            },
        );
        servers.insert(
            "staging".to_string(),
            ServerConfig {
                url: Url::parse(staging_url).unwrap(),
                api_key: Some("staging_api_key".to_string()),
                proxy: None,
            },
        );
        Config {
            server: None,
            api_key: None,
            servers,
            default_server: Some("prod".to_string()),
            default_format: Some("table".to_string()),
            skip_update_check: None,
        }
    }

    fn mock_check_key(server: &mut Server) -> mockito::Mock {
        server
            .mock("GET", "/api/v0/check_key")
            .match_header("authorization", Matcher::Regex("Key .*".to_string()))
            .with_status(200)
            .create()
    }

    fn mock_public_key(server: &mut Server) -> mockito::Mock {
        server
            .mock("GET", "/api/v0/public-key")
            .with_status(200)
            .with_header("content-type", "application/x-pem-file")
            .with_body(TEST_PUB_PEM)
            .create()
    }

    fn create_test_project(dir: &Path, content_id: Option<&str>) -> std::io::Result<()> {
        // Create _ricochet.toml
        let toml_content = if let Some(id) = content_id {
            format!(
                r#"[content]
id = "{}"
name = "test-app"
content_type = "shiny"
entrypoint = "app.R"
access_type = "private"

[language]
name = "r"
packages = "renv.lock"
"#,
                id
            )
        } else {
            r#"[content]
content_type = "shiny"
name = "test-app"
entrypoint = "app.R"
access_type = "private"

[language]
name = "r"
packages = "renv.lock"
"#
            .to_string()
        };
        fs::write(dir.join("_ricochet.toml"), toml_content)?;

        // Create renv.lock so pre-flight check passes
        fs::write(dir.join("renv.lock"), r#"{"R":{},"Packages":{}}"#)?;

        // Create a sample app.R file
        fs::write(
            dir.join("app.R"),
            r#"library(shiny)
ui <- fluidPage(titlePanel("Test"))
server <- function(input, output) {}
shinyApp(ui = ui, server = server)"#,
        )?;

        Ok(())
    }

    #[tokio::test]
    async fn test_deploy_new_content() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create mock server
        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        // Mock the server response for new content deployment
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Any) // Multipart form data
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        // Create test config
        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        // Run deploy command
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        };

        assert!(result.is_ok());

        // Check that _ricochet.toml was updated with the content ID
        let updated_toml = fs::read_to_string(project_path.join("_ricochet.toml")).unwrap();
        assert!(updated_toml.contains("01JZA237920RN65T2XHCCV7296"));
    }

    #[tokio::test]
    async fn test_deploy_existing_content() {
        // Create a temporary directory for test project with existing content ID
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        let existing_id = "01JZA237920RN65T2XHCCV7296";
        create_test_project(project_path, Some(existing_id)).unwrap();

        // Create mock server
        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        // Mock the server response for updating existing content
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Any) // Should contain id field
            .with_status(200)
            .with_body(
                json!({
                    "id": existing_id,
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        // Create test config
        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        // Run deploy command
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        };

        assert!(result.is_ok());

        // Check that _ricochet.toml still contains the same content ID
        let updated_toml = fs::read_to_string(project_path.join("_ricochet.toml")).unwrap();
        assert!(updated_toml.contains(existing_id));
    }

    #[tokio::test]
    async fn test_deploy_missing_toml() {
        // Create a temporary directory without _ricochet.toml
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        // Create test config
        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        dbg!(&result);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("No _ricochet.toml")
        );
    }

    #[tokio::test]
    async fn test_deploy_invalid_toml() {
        // Create a temporary directory with invalid _ricochet.toml
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();

        // Create invalid TOML (missing content section)
        fs::write(
            project_path.join("_ricochet.toml"),
            r#"[invalid]
key = "value"
"#,
        )
        .unwrap();

        // Create mock server (not used but needed for config)
        let server = Server::new_async().await;

        // Create test config
        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        // Run deploy command - should fail
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_deploy_api_key_error() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create mock server
        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        // Mock the server response with 403 error
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key invalid_key")
            .with_status(403)
            .with_body(json!({"error": "Invalid API key"}).to_string())
            .create();

        // Create test config with invalid key
        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("invalid_key".to_string()),
        );

        // Run deploy command - should fail
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());

        let error_msg = result.unwrap_err().to_string();
        assert!(
            error_msg.contains("Authentication failed") || error_msg.contains("Invalid API key")
        );
    }

    #[tokio::test]
    async fn test_deploy_multipart_form_structure() {
        // This test verifies the multipart form structure matches the R function
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();

        // Test new deployment (should include 'bundle' and 'config' fields)
        create_test_project(project_path, None).unwrap();

        // Create mock server
        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="bundle""#.to_string(),
            ))
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="config""#.to_string(),
            ))
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        };

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_update_multipart_form_structure() {
        // This test verifies the multipart form for updates (should include 'bundle' and 'id' fields)
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        let existing_id = "01JZA237920RN65T2XHCCV7296";

        create_test_project(project_path, Some(existing_id)).unwrap();

        // Create mock server
        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="bundle""#.to_string(),
            ))
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="id""#.to_string(),
            ))
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="config""#.to_string(),
            ))
            .with_status(200)
            .with_body(
                json!({
                    "id": existing_id,
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_update_always_sends_config() {
        // Regression: config field must be included even when updating existing content (content_id is set).
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        let existing_id = "01JZA237920RN65T2XHCCV7296";
        create_test_project(project_path, Some(existing_id)).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        // The mock requires the config part to be present; if it's absent mockito won't match
        // and the request returns 501, causing the test to fail.
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Regex(
                r#"Content-Disposition: form-data; name="config""#.to_string(),
            ))
            .with_status(200)
            .with_body(
                json!({
                    "id": existing_id,
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        }

        assert!(result.is_ok());
    }

    // ==================== Deploy with --server parameter tests ====================

    #[tokio::test]
    async fn test_deploy_with_server_by_name() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create mock server for staging
        let mut staging_server = Server::new_async().await;
        let _ck = mock_check_key(&mut staging_server);

        // Mock the staging server response
        let _m = staging_server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key staging_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        // Create multi-server config - prod is default, staging is the mock server
        let config = create_multi_server_config(
            "https://prod.example.com", // prod URL (not used in this test)
            &staging_server.url(),      // staging URL (mock server)
        );

        // Deploy with --server staging
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            Some("staging"), // Use staging server
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        }

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_with_server_by_url() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create mock server
        let mut mock_server = Server::new_async().await;
        let _ck = mock_check_key(&mut mock_server);
        let mock_url = mock_server.url();

        // Create config with mock server URL as staging
        let config = create_multi_server_config("https://prod.example.com", &mock_url);

        // Mock the server response
        let _m = mock_server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key staging_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        // Deploy with --server <URL> (matching staging URL)
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            Some(&mock_url), // Use URL directly
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        }

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_uses_default_server_when_none_specified() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create mock server for prod (the default)
        let mut prod_server = Server::new_async().await;
        let _ck = mock_check_key(&mut prod_server);

        // Mock the prod server response
        let _m = prod_server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key prod_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-content",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        // Create multi-server config with prod as mock server and default
        let config = create_multi_server_config(
            &prod_server.url(),            // prod URL (mock server)
            "https://staging.example.com", // staging URL
        );

        // Deploy without specifying --server (should use default = prod)
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None, // No server specified, should use default
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        }

        assert!(result.is_ok());
    }

    // ==================== Package file existence checks ====================

    fn create_julia_project(dir: &Path) -> std::io::Result<()> {
        fs::write(
            dir.join("_ricochet.toml"),
            r#"[content]
content_type = "julia"
name = "test-app"
entrypoint = "app.jl"
access_type = "private"

[language]
name = "julia"
packages = "Manifest.toml"
"#,
        )
    }

    fn create_python_project(dir: &Path) -> std::io::Result<()> {
        fs::write(
            dir.join("_ricochet.toml"),
            r#"[content]
content_type = "python"
name = "test-app"
entrypoint = "app.py"
access_type = "private"

[language]
name = "python"
packages = "uv.lock"
"#,
        )
    }

    #[tokio::test]
    async fn test_deploy_julia_without_manifest_toml() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_julia_project(project_path).unwrap();
        // Intentionally do NOT create Manifest.toml

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("Manifest.toml"),
            "Error should mention Manifest.toml"
        );
    }

    #[tokio::test]
    async fn test_deploy_r_without_renv_lock() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();

        fs::write(
            project_path.join("_ricochet.toml"),
            r#"[content]
content_type = "shiny"
name = "test-app"
entrypoint = "app.R"
access_type = "private"

[language]
name = "r"
packages = "renv.lock"
"#,
        )
        .unwrap();
        // Intentionally do NOT create renv.lock

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("renv.lock"),
            "Error should mention renv.lock"
        );
    }

    #[tokio::test]
    async fn test_deploy_python_without_uv_lock_and_python_version() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_python_project(project_path).unwrap();
        // Intentionally do NOT create uv.lock or .python-version

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("uv.lock"),
            "Error should mention uv.lock"
        );
    }

    #[tokio::test]
    async fn test_deploy_python_without_python_version() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_python_project(project_path).unwrap();
        // Create uv.lock but NOT .python-version
        fs::write(project_path.join("uv.lock"), "").unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains(".python-version"),
            "Error should mention .python-version"
        );
    }

    #[tokio::test]
    async fn test_deploy_julia_with_manifest_toml() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_julia_project(project_path).unwrap();
        fs::write(project_path.join("Manifest.toml"), "").unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-app",
                    "content_type": "julia",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_r_with_renv_lock() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();

        fs::write(
            project_path.join("_ricochet.toml"),
            r#"[content]
content_type = "shiny"
name = "test-app"
entrypoint = "app.R"
access_type = "private"

[language]
name = "r"
packages = "renv.lock"
"#,
        )
        .unwrap();
        fs::write(project_path.join("renv.lock"), "").unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-app",
                    "content_type": "shiny",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_python_with_uv_lock_and_python_version() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_python_project(project_path).unwrap();
        fs::write(project_path.join("uv.lock"), "").unwrap();
        fs::write(project_path.join(".python-version"), "3.12").unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_header("authorization", "Key test_api_key")
            .match_body(Matcher::Any)
            .with_status(200)
            .with_body(
                json!({
                    "id": "01JZA237920RN65T2XHCCV7296",
                    "name": "test-app",
                    "content_type": "python",
                    "status": "deployed"
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_with_nonexistent_server_fails() {
        // Create a temporary directory for test project
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        // Create config with some servers
        let config =
            create_multi_server_config("https://prod.example.com", "https://staging.example.com");

        // Deploy with --server that doesn't exist
        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            Some("nonexistent"),
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
        let error_msg = result.unwrap_err().to_string();
        assert!(error_msg.contains("not found") || error_msg.contains("nonexistent"));
    }

    // ==================== Deploy --env tests ====================

    #[tokio::test]
    async fn test_deploy_new_content_with_env_sends_env_vars_field() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _pk = mock_public_key(&mut server);
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_body(Matcher::Regex("name=\"env_vars\"".to_string()))
            .with_status(200)
            .with_body(json!({"id": "01JZA237920RN65T2XHCCV7296"}).to_string())
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            vec!["SECRET=shh".to_string()],
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        if let Err(e) = &result {
            dbg!(&e);
        }
        assert!(result.is_ok());
        _m.assert(); // body matcher confirms the env_vars part was present
    }

    #[tokio::test]
    async fn test_deploy_without_env_omits_env_vars_field() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, None).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        // No public-key mock: if deploy fetches it without --env, the test fails.
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .match_body(Matcher::AllOf(vec![Matcher::Regex(
                "name=\"bundle\"".to_string(),
            )]))
            .with_status(200)
            .with_body(json!({"id": "01JZA237920RN65T2XHCCV7296"}).to_string())
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_deploy_existing_with_env_surfaces_first_deploy_error() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        let existing_id = "01JZA237920RN65T2XHCCV7296";
        create_test_project(project_path, Some(existing_id)).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _pk = mock_public_key(&mut server);
        let _m = server
            .mock("POST", "/api/v0/content/upload")
            .with_status(400)
            .with_body(
                json!({"error": "Environment variables can only be set in the first deployment."})
                    .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );

        let result = ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            vec!["SECRET=shh".to_string()],
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Table,
            false,
        )
        .await;

        assert!(result.is_err());
    }

    const DEPLOYMENT_ID: &str = "01KQZPF4Y5SRHES967VZEYY765";
    const LOG_ID: &str = "01KQZPF4Y5SRHES967VZEYY766";

    /// Deploy a new project with `--follow` against a server whose deployment ends as `status`.
    ///
    /// `upload` is the body the upload answers with and `logs_status` the status of the deployment logs route.
    async fn deploy_and_follow(
        upload: serde_json::Value,
        logs_status: usize,
        status: &str,
    ) -> anyhow::Result<()> {
        let temp_dir = TempDir::new().unwrap();
        create_test_project(temp_dir.path(), None).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _upload = server
            .mock("POST", "/api/v0/content/upload")
            .with_status(200)
            .with_body(upload.to_string())
            .create();
        let _logs = server
            .mock(
                "GET",
                format!("/api/v0/content/deployments/{DEPLOYMENT_ID}/logs").as_str(),
            )
            .with_status(logs_status)
            .with_body(json!({"log_ids": [LOG_ID]}).to_string())
            .create();
        let _log = server
            .mock("GET", format!("/api/v0/content/logs/{LOG_ID}").as_str())
            .with_status(200)
            .with_body("restore finished")
            .create();
        let _deployment = server
            .mock(
                "GET",
                format!("/api/v0/content/deployments/{DEPLOYMENT_ID}").as_str(),
            )
            .with_status(200)
            .with_body(
                json!({
                    "id": DEPLOYMENT_ID,
                    "content_id": "01JZA237920RN65T2XHCCV7296",
                    "deployed_at": 1778106471,
                    "status": status,
                    "deployed_by": "344509059241640593",
                    "ip_address": "127.0.0.1",
                    "requested_ver": null,
                    "matched_ver": null,
                    "git_hash": null
                })
                .to_string(),
            )
            .create();

        let config = ricochet_cli::config::Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );
        ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            temp_dir.path().to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::FollowLogs(None),
            ricochet_cli::item::settings::SettingsSync::Warn,
            OutputFormat::Json,
            false,
        )
        .await
    }

    fn upload_with_deployment() -> serde_json::Value {
        json!({"id": "01JZA237920RN65T2XHCCV7296", "deployment_id": DEPLOYMENT_ID, "content_type": "shiny"})
    }

    #[tokio::test]
    async fn follow_succeeds_when_the_deployment_succeeds() {
        let result = deploy_and_follow(upload_with_deployment(), 200, "success").await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn follow_fails_when_the_deployment_fails() {
        let error = deploy_and_follow(upload_with_deployment(), 200, "failure")
            .await
            .expect_err("a failed deployment fails the follow");
        assert!(
            error.to_string().contains("finished with status Failure"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn follow_asks_for_a_server_update_when_the_logs_route_is_missing() {
        let error = deploy_and_follow(upload_with_deployment(), 404, "success")
            .await
            .expect_err("an old server cannot be followed");
        assert!(error.to_string().contains("Update the server"), "{error}");
    }

    #[tokio::test]
    async fn follow_asks_for_a_server_update_without_a_deployment_id() {
        let upload = json!({"id": "01JZA237920RN65T2XHCCV7296", "content_type": "shiny"});
        let error = deploy_and_follow(upload, 200, "success")
            .await
            .expect_err("an upload without a deployment ID cannot be followed");
        assert!(
            error.to_string().contains("did not return a deployment ID"),
            "{error}"
        );
    }

    const SETTINGS_ID: &str = "01JZA237920RN65T2XHCCV7296";

    fn settings_toml(min_instances: u32) -> String {
        format!(
            r#"[content]
id = "{SETTINGS_ID}"
name = "test-app"
content_type = "shiny"
entrypoint = "app.R"
access_type = "private"

[language]
name = "r"
packages = "renv.lock"

[serve]
min_instances = {min_instances}
max_instances = 5
spawn_threshold = 80
max_connections = 10
"#
        )
    }

    /// Redeploy a project whose `_ricochet.toml` sets `local_min` against an item the server holds at `remote_min`.
    async fn redeploy_with_settings(
        local_min: u32,
        remote_min: u32,
        settings: ricochet_cli::item::settings::SettingsSync,
        expected_patches: usize,
    ) {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, Some(SETTINGS_ID)).unwrap();
        fs::write(
            project_path.join("_ricochet.toml"),
            settings_toml(local_min),
        )
        .unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _upload = server
            .mock("POST", "/api/v0/content/upload")
            .with_status(200)
            .with_body(json!({"id": SETTINGS_ID}).to_string())
            .create();
        let toml = server
            .mock(
                "GET",
                format!("/api/v0/content/{SETTINGS_ID}/toml").as_str(),
            )
            .with_status(200)
            .with_header("content-type", "application/toml")
            .with_body(settings_toml(remote_min))
            .expect(1)
            .create();
        let patch = server
            .mock(
                "PATCH",
                format!("/api/v0/content/{SETTINGS_ID}/settings").as_str(),
            )
            .match_body(Matcher::Json(
                json!({"serve": {"min_instances": local_min}}),
            ))
            .with_status(200)
            .expect(expected_patches)
            .create();

        let config = Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );
        ricochet_cli::commands::deploy::deploy(
            &config,
            None,
            project_path.to_path_buf(),
            None,
            None,
            Vec::new(),
            ricochet_cli::commands::deploy::AfterUpload::Exit,
            settings,
            OutputFormat::Table,
            false,
        )
        .await
        .unwrap();

        toml.assert();
        patch.assert();
    }

    #[tokio::test]
    async fn a_redeploy_reports_changed_settings_without_applying_them() {
        redeploy_with_settings(2, 0, ricochet_cli::item::settings::SettingsSync::Warn, 0).await;
    }

    #[tokio::test]
    async fn a_redeploy_with_update_settings_applies_changed_settings() {
        redeploy_with_settings(2, 0, ricochet_cli::item::settings::SettingsSync::Apply, 1).await;
    }

    #[tokio::test]
    async fn a_redeploy_with_update_settings_sends_nothing_when_settings_match() {
        redeploy_with_settings(2, 2, ricochet_cli::item::settings::SettingsSync::Apply, 0).await;
    }

    #[tokio::test]
    async fn a_redeploy_with_update_settings_fails_when_the_settings_cannot_be_read() {
        let temp_dir = TempDir::new().unwrap();
        let project_path = temp_dir.path();
        create_test_project(project_path, Some(SETTINGS_ID)).unwrap();

        let mut server = Server::new_async().await;
        let _ck = mock_check_key(&mut server);
        let _upload = server
            .mock("POST", "/api/v0/content/upload")
            .with_status(200)
            .with_body(json!({"id": SETTINGS_ID}).to_string())
            .create();
        let _toml = server
            .mock(
                "GET",
                format!("/api/v0/content/{SETTINGS_ID}/toml").as_str(),
            )
            .with_status(500)
            .create();

        let config = Config::for_test(
            Url::parse(&server.url()).unwrap(),
            Some("test_api_key".to_string()),
        );
        let deploy = |settings| {
            ricochet_cli::commands::deploy::deploy(
                &config,
                None,
                project_path.to_path_buf(),
                None,
                None,
                Vec::new(),
                ricochet_cli::commands::deploy::AfterUpload::Exit,
                settings,
                OutputFormat::Table,
                false,
            )
        };

        deploy(ricochet_cli::item::settings::SettingsSync::Warn)
            .await
            .unwrap();
        let err = deploy(ricochet_cli::item::settings::SettingsSync::Apply)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("Could not read the item's settings"),
            "{err}"
        );
    }
}
