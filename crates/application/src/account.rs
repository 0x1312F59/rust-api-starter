//! Self-service account management: email verification, password reset and
//! change, and the list of logged-in sessions.
//!
//! Email links carry a random single-use token; only its hash is stored.
//! Emails go through the job queue.

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use domain::{OneTimeToken, Repos, TokenPurpose, User, new_id, time};
use uuid::Uuid;

use crate::{
    Actor, ServiceError, ServiceResult,
    auth::{
        check_password_policy, hash_password, hash_token, normalize_email, random_token,
        verify_password,
    },
    jobs::JobQueue,
    mail,
};

#[derive(Debug, Clone)]
pub struct AccountConfig {
    /// Shown in email subjects.
    pub app_name: String,
    /// Base URL of the client app. Links are `{frontend_url}/verify-email?token=...`
    /// and `{frontend_url}/reset-password?token=...`.
    pub frontend_url: String,
    pub verify_ttl: TimeDelta,
    pub reset_ttl: TimeDelta,
}

/// A logged-in device, as shown to its user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    /// Last login or token refresh.
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    /// The session making this request.
    pub current: bool,
}

#[derive(Clone)]
pub struct AccountService {
    repos: Repos,
    jobs: JobQueue,
    cfg: Arc<AccountConfig>,
}

impl AccountService {
    pub fn new(repos: Repos, jobs: JobQueue, cfg: AccountConfig) -> Self {
        Self {
            repos,
            jobs,
            cfg: Arc::new(cfg),
        }
    }

    /// Emails a fresh verification link; earlier links stop working.
    /// Does nothing for an already verified address.
    pub async fn send_verification(&self, user: &User) -> ServiceResult<()> {
        if user.email_verified_at.is_some() {
            return Ok(());
        }
        let token = self
            .issue(user.id, TokenPurpose::VerifyEmail, self.cfg.verify_ttl)
            .await?;
        let link = self.link("verify-email", &token);
        self.jobs
            .send_email(&mail::verify_email(
                &user.email,
                &user.name,
                &self.cfg.app_name,
                &link,
                self.cfg.verify_ttl.num_hours(),
            ))
            .await?;
        Ok(())
    }

    pub async fn resend_verification(&self, actor: &Actor) -> ServiceResult<()> {
        let user = self.user(actor.id).await?;
        if user.email_verified_at.is_some() {
            return Err(ServiceError::Conflict("email is already verified".into()));
        }
        self.send_verification(&user).await
    }

    pub async fn verify_email(&self, token: &str) -> ServiceResult<User> {
        let now = time::now();
        let record = self
            .repos
            .one_time_tokens
            .consume(&hash_token(token), TokenPurpose::VerifyEmail, now)
            .await?
            .ok_or_else(invalid_link)?;
        let mut user = self.user(record.user_id).await?;
        if user.email_verified_at.is_none() {
            user.email_verified_at = Some(now);
            user.updated_at = now;
            self.repos.users.update(&user).await?;
        }
        Ok(user)
    }

    /// Starts a password reset. Always succeeds, whether or not the email is
    /// registered, so the endpoint cannot be used to discover accounts.
    pub async fn forgot_password(&self, email: &str) -> ServiceResult<()> {
        let Ok(email) = normalize_email(email) else {
            return Ok(());
        };
        let Some(user) = self.repos.users.find_by_email(&email).await? else {
            return Ok(());
        };
        if !user.is_active {
            return Ok(());
        }
        let token = self
            .issue(user.id, TokenPurpose::ResetPassword, self.cfg.reset_ttl)
            .await?;
        let link = self.link("reset-password", &token);
        self.jobs
            .send_email(&mail::reset_password(
                &user.email,
                &user.name,
                &self.cfg.app_name,
                &link,
                self.cfg.reset_ttl.num_minutes(),
            ))
            .await?;
        Ok(())
    }

    /// Sets a new password from a reset link and signs out every session.
    /// Following the link also proves ownership of the address, so the email
    /// counts as verified.
    pub async fn reset_password(&self, token: &str, new_password: &str) -> ServiceResult<()> {
        check_password_policy(new_password)?;
        let now = time::now();
        let record = self
            .repos
            .one_time_tokens
            .consume(&hash_token(token), TokenPurpose::ResetPassword, now)
            .await?
            .ok_or_else(invalid_link)?;
        let mut user = self.user(record.user_id).await?;
        if !user.is_active {
            return Err(invalid_link());
        }
        user.password_hash = hash_password(new_password.to_owned()).await?;
        user.email_verified_at.get_or_insert(now);
        user.updated_at = now;
        self.repos.users.update(&user).await?;
        self.repos
            .one_time_tokens
            .invalidate(user.id, TokenPurpose::ResetPassword, now)
            .await?;
        self.repos
            .tokens
            .revoke_all_for_user(user.id, None, now)
            .await?;
        self.notify_password_changed(&user).await
    }

