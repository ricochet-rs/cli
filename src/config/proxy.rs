//! A forward proxy for outbound HTTP traffic, as a client configures it.

use serde::{Deserialize, Deserializer, Serialize};
use std::{fmt, str::FromStr};
use url::Url;

/// A forward proxy for outbound HTTP traffic.
///
/// ```toml
/// url = "http://proxy.internal:3128"
/// no_proxy = ["localhost", "127.0.0.1", ".internal"]
/// ```
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProxyConfig {
    pub url: ProxyUrl,
    /// Hosts reached directly, in `NO_PROXY` syntax such as `example.com`, `.internal` or `10.0.0.0/8`.
    #[serde(default, skip_serializing_if = "NoProxy::is_empty")]
    pub no_proxy: NoProxy,
}

/// A proxy URL with a supported scheme and a host; `Debug` and `Display` hide its password.
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct ProxyUrl(Url);

impl ProxyUrl {
    /// The URL with its credentials, in the form an HTTP client takes.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl TryFrom<Url> for ProxyUrl {
    type Error = anyhow::Error;

    fn try_from(url: Url) -> Result<Self, Self::Error> {
        if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") {
            anyhow::bail!(
                "unsupported proxy URL scheme {:?}, expected one of http, https, socks5, socks5h",
                url.scheme()
            );
        }
        if url.host_str().is_none_or(str::is_empty) {
            anyhow::bail!("the proxy URL has no host");
        }
        Ok(Self(url))
    }
}

impl FromStr for ProxyUrl {
    type Err = anyhow::Error;

    fn from_str(url: &str) -> Result<Self, Self::Err> {
        Url::parse(url)?.try_into()
    }
}

impl<'de> Deserialize<'de> for ProxyUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for ProxyUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut redacted = self.0.clone();
        if redacted.password().is_some() {
            let _ = redacted.set_password(Some("***"));
        }
        formatter.write_str(redacted.as_str())
    }
}

impl fmt::Debug for ProxyUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ProxyUrl({self})")
    }
}

/// Hosts that bypass the proxy, read from a list or from one comma-separated string.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct NoProxy(Vec<String>);

impl NoProxy {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromStr for NoProxy {
    type Err = std::convert::Infallible;

    fn from_str(hosts: &str) -> Result<Self, Self::Err> {
        Ok(Self(
            hosts
                .split(',')
                .map(str::trim)
                .filter(|host| !host.is_empty())
                .map(str::to_owned)
                .collect(),
        ))
    }
}

impl fmt::Display for NoProxy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join(","))
    }
}

impl<'de> Deserialize<'de> for NoProxy {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Hosts {
            List(Vec<String>),
            Joined(String),
        }
        let joined = match Hosts::deserialize(deserializer)? {
            Hosts::List(hosts) => hosts.join(","),
            Hosts::Joined(hosts) => hosts,
        };
        Ok(joined.parse().unwrap_or_default())
    }
}
