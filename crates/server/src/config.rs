//! Environment loading. The server refuses to start when a required value is missing
//! or weak, so a misconfigured deploy fails loudly at boot instead of running insecurely.

use std::{fmt, net::SocketAddr};

use base64::{Engine as _, engine::general_purpose::STANDARD};

/// Wraps a secret so `{:?}` prints `[redacted]`: logging the config can never leak it.
#[derive(Clone)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Development,
    Production,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub mongodb_uri: String,
    pub mongodb_db: String,
    pub jwt_secret: Secret<String>,
    pub jwt_ttl_secs: u64,
    /// AES-256 key for provider API keys at rest.
    pub encryption_key: Secret<[u8; 32]>,
    pub bind_addr: SocketAddr,
    pub app_env: AppEnv,
    /// Trust `X-Forwarded-For` for the client IP. Only true behind a proxy you control
    /// (Render); otherwise any client could fake its IP and dodge rate limits.
    pub trust_proxy: bool,
    pub rate_limits: RateLimits,
    /// Folder with the built web app (Trunk's `dist`). Not served when it does not exist.
    pub web_dir: std::path::PathBuf,
    /// Run agents automatically after a user message. On by default; deploy scripts
    /// without provider access (and the Phase 1 tests) set `AGENTS_ENABLED=false`.
    pub agents_enabled: bool,
}

/// Token buckets per client IP: `burst` requests at once, then one more every `every_ms`.
#[derive(Debug, Clone, Copy)]
pub struct RateLimits {
    pub auth_burst: u32,
    pub auth_every_ms: u64,
    pub messages_burst: u32,
    pub messages_every_ms: u64,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            // Login/register: 5 quick tries, then one every 12s (5 per minute).
            auth_burst: 5,
            auth_every_ms: 12_000,
            // Posting messages: bursts of 20, then 2 per second.
            messages_burst: 20,
            messages_every_ms: 500,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("missing required env var {0}")]
    Missing(&'static str),
    #[error("invalid value for env var {0}: {1}")]
    Invalid(&'static str, &'static str),
}

