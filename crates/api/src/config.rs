//! Layered configuration: built-in defaults → `config/default.toml` →
//! `config/{APP_ENV}.toml` → environment variables.
//!
//! Environment variables use the `APP_` prefix and `__` for nesting, e.g.
//! `APP_DATABASE__URL`, `APP_JWT__SECRET`, `APP_SERVER__PORT`. The common
//! names `DATABASE_URL` and `PORT` are accepted as shortcuts.

use std::{net::SocketAddr, path::Path, time::Duration};

use anyhow::{Context, bail};
use figment::{
    Figment,
    providers::{Env, Format, Serialized, Toml},
};
use serde::{Deserialize, Serialize};

pub const DEV_JWT_SECRET: &str = "dev-only-insecure-secret-change-me-0123456789";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppEnv {
    Development,
    Test,
    Production,
}

impl AppEnv {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Test => "test",
            Self::Production => "production",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub env: AppEnv,
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub jwt: JwtConfig,
    pub account: AccountConfig,
    pub mail: MailConfig,
    pub jobs: JobsConfig,
    pub security: SecurityConfig,
    pub cors: CorsConfig,
    pub rate_limit: RateLimitConfig,
    pub docs: DocsConfig,
    pub metrics: MetricsConfig,
    pub log: LogConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Requests running longer than this get `408 Request Timeout`.
    pub request_timeout_secs: u64,
    /// Maximum request body size in bytes (`413` above it).
    pub body_limit_bytes: usize,
    /// Trust `X-Forwarded-For` / `X-Real-IP` for client IPs (rate limiting).
    /// Enable only behind a reverse proxy that sets these headers.
    pub trust_proxy_headers: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    /// Backend is chosen by scheme: `postgres://`, `mysql://`, `mariadb://`,
    /// `sqlite://`, `mongodb://`, `mongodb+srv://` or `memory://`.
    pub url: String,
    pub max_connections: u32,
    pub connect_timeout_secs: u64,
    /// Run migrations (or create MongoDB indexes) on startup.
    pub auto_migrate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtConfig {
    pub secret: String,
    pub issuer: String,
    pub access_ttl_secs: i64,
    pub refresh_ttl_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    /// Product name used in email subjects.
    pub app_name: String,
    /// Base URL of the client app that handles the email links
    /// (`/verify-email?token=...`, `/reset-password?token=...`).
    pub frontend_url: String,
    pub verify_ttl_secs: i64,
    pub reset_ttl_secs: i64,
    /// Refuse to log in until the email address is verified.
    pub require_verified_email: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailDriver {
    /// Write emails to the log (development).
    Log,
    /// Send through an SMTP server.
    Smtp,
    /// Keep emails in process memory (tests).
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    /// Plain connection upgraded with STARTTLS (port 587). Required.
    Starttls,
    /// TLS from the first byte (port 465).
    Tls,
    /// No encryption: local relays and Mailpit only.
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailConfig {
    pub driver: MailDriver,
    /// `From` header, e.g. `"Acme <no-reply@acme.dev>"`.
    pub from: String,
    pub smtp: SmtpConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub username: Option<String>,
    pub password: Option<String>,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobsConfig {
    /// Run the job worker inside `app serve`. Turn off when running
    /// dedicated `app worker` processes instead.
    pub embedded_worker: bool,
    pub poll_interval_ms: u64,
    pub batch_size: u32,
    /// A claimed job is handed to another worker after this long.
    pub lock_secs: i64,
    /// Finished jobs are deleted after this many days.
    pub retention_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    /// Send `Strict-Transport-Security`. Enable only when served over HTTPS.
    pub hsts: bool,
    /// How long a stored `Idempotency-Key` response is replayed.
    pub idempotency_ttl_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorsConfig {
    /// Allowed origins; `["*"]` allows any origin.
    pub origins: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RateLimitConfig {
    pub enabled: bool,
    /// Sustained requests per second per client IP.
    pub per_second: u64,
    /// Requests a client may burst above the sustained rate.
    pub burst: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocsConfig {
    /// Serve `/docs` (Swagger UI), `/scalar` and `/openapi.json`.
    pub enabled: bool,
    /// Optional `user:password` protecting the docs with HTTP Basic auth.
    pub basic_auth: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsConfig {
    /// Serve Prometheus metrics on `/metrics`.
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Pretty,
    Json,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogConfig {
    pub format: LogFormat,
    /// `tracing` filter directive; `RUST_LOG` overrides it.
    pub level: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            env: AppEnv::Development,
            server: ServerConfig {
                host: "0.0.0.0".into(),
                port: 8080,
                request_timeout_secs: 30,
                body_limit_bytes: 1024 * 1024,
                trust_proxy_headers: false,
            },
            database: DatabaseConfig {
                url: "sqlite://app.db?mode=rwc".into(),
                max_connections: 10,
                connect_timeout_secs: 5,
                auto_migrate: true,
            },
            jwt: JwtConfig {
                secret: DEV_JWT_SECRET.into(),
                issuer: "rust-api-starter".into(),
                access_ttl_secs: 15 * 60,
                refresh_ttl_secs: 30 * 24 * 3600,
            },
            account: AccountConfig {
                app_name: "Rust API Starter".into(),
                frontend_url: "http://localhost:3000".into(),
                verify_ttl_secs: 24 * 3600,
                reset_ttl_secs: 30 * 60,
                require_verified_email: false,
            },
            mail: MailConfig {
                driver: MailDriver::Log,
                from: "Rust API Starter <no-reply@localhost>".into(),
                smtp: SmtpConfig {
                    host: "localhost".into(),
                    port: 587,
                    tls: SmtpTls::Starttls,
                    username: None,
                    password: None,
                    timeout_secs: 10,
                },
            },
            jobs: JobsConfig {
                embedded_worker: true,
                poll_interval_ms: 1000,
                batch_size: 10,
                lock_secs: 300,
                retention_days: 7,
            },
            security: SecurityConfig {
                hsts: false,
                idempotency_ttl_secs: 24 * 3600,
            },
            cors: CorsConfig {
                origins: vec!["*".into()],
            },
            rate_limit: RateLimitConfig {
                enabled: true,
                per_second: 20,
                burst: 40,
            },
            docs: DocsConfig {
                enabled: true,
                basic_auth: None,
            },
            metrics: MetricsConfig { enabled: true },
            log: LogConfig {
                format: LogFormat::Pretty,
                level: "info,api=debug,tower_http=info".into(),
            },
        }
    }
}

impl Config {
    /// Loads configuration from files in `config/` (or `APP_CONFIG_DIR`) and
    /// the environment, then validates it.
    pub fn load() -> anyhow::Result<Self> {
        let dir = std::env::var("APP_CONFIG_DIR").unwrap_or_else(|_| "config".into());
        let env = std::env::var("APP_ENV").unwrap_or_else(|_| "development".into());
        let figment = Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::file(Path::new(&dir).join("default.toml")))
            .merge(Toml::file(Path::new(&dir).join(format!("{env}.toml"))))
            .merge(
                Env::raw()
                    .only(&["DATABASE_URL"])
                    .map(|_| "database.url".into()),
            )
            .merge(Env::raw().only(&["PORT"]).map(|_| "server.port".into()))
            .merge(Env::prefixed("APP_").split("__"));
        Self::from_figment(figment)
    }

    pub fn from_figment(figment: Figment) -> anyhow::Result<Self> {
        let mut cfg: Self = figment.extract().context("invalid configuration")?;
        // `APP_DOCS__BASIC_AUTH=` (set but empty, common in compose files)
        // means "not set".
        if cfg
            .docs
            .basic_auth
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            cfg.docs.basic_auth = None;
        }
        for v in [&mut cfg.mail.smtp.username, &mut cfg.mail.smtp.password] {
            if v.as_deref().is_some_and(|s| s.is_empty()) {
                *v = None;
            }
        }
        cfg.validate()?;
        Ok(cfg)
    }

    /// Fails fast on settings that would be insecure or unusable.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.database.url.trim().is_empty() {
            bail!("database.url must be set");
        }
        if self.jwt.secret.len() < 32 {
            bail!("jwt.secret must be at least 32 bytes");
        }
        if self.env == AppEnv::Production && self.jwt.secret == DEV_JWT_SECRET {
            bail!("jwt.secret still has the development default; set APP_JWT__SECRET");
        }
        if self.jwt.access_ttl_secs <= 0 || self.jwt.refresh_ttl_secs <= 0 {
            bail!("jwt token lifetimes must be positive");
        }
        if self.rate_limit.enabled
            && (self.rate_limit.per_second == 0 || self.rate_limit.burst == 0)
        {
            bail!("rate_limit.per_second and rate_limit.burst must be positive");
        }
        if self.account.verify_ttl_secs <= 0
            || self.account.reset_ttl_secs <= 0
            || self.security.idempotency_ttl_secs <= 0
        {
            bail!("account and idempotency lifetimes must be positive");
        }
        if !self.account.frontend_url.starts_with("http://")
            && !self.account.frontend_url.starts_with("https://")
        {
            bail!("account.frontend_url must be an http(s) URL");
        }
        if self.jobs.batch_size == 0 || self.jobs.lock_secs <= 0 || self.jobs.poll_interval_ms == 0
        {
            bail!("jobs.batch_size, jobs.lock_secs and jobs.poll_interval_ms must be positive");
        }
        if self.env == AppEnv::Production && self.mail.driver == MailDriver::Memory {
            bail!("mail.driver = \"memory\" is for tests; use smtp (or log) in production");
        }
        if let Some(creds) = &self.docs.basic_auth
            && !creds.contains(':')
        {
            bail!("docs.basic_auth must look like `user:password`");
        }
        Ok(())
    }

    pub fn addr(&self) -> anyhow::Result<SocketAddr> {
        format!("{}:{}", self.server.host, self.server.port)
            .parse()
            .with_context(|| {
                format!(
                    "invalid server address {}:{}",
                    self.server.host, self.server.port
                )
            })
    }

    pub fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.server.request_timeout_secs)
    }

    pub fn auth_config(&self) -> application::AuthConfig {
        application::AuthConfig {
            jwt_secret: self.jwt.secret.clone(),
            issuer: self.jwt.issuer.clone(),
            access_ttl: chrono::TimeDelta::seconds(self.jwt.access_ttl_secs),
            refresh_ttl: chrono::TimeDelta::seconds(self.jwt.refresh_ttl_secs),
            require_verified_email: self.account.require_verified_email,
        }
    }

    pub fn account_config(&self) -> application::AccountConfig {
        application::AccountConfig {
            app_name: self.account.app_name.clone(),
            frontend_url: self.account.frontend_url.clone(),
            verify_ttl: chrono::TimeDelta::seconds(self.account.verify_ttl_secs),
            reset_ttl: chrono::TimeDelta::seconds(self.account.reset_ttl_secs),
        }
    }

    pub fn worker_config(&self) -> application::WorkerConfig {
        application::WorkerConfig {
            poll_interval: Duration::from_millis(self.jobs.poll_interval_ms),
            batch_size: self.jobs.batch_size,
            lock_for: chrono::TimeDelta::seconds(self.jobs.lock_secs),
            retention: chrono::TimeDelta::days(self.jobs.retention_days),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        Config::default().validate().unwrap();
    }

    #[test]
    fn production_rejects_dev_secret() {
        let cfg = Config {
            env: AppEnv::Production,
            ..Config::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    #[allow(clippy::result_large_err)] // figment::Jail's closure signature
    fn nested_env_overrides() {
        figment::Jail::expect_with(|jail| {
            jail.set_env("APP_DATABASE__URL", "postgres://u:p@db/app");
            jail.set_env("APP_RATE_LIMIT__BURST", "7");
            jail.set_env("PORT", "9000");
            jail.set_env("APP_DOCS__BASIC_AUTH", "");
            let cfg = Config::load().map_err(|e| e.to_string())?;
            assert_eq!(cfg.database.url, "postgres://u:p@db/app");
            assert_eq!(cfg.rate_limit.burst, 7);
            assert_eq!(cfg.server.port, 9000);
            assert_eq!(cfg.docs.basic_auth, None);
            Ok(())
        });
    }
}
