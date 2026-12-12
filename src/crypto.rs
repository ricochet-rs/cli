use anyhow::{Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use rsa::PublicKey;
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::sha2::{Digest, Sha256};
use rsa::traits::PublicKeyParts;
use serde::Serialize;
use std::collections::HashMap;

/// Wire format for the server's `env_vars` multipart field: a JSON object
/// mapping base64(RSA-OAEP-SHA256(name)) to base64(RSA-OAEP-SHA256(value)).
#[derive(Debug, Serialize)]
pub struct RsaEncryptedEnvVars(pub HashMap<String, String>);

pub fn parse_public_key_pem(pem: &str) -> Result<PublicKey> {
    Ok(PublicKey::from_pkcs1_pem(pem.trim())?)
}

/// The largest plaintext RSA-OAEP with SHA-256 can encrypt under `pub_key`.
/// 190 bytes for the 2048-bit keys the server issues.
pub fn max_plaintext_len(pub_key: &PublicKey) -> usize {
    pub_key
        .size()
        .saturating_sub(2 * <Sha256 as Digest>::output_size() + 2)
}

pub fn encrypt_env_vars(
    pub_key: &PublicKey,
    vars: &HashMap<String, String>,
) -> Result<RsaEncryptedEnvVars> {
    let max_len = max_plaintext_len(pub_key);
    let mut out = HashMap::new();
    for (name, value) in vars {
        let name_len = name.len();
        if name_len > max_len {
            bail!(
                "environment variable name `{name}` is {name_len} bytes; the server's public key can encrypt at most {max_len} bytes"
            );
        }
        let value_len = value.len();
        if value_len > max_len {
            bail!(
                "value for environment variable `{name}` is {value_len} bytes; the server's public key can encrypt at most {max_len} bytes"
            );
        }
        let enc_name = pub_key.oaep_encrypt::<Sha256>(name.as_bytes())?;
        let enc_value = pub_key.oaep_encrypt::<Sha256>(value.as_bytes())?;
        out.insert(
            BASE64_STANDARD.encode(enc_name),
            BASE64_STANDARD.encode(enc_value),
        );
    }
    Ok(RsaEncryptedEnvVars(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::{
        PrivateKey,
        pkcs1::{DecodeRsaPrivateKey, EncodeRsaPublicKey},
    };
    use std::sync::OnceLock;

    // Test-only 2048-bit RSA keypair so crypto tests avoid live prime generation.
    const TEST_PRIV_PEM: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIEogIBAAKCAQEAuxhBDQBKW5mzLR1vENCB2F/2UaUDDgRx2OqusHcLCAmm63Nn
HxOxDp5GpWZpAPCpUqfyA2V6GGRUFqGg2wtZC9cJPjWxJh1W+a1ebFbANmn046W6
PgcB7uWi1Jy0VjbD+JCISyu9M7g+wNb5CxYzv/mZ65sXmCECpWG8hfAu8ZDdZJ6F
oiVVZxXznGe8Rr7zBZUoX94eDucuHrqTbf9i6nG/zDZSstfwx0GSK2+aHNCLKgrJ
BLTaj+StTnngFvRltxfbf10ZKOM9lEEdWTp6aUSpqu4IEWmg1LxlHYtaiXbQmdH5
qrTt/JzehzBHfF9aV57u59gJLrcJJD5lVviLUwIDAQABAoIBAFPraSI/wxqbMndG
AI92Nweq431zmo8rBzXY7kpQ2y3bxndN6C9UUdLQw7dk3CyDxi9BDZjgZ4eRWPZd
wRz/Vg2tgoPY6YDDIEQVs4i80LKXjDSgHY287u0NK6BaObmCDxzrF3dAQzlzpxIw
WrzSVJwDhTrc8hRWmi08Tad2OFg5cRMeSri6vU1PiJzZwzZkAT9VlGO1rbut1+Jp
2vGklL1ZfTL1zrSYS4LONc8OyHxpJxq5f3FxGwVluzdOPOZU/fFKraxHEU+4T3vV
bdS08EX1v31RH6ecqGhyFFAZ84xMWfPiTxYgS7RDf1FjY/N0BX4tUusIO8B+itmc
2/LlZCECgYEA8SdpvXQRQQCV30E3tPv4vvu+HcODMZsmN22YEyAl+wsFEQe798fh
esfDn4StFHsV7aMxyXEK8j5rhz4oSAZDaiYtYJu/U9FofviQNLc5us87e5avRh1L
2GVl3PN5s8RhmrFZun4bnu/JGoLw/XRZkhsW8M3fHHEgRQDjiQMWMs0CgYEAxpze
IdFwuOOnbQq70cjh71C9IHnH+nqM2tJr670UmpwsmXrGxJXV47wtKTEDdTJiEeAo
k6Imb/o9nGNaF4UyZB6wCVZSBsWT5vIJytSg3/kDLQHhxoKxIijPnFCKoqPIIv2l
nEiTlHiCFP/eiqjjq7j4kZaeQr21UmbMISDW9p8CgYAbj4eUMWmvZiO6yjdVpd59
5UOLH0clKjgp6YqR1QDCOjYwBhRDc0Kfx6jh2EX3q0GMUTRlc1fu65dac44i/SRD
Q224NtSc/bfVmw7QF4ivgvOnYkdR2hNK/fuwTts/4lfNWCuLFtKNTZZMQ17LeLqr
6hCrILw5AezQNhPLGuE0mQKBgB3mO6KHrxqGWwwVU5UPUsP+OZqL+skAbff7OXfx
rQphfG1WiFnL3Lk9+OZ8lHKuNQlP34vqGzM8Ts4ePs/Po3hjDkk5j3upfsyDn2nD
fLx69jluURjbT+M+lZKIpXY6hcSOvsG6Q01UnvCeXFgveKa/X9w6+nQ9rvBKvWw3
T2UtAoGALsMrQ5M4OugpVSaLqgo1ojovPXd670EFs1iu7+VeTFRIYb0c2wNjPWvk
mxV6Te5GgIznpYRYS4WJlOq/b68XgmY/bq4eOF1Tgw/8cnpc2mMS4razIIq0Nlzk
aZ+fbUOR9CMXOi4qwBvFni8kRWX/9KuSmsS7xDq4NgEm17AS8YQ=
-----END RSA PRIVATE KEY-----
";

    fn test_private_key() -> &'static PrivateKey {
        static KEY: OnceLock<PrivateKey> = OnceLock::new();
        KEY.get_or_init(|| {
            PrivateKey::from_pkcs1_pem(TEST_PRIV_PEM).expect("parse test RSA private key")
        })
    }

    #[test]
    fn parse_rejects_garbage() {
        assert!(parse_public_key_pem("not a pem").is_err());
    }

    #[test]
    fn encrypt_round_trips_through_private_key() {
        let priv_key = test_private_key();
        let pub_key = priv_key.to_public_key();
        let pem = pub_key.to_pkcs1_pem(rsa::pkcs8::LineEnding::LF).unwrap();

        let parsed = parse_public_key_pem(&pem).unwrap();

        let mut vars = HashMap::new();
        vars.insert("DATABASE_URL".to_string(), "postgres://secret".to_string());
        vars.insert("EMPTY".to_string(), "".to_string());

        let encrypted = encrypt_env_vars(&parsed, &vars).unwrap();
        assert_eq!(encrypted.0.len(), 2);

        // Decrypt every name/value pair and rebuild the original map.
        let mut recovered = HashMap::new();
        for (enc_name, enc_value) in &encrypted.0 {
            let name_ct = BASE64_STANDARD.decode(enc_name).unwrap();
            let value_ct = BASE64_STANDARD.decode(enc_value).unwrap();
            let name =
                String::from_utf8(priv_key.oaep_decrypt::<Sha256>(&name_ct).unwrap()).unwrap();
            let value =
                String::from_utf8(priv_key.oaep_decrypt::<Sha256>(&value_ct).unwrap()).unwrap();
            recovered.insert(name, value);
        }
        assert_eq!(recovered, vars);
    }

    #[test]
    fn oversized_value_names_the_variable_and_the_limit() {
        let pub_key = test_private_key().to_public_key();
        let max_len = max_plaintext_len(&pub_key);
        assert_eq!(max_len, 190);

        let mut vars = HashMap::new();
        vars.insert("JWT".to_string(), "x".repeat(max_len + 1));
        let err = encrypt_env_vars(&pub_key, &vars).unwrap_err().to_string();
        assert!(err.contains("JWT"), "{err}");
        assert!(err.contains("191 bytes"), "{err}");
        assert!(err.contains("at most 190 bytes"), "{err}");

        // A value of exactly the limit still encrypts.
        vars.insert("JWT".to_string(), "x".repeat(max_len));
        assert!(encrypt_env_vars(&pub_key, &vars).is_ok());
    }

    #[test]
    fn serializes_as_flat_json_object() {
        let mut m = HashMap::new();
        m.insert("k".to_string(), "v".to_string());
        let json = serde_json::to_string(&RsaEncryptedEnvVars(m)).unwrap();
        assert_eq!(json, r#"{"k":"v"}"#);
    }
}
