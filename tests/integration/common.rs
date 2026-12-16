use mockito::{Mock, Server};
use ricochet_cli::config::Config;
use url::Url;

pub const TEST_PUB_PEM: &str = "-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEAr1XuDE4bFt7TnYqAtiRQ9RvC2sG3s8N8zUsCvhM+mZD7mGTN47bk
vYxKvp5ShVnM/6XZeCfRQA2TKXnf6dWsRgcZcBMufKHfN9VLNxawLMKHddceHlLA
rFTwsPE9rU9p5p5uA6zhUnZk/skzWumqZw9WK7Lztbh6fhX9UMYXvaBzCFF1nfTM
kGl7YkRcwfL4p+1oa7uGFYaRxvBKv6q9/hm7W9Em7H0g4+icc85wkvlzJrghKakp
5wDkaY8XmSGSiOZr0U8/fPBC4SASPuT5Hy17zZwu7SEYW31JYnRvFoo8bF8N3QxT
WigXLNxbQJjhAq7Y6mU8h7yF2zWMbFGMqwIDAQAB
-----END RSA PUBLIC KEY-----
";

pub fn test_config(server: &Server) -> Config {
    Config::for_test(
        Url::parse(&server.url()).expect("parse mockito server URL"),
        Some("test_api_key".to_string()),
    )
}

pub fn mock_valid_key(server: &mut Server) -> Mock {
    server
        .mock("GET", "/api/v0/check_key")
        .with_status(200)
        .create()
}