    /// Changes the password of a logged-in user and signs out their other
    /// sessions; the current one stays logged in.
    pub async fn change_password(
        &self,
        actor: &Actor,
        current_password: &str,
        new_password: &str,
    ) -> ServiceResult<()> {
        check_password_policy(new_password)?;
        let mut user = self.user(actor.id).await?;
        if !verify_password(current_password.to_owned(), user.password_hash.clone()).await? {
            return Err(ServiceError::Validation("current password is wrong".into()));
        }
        if current_password == new_password {
            return Err(ServiceError::Validation(
                "new password must differ from the current one".into(),
            ));
        }
        let now = time::now();
        user.password_hash = hash_password(new_password.to_owned()).await?;
        user.updated_at = now;
        self.repos.users.update(&user).await?;
        self.repos
            .tokens
            .revoke_all_for_user(user.id, actor.session_id, now)
            .await?;
        self.notify_password_changed(&user).await
    }

    /// Active sessions, most recently used first.
    pub async fn sessions(&self, actor: &Actor) -> ServiceResult<Vec<Session>> {
        let mut tokens = self
            .repos
            .tokens
            .list_active_for_user(actor.id, time::now())
            .await?;
        tokens.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        let mut seen = std::collections::HashSet::new();
        Ok(tokens
            .into_iter()
            .filter(|t| seen.insert(t.session_id))
            .map(|t| Session {
                id: t.session_id,
                started_at: t.session_started_at,
                last_seen_at: t.created_at,
                expires_at: t.expires_at,
                user_agent: t.user_agent,
                ip: t.ip,
                current: actor.session_id == Some(t.session_id),
            })
            .collect())
    }

    /// Signs out one session. Its access tokens stay valid until they expire
    /// (minutes); its refresh token stops working at once.
    pub async fn revoke_session(&self, actor: &Actor, session_id: Uuid) -> ServiceResult<()> {
        if self
            .repos
            .tokens
            .revoke_session(actor.id, session_id, time::now())
            .await?
        {
            Ok(())
        } else {
            Err(ServiceError::NotFound("session"))
        }
    }

    /// Signs out every session, including the current one.
    pub async fn logout_all(&self, actor: &Actor) -> ServiceResult<()> {
        self.repos
            .tokens
            .revoke_all_for_user(actor.id, None, time::now())
            .await?;
        Ok(())
    }

    async fn user(&self, id: Uuid) -> ServiceResult<User> {
        self.repos
            .users
            .find_by_id(id)
            .await?
            .ok_or(ServiceError::NotFound("user"))
    }

    /// Invalidates older tokens of the same purpose, then stores a new one.
    /// Returns the raw token for the email link.
    async fn issue(
        &self,
        user_id: Uuid,
        purpose: TokenPurpose,
        ttl: TimeDelta,
    ) -> ServiceResult<String> {
        let now = time::now();
        self.repos
            .one_time_tokens
            .invalidate(user_id, purpose, now)
            .await?;
        let raw = random_token()?;
        self.repos
            .one_time_tokens
            .insert(&OneTimeToken {
                id: new_id(),
                user_id,
                purpose,
                token_hash: hash_token(&raw),
                expires_at: now + ttl,
                used_at: None,
                created_at: now,
            })
            .await?;
        Ok(raw)
    }

    fn link(&self, path: &str, token: &str) -> String {
        format!(
            "{}/{path}?token={token}",
            self.cfg.frontend_url.trim_end_matches('/')
        )
    }

    async fn notify_password_changed(&self, user: &User) -> ServiceResult<()> {
        self.jobs
            .send_email(&mail::password_changed(
                &user.email,
                &user.name,
                &self.cfg.app_name,
            ))
            .await?;
        Ok(())
    }
}

