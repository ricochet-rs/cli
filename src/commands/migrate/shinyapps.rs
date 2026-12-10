//! A read-only shinyapps.io API client, signing requests the way the rsconnect packages do.

use std::path::Path;

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use reqwest::{Client, StatusCode, header::LOCATION, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::Sha256;
use url::Url;

pub const API_URL: &str = "https://api.shinyapps.io";

/// The MD5 of an empty body, which every GET request is signed with.
const EMPTY_BODY_MD5: &str = "d41d8cd98f00b204e9800998ecf8427e";

const PAGE_SIZE: usize = 100;

pub struct ShinyappsClient {
    client: Client,
    base_url: Url,
    token: String,
    key: Vec<u8>,
}

#[derive(Debug, Deserialize)]
struct Page<T> {
    #[serde(alias = "applications", alias = "accounts")]
    items: Vec<T>,
    total: usize,
}

#[derive(Debug, Deserialize)]
struct Account {
    id: u64,
    name: String,
}

/// A shinyapps.io application as the API lists it.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Application {
    pub id: u64,
    pub name: String,
    pub url: Option<String>,
    pub status: Option<String>,
    #[serde(skip_serializing)]
    deployment: Option<Deployment>,
}

#[derive(Debug, Clone, Deserialize)]
struct Deployment {
    /// The built image, which records the bundle it was built from.
    image: Option<Image>,
    #[serde(default)]
    properties: DeploymentProperties,
}

#[derive(Debug, Clone, Deserialize)]
struct Image {
    bundle_id: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct DeploymentProperties {
    #[serde(rename = "application.visibility")]
    visibility: Option<Visibility>,
}

/// Who may open an application on shinyapps.io.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Private,
}

impl Application {
    /// The bundle the application currently serves.
    pub fn bundle_id(&self) -> Option<u64> {
        self.deployment.as_ref()?.image.as_ref()?.bundle_id
    }

    pub fn visibility(&self) -> Option<Visibility> {
        self.deployment.as_ref()?.properties.visibility
    }
}

