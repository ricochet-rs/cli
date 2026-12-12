use crate::common::{mock_valid_key, test_config as base_test_config};
use mockito::{Matcher, Server};
use ricochet_cli::OutputFormat;
use serde_json::json;

fn test_config(server: &Server) -> anyhow::Result<ricochet_cli::config::Config> {
    Ok(base_test_config(server))
}

#[tokio::test]
async fn test_list_credentials_success() -> anyhow::Result<()> {
    let mut server = Server::new_async().await;
    let _key_mock = mock_valid_key(&mut server);

    let _m = server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::Missing)
        .match_header("authorization", "Key test_api_key")
        .with_status(200)
        .with_body(
            json!([
                {
                    "id": "01K66JV2Q123456789ABCDEF",
                    "user_id": "user_1",
                    "name": "deploy-key",
                    "type": "ssh"
                },
                {
                    "id": "01K66JV2Q987654321FEDCBA",
                    "user_id": "user_1",
                    "name": "https-token",
                    "type": "https"
                }
            ])
            .to_string(),
        )
        .create();

    let config = test_config(&server)?;
    let result = ricochet_cli::commands::user::list_credentials(
        &config,
        None,
        None,
        None,
        OutputFormat::Table,
    )
    .await;

    assert!(result.is_ok(), "expected success, got {result:?}");
    Ok(())
}

#[tokio::test]
async fn test_list_credentials_json_format() -> anyhow::Result<()> {
    let mut server = Server::new_async().await;
    let _key_mock = mock_valid_key(&mut server);

    let _m = server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::Missing)
        .with_status(200)
        .with_body(
            json!([
                {
                    "id": "01K66JV2Q123456789ABCDEF",
                    "user_id": "user_1",
                    "name": "deploy-key",
                    "type": "ssh"
                }
            ])
            .to_string(),
        )
        .create();

    let config = test_config(&server)?;
    let result = ricochet_cli::commands::user::list_credentials(
        &config,
        None,
        None,
        None,
        OutputFormat::Json,
    )
    .await;

    assert!(result.is_ok(), "expected success, got {result:?}");
    Ok(())
}

#[tokio::test]
async fn test_list_credentials_with_filters() -> anyhow::Result<()> {
    let mut server = Server::new_async().await;
    let _key_mock = mock_valid_key(&mut server);

    let _m = server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("user_id".into(), "user_2".into()),
            Matcher::UrlEncoded("type".into(), "ssh".into()),
        ]))
        .with_status(200)
        .with_body(
            json!([
                {
                    "id": "01K66JV2Q123456789ABCDEF",
                    "user_id": "user_2",
                    "name": "deploy-key",
                    "type": "ssh"
                }
            ])
            .to_string(),
        )
        .create();

    let config = test_config(&server)?;
    let result = ricochet_cli::commands::user::list_credentials(
        &config,
        None,
        Some("user_2"),
        Some(ricochet_core::config::git::GitProtocol::Ssh),
        OutputFormat::Table,
    )
    .await;

    assert!(result.is_ok(), "expected success, got {result:?}");
    _m.assert_async().await;
    Ok(())
}

#[tokio::test]
async fn test_list_credentials_empty_response() -> anyhow::Result<()> {
    let mut server = Server::new_async().await;
    let _key_mock = mock_valid_key(&mut server);

    let _m = server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::Missing)
        .with_status(200)
        .with_body(json!([]).to_string())
        .create();

    let config = test_config(&server)?;
    let result = ricochet_cli::commands::user::list_credentials(
        &config,
        None,
        None,
        None,
        OutputFormat::Table,
    )
    .await;

    assert!(result.is_ok(), "expected success, got {result:?}");
    Ok(())
}

#[tokio::test]
async fn test_list_credentials_forbidden() -> anyhow::Result<()> {
    let mut server = Server::new_async().await;
    let _key_mock = mock_valid_key(&mut server);

    let _m = server
        .mock("GET", "/api/v0/user/credentials")
        .match_query(Matcher::Missing)
        .with_status(403)
        .with_body(json!({"error": "Insufficient privileges"}).to_string())
        .create();

    let config = test_config(&server)?;
    let result = ricochet_cli::commands::user::list_credentials(
        &config,
        None,
        None,
        None,
        OutputFormat::Table,
    )
    .await;

    assert!(result.is_err());
    _m.assert_async().await;
    Ok(())
}