fn invalid_link() -> ServiceError {
    ServiceError::Validation("the link is invalid or has expired".into())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use infra_memory::MemoryStore;

    use super::*;
    use crate::{
        AuthConfig, AuthService,
        auth::ClientMeta,
        jobs::{JobRunner, WorkerConfig},
        mail::{EmailMessage, Mailer},
    };

    #[derive(Default)]
    struct Outbox(Mutex<Vec<EmailMessage>>);

    #[async_trait]
    impl Mailer for Outbox {
        async fn send(&self, m: &EmailMessage) -> Result<(), String> {
            self.0.lock().unwrap().push(m.clone());
            Ok(())
        }
    }

    struct Fixture {
        auth: AuthService,
        account: AccountService,
        runner: JobRunner,
        outbox: Arc<Outbox>,
    }

    impl Fixture {
        fn new() -> Self {
            let repos = MemoryStore::repos();
            let outbox = Arc::new(Outbox::default());
            let auth = AuthService::new(
                repos.clone(),
                AuthConfig {
                    jwt_secret: "test-secret-test-secret-test-secret".into(),
                    issuer: "test".into(),
                    access_ttl: TimeDelta::minutes(15),
                    refresh_ttl: TimeDelta::days(7),
                    require_verified_email: false,
                },
            )
            .unwrap();
            let account = AccountService::new(
                repos.clone(),
                JobQueue::new(repos.clone()),
                AccountConfig {
                    app_name: "Test".into(),
                    frontend_url: "http://app.test/".into(),
                    verify_ttl: TimeDelta::hours(24),
                    reset_ttl: TimeDelta::minutes(30),
                },
            );
            let runner = JobRunner::with_defaults(repos, WorkerConfig::default(), outbox.clone());
            Self {
                auth,
                account,
                runner,
                outbox,
            }
        }

        /// Runs queued jobs and returns the token from the last email's link.
        async fn last_link_token(&self) -> String {
            self.runner.run_once().await.unwrap();
            let mails = self.outbox.0.lock().unwrap();
            let text = &mails.last().unwrap().text;
            let start = text.find("token=").unwrap() + 6;
            text[start..].split_whitespace().next().unwrap().to_owned()
        }
    }

    #[tokio::test]
    async fn verification_link_verifies_once() {
        let f = Fixture::new();
        let user = f.auth.register("a@b.io", "password123", "A").await.unwrap();
        f.account.send_verification(&user).await.unwrap();
        let token = f.last_link_token().await;
        assert!(
            f.outbox.0.lock().unwrap()[0]
                .text
                .contains("http://app.test/verify-email?token=")
        );

        let verified = f.account.verify_email(&token).await.unwrap();
        assert!(verified.email_verified_at.is_some());
        assert!(f.account.verify_email(&token).await.is_err(), "single use");
    }

    #[tokio::test]
    async fn reset_password_signs_out_everywhere() {
        let f = Fixture::new();
        f.auth.register("a@b.io", "password123", "A").await.unwrap();
        let (_, pair) = f
            .auth
            .login("a@b.io", "password123", ClientMeta::default())
            .await
            .unwrap();

        f.account.forgot_password("nobody@b.io").await.unwrap();
        f.account.forgot_password("A@B.io").await.unwrap();
        let token = f.last_link_token().await;
        assert_eq!(
            f.outbox.0.lock().unwrap().len(),
            1,
            "unknown email gets nothing"
        );

        f.account
            .reset_password(&token, "newpassword1")
            .await
            .unwrap();
        assert!(
            f.auth
                .refresh(&pair.refresh_token, ClientMeta::default())
                .await
                .is_err()
        );
        assert!(
            f.auth
                .login("a@b.io", "password123", ClientMeta::default())
                .await
                .is_err()
        );
        assert!(
            f.auth
                .login("a@b.io", "newpassword1", ClientMeta::default())
                .await
                .is_ok()
        );
        assert!(
            f.account
                .reset_password(&token, "another-one1")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn change_password_keeps_current_session_only() {
        let f = Fixture::new();
        f.auth.register("a@b.io", "password123", "A").await.unwrap();
        let (_, phone) = f
            .auth
            .login("a@b.io", "password123", ClientMeta::default())
            .await
            .unwrap();
        let (_, laptop) = f
            .auth
            .login(
                "a@b.io",
                "password123",
                ClientMeta {
                    user_agent: Some("laptop".into()),
                    ip: None,
                },
            )
            .await
            .unwrap();
        let (actor, _) = f.auth.authenticate(&laptop.access_token).await.unwrap();

        let sessions = f.account.sessions(&actor).await.unwrap();
        assert_eq!(sessions.len(), 2);
        assert!(sessions[0].current && sessions[0].user_agent.as_deref() == Some("laptop"));

        assert!(
            f.account
                .change_password(&actor, "wrong-pass", "newpassword1")
                .await
                .is_err()
        );
        f.account
            .change_password(&actor, "password123", "newpassword1")
            .await
            .unwrap();
        let laptop = f
            .auth
            .refresh(&laptop.refresh_token, ClientMeta::default())
            .await
            .unwrap();
        // The refreshed laptop token still belongs to the same session.
        let sessions = f.account.sessions(&actor).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(Some(sessions[0].id), actor.session_id);

        // Replaying the phone's revoked token counts as theft and signs out
        // everything, including the laptop.
        assert!(
            f.auth
                .refresh(&phone.refresh_token, ClientMeta::default())
                .await
                .is_err()
        );
        assert!(
            f.auth
                .refresh(&laptop.refresh_token, ClientMeta::default())
                .await
                .is_err()
        );
        assert!(f.account.sessions(&actor).await.unwrap().is_empty());
        let (_, again) = f
            .auth
            .login("a@b.io", "newpassword1", ClientMeta::default())
            .await
            .unwrap();
        let (actor, _) = f.auth.authenticate(&again.access_token).await.unwrap();
        let sessions = f.account.sessions(&actor).await.unwrap();
        f.account
            .revoke_session(&actor, sessions[0].id)
            .await
            .unwrap();
        assert!(f.account.sessions(&actor).await.unwrap().is_empty());
        assert!(matches!(
            f.account.revoke_session(&actor, sessions[0].id).await,
            Err(ServiceError::NotFound(_))
        ));
    }
}
