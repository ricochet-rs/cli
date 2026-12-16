use crate::ENV_LOCK;
use ricochet_cli::config::{Config, ServerConfig};
use std::{collections::HashMap, env};
use tempfile::TempDir;
use url::Url;

fn cleanup_env() {
    unsafe {
        env::remove_var("RICOCHET_API_KEY");
        env::remove_var("RICOCHET_SERVER");
    }
}

fn setup_test_env_with_home() -> TempDir {
    let temp_dir = TempDir::new().expect("create temp home");
    unsafe {
        env::set_var("HOME", temp_dir.path());
    }
    let _ = std::fs::create_dir_all(temp_dir.path().join(".config").join("ricochet"));
    temp_dir
}

fn create_multi_server_config() -> Config {
    let mut servers = HashMap::new();
    servers.insert(
        "prod".to_string(),
        ServerConfig {
            url: Url::parse("https://prod.ricochet.com").expect("valid URL"),
            api_key: Some("rico_prod_key".to_string()),
            proxy: None,
        },
    );
    servers.insert(
        "staging".to_string(),
        ServerConfig {
            url: Url::parse("https://staging.ricochet.com").expect("valid URL"),
            api_key: Some("rico_staging_key".to_string()),
            proxy: None,
        },
    );
    servers.insert(
        "local".to_string(),
        ServerConfig {
            url: Url::parse("http://localhost:3000").expect("valid URL"),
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

#[test]
fn test_resolve_server_env_var_overrides_arg() {
    let _guard = ENV_LOCK.blocking_lock();
    cleanup_env();
    let config = create_multi_server_config();

    unsafe {
        env::set_var("RICOCHET_SERVER", "local");
    }

    let result = config.resolve_server(Some("prod"));
    cleanup_env();
    let server = result.expect("resolve server from env");

    assert_eq!(server.url.as_str(), "http://localhost:3000/");
}

#[test]
fn test_resolve_server_api_key_env_override() {
    let _guard = ENV_LOCK.blocking_lock();
    cleanup_env();
    let config = create_multi_server_config();

    unsafe {
        env::set_var("RICOCHET_API_KEY", "rico_env_override_key");
    }

    let result = config.resolve_server(Some("prod"));
    cleanup_env();
    let server = result.expect("resolve server with env api key");

    assert_eq!(server.api_key.as_deref(), Some("rico_env_override_key"));
}

#[test]
fn test_resolve_server_unconfigured_env_url_with_api_key() -> anyhow::Result<()> {
    let _guard = ENV_LOCK.blocking_lock();
    cleanup_env();
    let config = Config::default();

    unsafe {
        env::set_var("RICOCHET_SERVER", "https://ci.ricochet.com");
        env::set_var("RICOCHET_API_KEY", "rico_ci_key");
    }

    let result = config.resolve_server(None);
    cleanup_env();
    let server = result?;

    assert_eq!(server.url.as_str(), "https://ci.ricochet.com/");
    assert_eq!(server.api_key.as_deref(), Some("rico_ci_key"));
    Ok(())
}

#[test]
fn test_resolve_server_unconfigured_url_arg_with_api_key() -> anyhow::Result<()> {
    let _guard = ENV_LOCK.blocking_lock();
    cleanup_env();
    let config = create_multi_server_config();

    unsafe {
        env::set_var("RICOCHET_API_KEY", "rico_ci_key");
    }

    let result = config.resolve_server(Some("https://ci.ricochet.com"));
    cleanup_env();
    let server = result?;

    assert_eq!(server.url.as_str(), "https://ci.ricochet.com/");
    assert_eq!(server.api_key.as_deref(), Some("rico_ci_key"));
    Ok(())
}

#[test]
fn test_config_save_and_load_multi_server() {
    let _guard = ENV_LOCK.blocking_lock();
    cleanup_env();
    let _temp_dir = setup_test_env_with_home();

    let mut config = Config {
        server: None,
        api_key: None,
        servers: HashMap::new(),
        default_server: None,
        default_format: Some("table".to_string()),
        skip_update_check: None,
    };

    config.add_server(
        "server1".to_string(),
        Url::parse("https://server1.com").expect("valid URL"),
        Some("rico_key1".to_string()),
    );
    config.add_server(
        "server2".to_string(),
        Url::parse("https://server2.com").expect("valid URL"),
        None,
    );
    config
        .set_default_server("server2")
        .expect("set default server");

    config.save().expect("save config");

    let loaded_config = Config::load().expect("load config");

    assert_eq!(loaded_config.servers.len(), 2);
    let s1 = loaded_config.servers.get("server1").expect("server1");
    assert_eq!(s1.url.as_str(), "https://server1.com/");
    assert_eq!(s1.api_key.as_deref(), Some("rico_key1"));

    let s2 = loaded_config.servers.get("server2").expect("server2");
    assert_eq!(s2.url.as_str(), "https://server2.com/");
    assert_eq!(s2.api_key, None);

    assert_eq!(loaded_config.default_server.as_deref(), Some("server2"));

    cleanup_env();
}
