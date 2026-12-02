use std::net::SocketAddr;

use std::time::Duration;

use api::{
    AppState, Config,
    bootstrap::Store,
    config::{AppEnv, MailDriver},
    mail::MemoryMailer,
};
use application::EmailMessage;
use domain::Role;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::OnceCell;

pub struct TestApp {
    pub base: String,
    pub client: reqwest::Client,
    pub state: AppState,
    _dir: Option<TempDir>,
}

/// Migrations for a shared `TEST_DATABASE_URL` run once per test binary, so
/// parallel tests don't race on creating the schema.
static SHARED_SCHEMA: OnceCell<()> = OnceCell::const_new();

pub async fn spawn() -> TestApp {
    spawn_with(|_| {}).await
}

pub async fn spawn_with(customize: impl FnOnce(&mut Config)) -> TestApp {
    let mut cfg = Config {
        env: AppEnv::Test,
        ..Config::default()
    };
    cfg.rate_limit.enabled = false;
    cfg.database.max_connections = 4;
    cfg.mail.driver = MailDriver::Memory;
    cfg.jobs.poll_interval_ms = 50;
    cfg.account.frontend_url = "http://app.test".into();

    let dir = match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => {
            cfg.database.url = url;
            cfg.database.auto_migrate = false;
            let db = cfg.database.clone();
            SHARED_SCHEMA
                .get_or_init(|| async move {
                    let store = Store::connect(&db).await.expect("connect test database");
                    store.migrate_up().await.expect("migrate test database");
                })
                .await;
            None
        }
        Err(_) => {
            let dir = tempfile::tempdir().unwrap();
            cfg.database.url = format!("sqlite://{}/test.db?mode=rwc", dir.path().display());
            cfg.database.auto_migrate = true;
            Some(dir)
        }
    };
    customize(&mut cfg);

    let state = AppState::from_config(cfg).await.expect("build app state");
    // Each test runs a worker, as `app serve` would. Workers share the queue
    // (and, with a shared database, each other's jobs); the memory mailer's
    // outbox is process-wide, so every email still lands where tests look.
    let worker = state.worker.clone();
    tokio::spawn(async move { worker.run(std::future::pending()).await });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    TestApp {
        base: format!("http://{addr}"),
        client: reqwest::Client::new(),
        state,
        _dir: dir,
    }
}

/// A unique email, so tests sharing one database never collide.
pub fn email(tag: &str) -> String {
    format!("{tag}-{}@example.com", uuid::Uuid::now_v7().simple())
}

pub struct Session {
    pub token: String,
    pub refresh: String,
    pub id: String,
    pub email: String,
}

impl TestApp {
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Sends a request and returns the status and the JSON body (or `null`).
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self.client.request(method, self.url(path));
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, json)
    }

    pub async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, Some(token), None).await
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, Some(token), Some(body)).await
    }

    pub async fn patch(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::PATCH, path, Some(token), Some(body))
            .await
    }

    pub async fn delete(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call(Method::DELETE, path, Some(token), None).await
    }

    pub async fn login(&self, email: &str, password: &str) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "email": email, "password": password })),
        )
        .await
    }

    /// Registers a fresh user through the API and logs in.
    pub async fn user(&self) -> Session {
        let email = email("user");
        let (status, _) = self
            .call(
                Method::POST,
                "/api/v1/auth/register",
                None,
                Some(json!({ "email": email, "password": "password123", "name": "Test User" })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        self.session(&email).await
    }

    /// Creates an admin directly through the service layer and logs in.
    pub async fn admin(&self) -> Session {
        let email = email("admin");
        self.state
            .services
            .auth
            .create_user(&email, "password123", "Test Admin", Role::Admin)
            .await
            .unwrap();
        self.session(&email).await
    }

    /// Logs in an existing account (password `password123`).
    pub async fn session_for(&self, email: &str) -> Session {
        self.session(email).await
    }

    async fn session(&self, email: &str) -> Session {
        let (status, body) = self.login(email, "password123").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        Session {
            token: body["access_token"].as_str().unwrap().to_owned(),
            refresh: body["refresh_token"].as_str().unwrap().to_owned(),
            id: body["user"]["id"].as_str().unwrap().to_owned(),
            email: email.to_owned(),
        }
    }
}

/// Waits for the worker to deliver an email to `to` whose subject contains
/// `subject`.
pub async fn wait_email(to: &str, subject: &str) -> EmailMessage {
    for _ in 0..200 {
        if let Some(m) = MemoryMailer::global()
            .sent_to(to)
            .into_iter()
            .rev()
            .find(|m| m.subject.contains(subject))
        {
            return m;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no `{subject}` email for {to}");
}

/// Like [`wait_email`], returning the token from the email's link.
pub async fn email_token(to: &str, subject: &str) -> String {
    let m = wait_email(to, subject).await;
    let start = m.text.find("token=").expect("link with token") + "token=".len();
    m.text[start..]
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

/// Number of emails delivered to `to` so far.
pub fn emails_to(to: &str) -> usize {
    MemoryMailer::global().sent_to(to).len()
}

/// Asserts the body is an RFC 9457 problem with the given status.
pub fn assert_problem(body: &Value, status: StatusCode) {
    assert_eq!(
        body["status"],
        status.as_u16(),
        "not a {status} problem: {body}"
    );
    assert_eq!(body["type"], "about:blank");
    assert!(body["title"].is_string());
}
