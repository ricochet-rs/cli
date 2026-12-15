#[cfg(test)]
mod tests {
    use crate::config::Config;
    use std::env;
    use tempfile::TempDir;

    /// Helper to set up test environment with proper config directory
    fn setup_test_env() -> (std::sync::MutexGuard<'static, ()>, TempDir) {
        let guard = crate::env_lock();
        let temp_dir = TempDir::new().unwrap();
        unsafe {
            env::set_var("HOME", temp_dir.path());
        }
        let _ = std::fs::create_dir_all(temp_dir.path().join(".config").join("ricochet"));
        (guard, temp_dir)
    }

    /// Test that logout clears the API key
    #[test]
    fn test_logout_clears_api_key() {
        let _temp_dir = setup_test_env();

        let mut config = Config::for_test(
            url::Url::parse("https://ricochet.example.com").unwrap(),
            Some("rico_test_key".to_string()),
        );

        // Call logout with no server specified (uses default)
        let result = super::super::logout(&mut config, None, crate::OutputFormat::Table);

        assert!(result.is_ok(), "Logout should succeed");
        // Check that the default server's API key is cleared
        let default_server = config
            .servers
            .get("default")
            .expect("default server should exist");
        assert_eq!(
            default_server.api_key, None,
            "API key should be cleared after logout"
        );
    }

    /// Test that logout handles already logged out state
    #[test]
    fn test_logout_when_not_logged_in() {
        let _temp_dir = setup_test_env();

        let mut config = Config::for_test(
            url::Url::parse("https://ricochet.example.com").unwrap(),
            None,
        );

        // Call logout when already logged out
        let result = super::super::logout(&mut config, None, crate::OutputFormat::Table);

        assert!(
            result.is_ok(),
            "Logout should succeed even when not logged in"
        );
        // Check that the default server's API key is still None
        let default_server = config
            .servers
            .get("default")
            .expect("default server should exist");
        assert_eq!(default_server.api_key, None, "API key should remain None");
    }

    /// Test CreateApiKeyRequest serialization
    #[test]
    fn test_api_key_request_serialization() {
        use super::super::CreateApiKeyRequest;
        use serde_json;

        let request = CreateApiKeyRequest {
            name: "ricochet-cli-test".to_string(),
            expires_in_hours: 8,
            expires_at: Some("2024-03-18T20:00:00Z".to_string()),
        };

        let json = serde_json::to_string(&request).unwrap();

        assert!(json.contains("\"name\":\"ricochet-cli-test\""));
        assert!(json.contains("\"expires_in_hours\":8"));
        assert!(json.contains("\"expires_at\":\"2024-03-18T20:00:00Z\""));

        // Test with None expires_at
        let request_no_expiry = CreateApiKeyRequest {
            name: "test".to_string(),
            expires_in_hours: 8,
            expires_at: None,
        };

        let json_no_expiry = serde_json::to_string(&request_no_expiry).unwrap();
        assert!(!json_no_expiry.contains("expires_at"));
    }

    /// Test ApiKeyResponse deserialization
    #[test]
    fn test_api_key_response_deserialization() {
        use super::super::ApiKeyResponse;

        let json = r#"{
            "key": "rico_test_key_123",
            "name": "ricochet-cli-20240318",
            "expires_at": "2024-03-18T20:00:00Z"
        }"#;

        let response: ApiKeyResponse = serde_json::from_str(json).unwrap();

        assert_eq!(response.key, "rico_test_key_123");
        assert_eq!(response.name, "ricochet-cli-20240318");
        assert_eq!(
            response.expires_at,
            Some("2024-03-18T20:00:00Z".to_string())
        );

        // Test without expires_at
        let json_no_expiry = r#"{
            "key": "rico_test_key_456",
            "name": "test-key"
        }"#;

        let response_no_expiry: ApiKeyResponse = serde_json::from_str(json_no_expiry).unwrap();
        assert_eq!(response_no_expiry.expires_at, None);
    }

    /// Helper to create a multi-server config for testing
    fn create_multi_server_config() -> Config {
        use crate::config::ServerConfig;
        use std::collections::HashMap;
        use url::Url;

        let mut servers = HashMap::new();
        servers.insert(
            "prod".to_string(),
            ServerConfig {
                url: Url::parse("https://prod.ricochet.com").unwrap(),
                api_key: Some("rico_prod_key".to_string()),
                proxy: None,
            },
        );
        servers.insert(
            "staging".to_string(),
            ServerConfig {
                url: Url::parse("https://staging.ricochet.com").unwrap(),
                api_key: Some("rico_staging_key".to_string()),
                proxy: None,
            },
        );
        servers.insert(
            "local".to_string(),
            ServerConfig {
                url: Url::parse("http://localhost:3000").unwrap(),
                api_key: None,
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

    /// Test logout from a specific named server
    #[test]
    fn test_logout_from_named_server() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        // Verify staging has an API key
        assert!(config.servers.get("staging").unwrap().api_key.is_some());

        // Logout from staging (not the default)
        let result = super::super::logout(&mut config, Some("staging"), crate::OutputFormat::Table);

        assert!(result.is_ok());

        // Staging should now have no API key
        let staging = config.servers.get("staging").unwrap();
        assert!(staging.api_key.is_none());

        // Prod should still have its API key
        let prod = config.servers.get("prod").unwrap();
        assert!(prod.api_key.is_some());
    }

    /// Test logout from server specified by URL
    #[test]
    fn test_logout_from_server_by_url() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        // Logout using URL
        let result = super::super::logout(
            &mut config,
            Some("https://staging.ricochet.com"),
            crate::OutputFormat::Table,
        );

        assert!(result.is_ok());

        // Staging should now have no API key
        let staging = config.servers.get("staging").unwrap();
        assert!(staging.api_key.is_none());
    }

    /// Test logout from nonexistent server fails
    #[test]
    fn test_logout_from_nonexistent_server() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        let result =
            super::super::logout(&mut config, Some("nonexistent"), crate::OutputFormat::Table);

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("not found"));
    }

    /// Test logout from server with no matching URL
    #[test]
    fn test_logout_from_unknown_url() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        let result = super::super::logout(
            &mut config,
            Some("https://unknown.server.com"),
            crate::OutputFormat::Table,
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("No server found"));
    }

    /// Test logout uses default server when none specified
    #[test]
    fn test_logout_uses_default_server() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        // Verify prod (default) has an API key
        assert!(config.servers.get("prod").unwrap().api_key.is_some());

        // Logout without specifying server
        let result = super::super::logout(&mut config, None, crate::OutputFormat::Table);

        assert!(result.is_ok());

        // Prod (default) should now have no API key
        let prod = config.servers.get("prod").unwrap();
        assert!(prod.api_key.is_none());

        // Other servers should be unaffected
        let staging = config.servers.get("staging").unwrap();
        assert!(staging.api_key.is_some());
    }

    /// Test logout when already logged out from specified server
    #[test]
    fn test_logout_when_already_logged_out_from_server() {
        let _temp_dir = setup_test_env();
        let mut config = create_multi_server_config();

        // local has no API key
        let result = super::super::logout(&mut config, Some("local"), crate::OutputFormat::Table);

        // Should succeed without error (just a warning)
        assert!(result.is_ok());
    }
}
