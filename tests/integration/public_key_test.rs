use crate::common::TEST_PUB_PEM;
use mockito::Server;
use ricochet_cli::{client::RicochetClient, config::ServerConfig};
use url::Url;

#[tokio::test]
async fn fetches_and_parses_public_key() {
    let mut server = Server::new_async().await;
    let _m = server
        .mock("GET", "/api/v0/public-key")
        .with_status(200)
        .with_header("content-type", "application/x-pem-file")
        .with_body(TEST_PUB_PEM)
        .create();

    let cfg = ServerConfig {
        url: Url::parse(&server.url()).unwrap(),
        api_key: Some("test_api_key".to_string()),
        proxy: None,
    };
    let client = RicochetClient::new(&cfg).unwrap();

    let key = client.get_public_key().await;
    assert!(key.is_ok(), "expected a parsed key, got {key:?}");
}