pub const MIN_JWT_SECRET_LEN: usize = 32;

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Reads config through a lookup function so tests can pass a fake environment.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let required = |key: &'static str| {
            get(key)
                .filter(|v| !v.trim().is_empty())
                .ok_or(ConfigError::Missing(key))
        };

        let mongodb_uri = required("MONGODB_URI")?;
        let jwt_secret = required("JWT_SECRET")?;
        if jwt_secret.len() < MIN_JWT_SECRET_LEN {
            return Err(ConfigError::Invalid(
                "JWT_SECRET",
                "must be at least 32 characters",
            ));
        }

        let encryption_key: [u8; 32] = STANDARD
            .decode(required("ENCRYPTION_KEY")?.trim())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(ConfigError::Invalid(
                "ENCRYPTION_KEY",
                "must be 32 bytes, base64-encoded (openssl rand -base64 32)",
            ))?;

        let mongodb_db = get("MONGODB_DB").unwrap_or_else(|| "agentroom".into());

        let jwt_ttl_secs = match get("JWT_TTL_SECS") {
            None => 3600,
            Some(v) => v
                .parse::<u64>()
                .ok()
                .filter(|n| (60..=60 * 60 * 24 * 30).contains(n))
                .ok_or(ConfigError::Invalid(
                    "JWT_TTL_SECS",
                    "must be between 60 and 2592000",
                ))?,
        };

        let bind_addr = get("BIND_ADDR")
            .unwrap_or_else(|| "0.0.0.0:8080".into())
            .parse()
            .map_err(|_| ConfigError::Invalid("BIND_ADDR", "must be host:port"))?;

        let app_env = match get("APP_ENV").as_deref() {
            None | Some("development") => AppEnv::Development,
            Some("production") => AppEnv::Production,
            Some(_) => {
                return Err(ConfigError::Invalid(
                    "APP_ENV",
                    "must be development or production",
                ));
            }
        };

        let trust_proxy = match get("TRUST_PROXY").as_deref() {
            None | Some("false") | Some("0") => false,
            Some("true") | Some("1") => true,
            Some(_) => return Err(ConfigError::Invalid("TRUST_PROXY", "must be true or false")),
        };

        let agents_enabled = match get("AGENTS_ENABLED").as_deref() {
            None | Some("true") | Some("1") => true,
            Some("false") | Some("0") => false,
            Some(_) => {
                return Err(ConfigError::Invalid(
                    "AGENTS_ENABLED",
                    "must be true or false",
                ));
            }
        };

        Ok(Self {
            mongodb_uri,
            mongodb_db,
            jwt_secret: Secret::new(jwt_secret),
            jwt_ttl_secs,
            encryption_key: Secret::new(encryption_key),
            bind_addr,
            app_env,
            trust_proxy,
            rate_limits: RateLimits::default(),
            web_dir: get("WEB_DIR")
                .unwrap_or_else(|| "crates/web/dist".into())
                .into(),
            agents_enabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    // 32 zero bytes, base64.
    const ENC_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn base(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        let mut v = vec![
            ("MONGODB_URI", "mongodb://x"),
            ("JWT_SECRET", SECRET),
            ("ENCRYPTION_KEY", ENC_KEY),
        ];
        v.extend_from_slice(extra);
        v
    }

    #[test]
    fn loads_with_defaults() {
        let cfg = Config::from_lookup(lookup(&base(&[]))).unwrap();
        assert_eq!(cfg.mongodb_db, "agentroom");
        assert_eq!(cfg.jwt_ttl_secs, 3600);
        assert_eq!(cfg.app_env, AppEnv::Development);
        assert!(cfg.agents_enabled);
    }

    #[test]
    fn agents_can_be_switched_off_and_nonsense_is_rejected() {
        let off = Config::from_lookup(lookup(&base(&[("AGENTS_ENABLED", "false")]))).unwrap();
        assert!(!off.agents_enabled);
        let bad = Config::from_lookup(lookup(&base(&[("AGENTS_ENABLED", "maybe")]))).unwrap_err();
        assert_eq!(
            bad,
            ConfigError::Invalid("AGENTS_ENABLED", "must be true or false")
        );
    }

    #[test]
    fn fails_without_jwt_secret() {
        let err = Config::from_lookup(lookup(&[
            ("MONGODB_URI", "mongodb://x"),
            ("ENCRYPTION_KEY", ENC_KEY),
        ]))
        .unwrap_err();
        assert_eq!(err, ConfigError::Missing("JWT_SECRET"));
    }

    #[test]
    fn fails_with_short_jwt_secret() {
        let err = Config::from_lookup(lookup(&[
            ("MONGODB_URI", "mongodb://x"),
            ("JWT_SECRET", "short"),
        ]))
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid("JWT_SECRET", _)));
    }

    #[test]
    fn fails_without_mongodb_uri() {
        let err = Config::from_lookup(lookup(&[("JWT_SECRET", SECRET)])).unwrap_err();
        assert_eq!(err, ConfigError::Missing("MONGODB_URI"));
    }

    #[test]
    fn rejects_unknown_app_env() {
        let err = Config::from_lookup(lookup(&base(&[("APP_ENV", "staging")]))).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid("APP_ENV", _)));
    }

    #[test]
    fn fails_with_wrong_size_encryption_key() {
        let err = Config::from_lookup(lookup(&[
            ("MONGODB_URI", "mongodb://x"),
            ("JWT_SECRET", SECRET),
            ("ENCRYPTION_KEY", "c2hvcnQ="),
        ]))
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid("ENCRYPTION_KEY", _)));
    }

    #[test]
    fn debug_output_redacts_secrets() {
        let cfg = Config::from_lookup(lookup(&base(&[]))).unwrap();
        let printed = format!("{cfg:?}");
        assert!(!printed.contains(SECRET));
        assert!(printed.contains("[redacted]"));
    }
}