impl ShinyappsClient {
    pub fn new(base_url: &str, token: String, secret: &str) -> Result<Self> {
        let key = STANDARD.decode(secret.trim()).context(
            "The shinyapps.io secret is not valid base64. Copy it again from Account > Tokens",
        )?;
        let client = Client::builder()
            .user_agent(concat!("ricochet-cli/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(300))
            // A redirect leads to storage that must not receive the signed headers.
            .redirect(Policy::none())
            .build()?;
        Ok(Self {
            client,
            base_url: Url::parse(base_url)?,
            token,
            key,
        })
    }

    fn signature(&self, method: &str, path: &str, date: &str) -> Result<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key)?;
        mac.update(format!("{method}\n{path}\n{date}\n{EMPTY_BODY_MD5}").as_bytes());
        let hex = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(format!("{}; version=1", STANDARD.encode(hex)))
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<reqwest::Response> {
        let mut url = self.base_url.join(path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let date = jiff::Timestamp::now()
            .strftime("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let signature = self.signature("GET", url.path(), &date)?;
        tracing::debug!(url = %url, "shinyapps.io request");
        let response = self
            .client
            .get(url)
            .header("Date", &date)
            .header("X-Auth-Token", &self.token)
            .header("X-Auth-Signature", signature)
            .header("X-Content-Checksum", EMPTY_BODY_MD5)
            .send()
            .await
            .context("Failed to reach shinyapps.io")?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                bail!(
                    "shinyapps.io refused the token and secret. Check them under Account > Tokens"
                )
            }
            _ => Ok(response),
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let response = self.get(path, query).await?;
        let status = response.status();
        if !status.is_success() {
            bail!(
                "shinyapps.io answered {status} for {path}: {}",
                response.text().await.unwrap_or_default()
            );
        }
        response
            .json()
            .await
            .with_context(|| format!("Failed to parse the shinyapps.io response for {path}"))
    }

    async fn list<T: DeserializeOwned>(&self, path: &str, filters: &[String]) -> Result<Vec<T>> {
        let mut items = Vec::new();
        loop {
            let mut query = filters
                .iter()
                .map(|filter| ("filter", filter.clone()))
                .collect::<Vec<_>>();
            query.push(("count", PAGE_SIZE.to_string()));
            query.push(("offset", items.len().to_string()));
            let page = self.get_json::<Page<T>>(path, &query).await?;
            let fetched = page.items.len();
            items.extend(page.items);
            if fetched == 0 || items.len() >= page.total {
                return Ok(items);
            }
        }
    }

    /// The ID of the account named `name`, or of the only account the token reaches.
    pub async fn account_id(&self, name: Option<&str>) -> Result<u64> {
        let accounts = self.list::<Account>("/v1/accounts/", &[]).await?;
        let names = || {
            accounts
                .iter()
                .map(|account| account.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match (name, accounts.as_slice()) {
            (Some(name), _) => accounts
                .iter()
                .find(|account| account.name == name)
                .map(|account| account.id)
                .with_context(|| {
                    format!(
                        "No shinyapps.io account named `{name}`. The token reaches: {}",
                        names()
                    )
                }),
            (None, [only]) => Ok(only.id),
            (None, []) => bail!("The token reaches no shinyapps.io account"),
            (None, _) => bail!(
                "The token reaches several accounts. Pick one with --account: {}",
                names()
            ),
        }
    }

    pub async fn applications(&self, account_id: u64) -> Result<Vec<Application>> {
        self.list(
            "/v1/applications/",
            &[format!("account_id:{account_id}"), "type:shiny".to_string()],
        )
        .await
    }

    /// Download a bundle archive to `dest`.
    pub async fn download_bundle(&self, bundle_id: u64, dest: &Path) -> Result<()> {
        let path = format!("/v1/bundles/{bundle_id}/download");
        let mut response = self.get(&path, &[]).await?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|location| location.to_str().ok())
                .context("shinyapps.io redirected the download without a location")?;
            let target = response.url().join(location)?;
            response = self.client.get(target).send().await?;
        }
        let status = response.status();
        if !status.is_success() {
            bail!(
                "shinyapps.io answered {status} when downloading bundle {bundle_id}. {}",
                "Download it from the application's page on shinyapps.io instead, then run `ricochet migrate shinyapps convert <BUNDLE>`"
            );
        }
        tokio::fs::write(dest, response.bytes().await?).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_like_rsconnect() {
        // Computed with rsconnect-python's `_get_canonical_request_signature`: base64 of the hex HMAC.
        let client = ShinyappsClient::new(API_URL, "TOKEN".into(), &STANDARD.encode("secret"))
            .expect("client");
        let signature = client
            .signature("GET", "/v1/accounts/", "Thu, 10 Dec 2026 12:00:00 GMT")
            .expect("signature");
        assert_eq!(
            signature,
            "OWY0MzRjYjAwMDQ4Y2VmM2M5NjYyZGVkMzFlYWI0NzdhYzRiYTRkNjM2NWM3NjRhZGU1MTQ0ODVmNGUzMzZmNw==; version=1"
        );
    }

    #[test]
    fn rejects_a_secret_that_is_not_base64() {
        assert!(ShinyappsClient::new(API_URL, "TOKEN".into(), "not base64!").is_err());
    }

    #[test]
    fn reads_the_bundle_and_visibility_of_an_application() {
        let app: Application = serde_json::from_value(serde_json::json!({
            "id": 7,
            "name": "sales",
            "url": "https://acme.shinyapps.io/sales/",
            "status": "running",
            "deployment": {
                "image": {"id": 9, "status": "ready", "bundle_id": 42, "bundle": {"id": 42}},
                "properties": {"application.visibility": "private", "application.instances.count": 1}
            }
        }))
        .expect("application");
        assert_eq!(app.bundle_id(), Some(42));
        assert_eq!(app.visibility(), Some(Visibility::Private));
    }
}
