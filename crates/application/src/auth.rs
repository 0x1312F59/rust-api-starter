//! Authentication: Argon2id password hashing, short-lived JWT access tokens
//! and rotating, revocable refresh tokens.
//!
//! Refresh tokens are random 256-bit values; only their SHA-256 hash is
//! stored. Every refresh rotates the token. Presenting an already-rotated
//! token is treated as theft: all of the user's refresh tokens are revoked.

use std::sync::{Arc, OnceLock};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use domain::{RefreshToken, Repos, Role, User, new_id, time};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Actor, ServiceError, ServiceResult};

pub const MIN_PASSWORD_LEN: usize = 8;
pub const MAX_PASSWORD_LEN: usize = 128;

#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// HMAC secret for HS256. At least 32 bytes in production.
    pub jwt_secret: String,
    pub issuer: String,
    pub access_ttl: TimeDelta,
    pub refresh_ttl: TimeDelta,
    /// Refuse to log in users who have not verified their email.
    pub require_verified_email: bool,
}

/// Where a login or refresh came from; stored on the session so users can
/// recognise (and revoke) their devices.
#[derive(Debug, Clone, Default)]
pub struct ClientMeta {
    pub user_agent: Option<String>,
    pub ip: Option<String>,
}

impl ClientMeta {
    fn clean(value: Option<String>, max: usize) -> Option<String> {
        value
            .map(|v| {
                v.chars()
                    .filter(|c| !c.is_control())
                    .take(max)
                    .collect::<String>()
            })
            .filter(|v| !v.trim().is_empty())
    }
}

/// JWT access-token claims.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Claims {
    pub sub: Uuid,
    pub role: Role,
    pub iss: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: Uuid,
    /// Session id, shared by every token of one login.
    pub sid: Uuid,
}

#[derive(Debug, Clone)]
pub struct TokenPair {
    pub access_token: String,
    pub access_expires_in: i64,
    pub refresh_token: String,
    pub refresh_expires_in: i64,
}

struct Keys {
    encoding: EncodingKey,
    decoding: DecodingKey,
    validation: Validation,
}

#[derive(Clone)]
pub struct AuthService {
    repos: Repos,
    cfg: Arc<AuthConfig>,
    keys: Arc<Keys>,
}

impl AuthService {
    /// Fails when the JWT secret cannot be used as an HMAC key.
    pub fn new(repos: Repos, cfg: AuthConfig) -> ServiceResult<Self> {
        let key_err =
            |e: jsonwebtoken::errors::Error| ServiceError::Internal(format!("jwt key: {e}"));
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_issuer(&[cfg.issuer.as_str()]);
        validation.set_required_spec_claims(&["exp", "iss", "sub"]);
        validation.leeway = 5;
        let keys = Keys {
            encoding: EncodingKey::from_secret(cfg.jwt_secret.as_bytes()).map_err(key_err)?,
            decoding: DecodingKey::from_secret(cfg.jwt_secret.as_bytes()).map_err(key_err)?,
            validation,
        };
        Ok(Self {
            repos,
            cfg: Arc::new(cfg),
            keys: Arc::new(keys),
        })
    }

    /// Creates a user with the given role. Used by registration (always
    /// [`Role::User`]) and by the CLI to bootstrap admins.
    pub async fn create_user(
        &self,
        email: &str,
        password: &str,
        name: &str,
        role: Role,
    ) -> ServiceResult<User> {
        let email = normalize_email(email)?;
        let name = crate::required_text("name", name, 100)?;
        check_password_policy(password)?;
        let password_hash = hash_password(password.to_owned()).await?;
        let now = time::now();
        let user = User {
            id: new_id(),
            email,
            password_hash,
            name,
            role,
            is_active: true,
            email_verified_at: None,
            created_at: now,
            updated_at: now,
        };
        self.repos.users.create(&user).await.map_err(|e| match e {
            domain::RepoError::Conflict(_) => {
                ServiceError::Conflict("email is already registered".into())
            }
            other => other.into(),
        })?;
        Ok(user)
    }

    pub async fn register(&self, email: &str, password: &str, name: &str) -> ServiceResult<User> {
        self.create_user(email, password, name, Role::User).await
    }

    pub async fn login(
        &self,
        email: &str,
        password: &str,
        meta: ClientMeta,
    ) -> ServiceResult<(User, TokenPair)> {
        let email = email.trim().to_lowercase();
        let user = self.repos.users.find_by_email(&email).await?;

        // Verify against a dummy hash when the user does not exist so the
        // response time does not reveal which emails are registered.
        let hash = user
            .as_ref()
            .map_or_else(|| dummy_hash().to_owned(), |u| u.password_hash.clone());
        let ok = verify_password(password.to_owned(), hash).await?;

        let user = match user {
            Some(u) if ok => u,
            _ => return Err(ServiceError::InvalidCredentials),
        };
        if !user.is_active {
            return Err(ServiceError::Unauthorized("account is disabled".into()));
        }
        if self.cfg.require_verified_email && user.email_verified_at.is_none() {
            return Err(ServiceError::Forbidden(
                "verify your email address before logging in".into(),
            ));
        }
        let pair = self.issue_pair(&user, meta).await?;
        Ok((user, pair))
    }

    /// Exchanges a refresh token for a new pair, rotating the refresh token.
    pub async fn refresh(&self, refresh_token: &str, meta: ClientMeta) -> ServiceResult<TokenPair> {
        let invalid = || ServiceError::Unauthorized("invalid refresh token".into());
        let now = time::now();
        let stored = self
            .repos
            .tokens
            .find_by_hash(&hash_token(refresh_token))
            .await?
            .ok_or_else(invalid)?;

        if stored.revoked_at.is_some() {
            self.revoke_family(stored.user_id, now).await?;
            return Err(ServiceError::Unauthorized(
                "refresh token reuse detected".into(),
            ));
        }
        if stored.expires_at <= now {
            return Err(ServiceError::Unauthorized("refresh token expired".into()));
        }
        let user = self
            .repos
            .users
            .find_by_id(stored.user_id)
            .await?
            .filter(|u| u.is_active)
            .ok_or_else(invalid)?;

        // The new token continues the same session.
        let (raw, mut record) = self.new_refresh_token(user.id, now, meta)?;
        record.session_id = stored.session_id;
        record.session_started_at = stored.session_started_at;
        if !self.repos.tokens.rotate(stored.id, &record, now).await? {
            // Lost a race against another refresh with the same token.
            self.revoke_family(user.id, now).await?;
            return Err(ServiceError::Unauthorized(
                "refresh token reuse detected".into(),
            ));
        }
        Ok(TokenPair {
            access_token: self.access_token(&user, record.session_id, now)?,
            access_expires_in: self.cfg.access_ttl.num_seconds(),
            refresh_token: raw,
            refresh_expires_in: self.cfg.refresh_ttl.num_seconds(),
        })
    }

    /// Revokes a refresh token. Idempotent; unknown tokens are ignored.
    pub async fn logout(&self, refresh_token: &str) -> ServiceResult<()> {
        if let Some(t) = self
            .repos
            .tokens
            .find_by_hash(&hash_token(refresh_token))
            .await?
        {
            self.repos.tokens.revoke(t.id, time::now()).await?;
        }
        Ok(())
    }

    /// Validates an access token and loads the caller.
    ///
    /// The user is re-read on every request so a role change or a disabled
    /// account takes effect immediately, not when the token expires.
    pub async fn authenticate(&self, access_token: &str) -> ServiceResult<(Actor, User)> {
        let claims = self.decode(access_token)?;
        let user = self
            .repos
            .users
            .find_by_id(claims.sub)
            .await?
            .filter(|u| u.is_active)
            .ok_or_else(|| ServiceError::Unauthorized("user not found or disabled".into()))?;
        let mut actor = Actor::from(&user);
        actor.session_id = Some(claims.sid);
        Ok((actor, user))
    }

    pub fn decode(&self, access_token: &str) -> ServiceResult<Claims> {
        jsonwebtoken::decode::<Claims>(access_token, &self.keys.decoding, &self.keys.validation)
            .map(|d| d.claims)
            .map_err(|e| ServiceError::Unauthorized(format!("invalid access token: {e}")))
    }

    async fn issue_pair(&self, user: &User, meta: ClientMeta) -> ServiceResult<TokenPair> {
        let now = time::now();
        let (raw, record) = self.new_refresh_token(user.id, now, meta)?;
        self.repos.tokens.insert(&record).await?;
        Ok(TokenPair {
            access_token: self.access_token(user, record.session_id, now)?,
            access_expires_in: self.cfg.access_ttl.num_seconds(),
            refresh_token: raw,
            refresh_expires_in: self.cfg.refresh_ttl.num_seconds(),
        })
    }

    fn access_token(&self, user: &User, sid: Uuid, now: DateTime<Utc>) -> ServiceResult<String> {
        let claims = Claims {
            sub: user.id,
            role: user.role,
            iss: self.cfg.issuer.clone(),
            iat: now.timestamp(),
            exp: (now + self.cfg.access_ttl).timestamp(),
            jti: new_id(),
            sid,
        };
        jsonwebtoken::encode(&Header::new(Algorithm::HS256), &claims, &self.keys.encoding)
            .map_err(|e| ServiceError::Internal(format!("jwt encode: {e}")))
    }

    /// A new token that starts its own session; `refresh` overrides the
    /// session fields to continue an existing one.
    fn new_refresh_token(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
        meta: ClientMeta,
    ) -> ServiceResult<(String, RefreshToken)> {
        let raw = random_token()?;
        let id = new_id();
        let record = RefreshToken {
            id,
            user_id,
            token_hash: hash_token(&raw),
            expires_at: now + self.cfg.refresh_ttl,
            revoked_at: None,
            created_at: now,
            session_id: id,
            session_started_at: now,
            user_agent: ClientMeta::clean(meta.user_agent, 255),
            ip: ClientMeta::clean(meta.ip, 64),
        };
        Ok((raw, record))
    }

    async fn revoke_family(&self, user_id: Uuid, now: DateTime<Utc>) -> ServiceResult<()> {
        tracing::warn!(%user_id, "refresh token reuse detected, revoking all sessions");
        self.repos
            .tokens
            .revoke_all_for_user(user_id, None, now)
            .await?;
        Ok(())
    }
}

pub(crate) fn normalize_email(email: &str) -> ServiceResult<String> {
    let email = email.trim().to_lowercase();
    let valid = email.len() <= 254
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if valid {
        Ok(email)
    } else {
        Err(ServiceError::Validation("email is not valid".into()))
    }
}

pub fn check_password_policy(password: &str) -> ServiceResult<()> {
    let len = password.chars().count();
    if !(MIN_PASSWORD_LEN..=MAX_PASSWORD_LEN).contains(&len) {
        return Err(ServiceError::Validation(format!(
            "password must be {MIN_PASSWORD_LEN}-{MAX_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

/// 256 random bits, base64url-encoded.
pub(crate) fn random_token() -> ServiceResult<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| ServiceError::Internal(format!("rng: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn hash_token(raw: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(raw.as_bytes()))
}

/// Argon2 is deliberately slow; run it off the async executor.
pub(crate) async fn hash_password(password: String) -> ServiceResult<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| ServiceError::Internal(format!("argon2 hash: {e}")))
    })
    .await
    .map_err(|e| ServiceError::Internal(format!("hash task: {e}")))?
}

pub(crate) async fn verify_password(password: String, hash: String) -> ServiceResult<bool> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .verify_password(password.as_bytes(), hash.as_str())
            .is_ok()
    })
    .await
    .map_err(|e| ServiceError::Internal(format!("verify task: {e}")))
}

fn dummy_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        Argon2::default()
            .hash_password(b"dummy-password-for-timing")
            .map(|h| h.to_string())
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use infra_memory::MemoryStore;

    fn service() -> AuthService {
        AuthService::new(
            MemoryStore::repos(),
            AuthConfig {
                jwt_secret: "test-secret-test-secret-test-secret".into(),
                issuer: "test".into(),
                access_ttl: TimeDelta::minutes(15),
                refresh_ttl: TimeDelta::days(7),
                require_verified_email: false,
            },
        )
        .unwrap()
    }

    #[tokio::test]
    async fn register_login_authenticate() {
        let auth = service();
        let user = auth
            .register(" Alice@Example.COM ", "password123", "Alice")
            .await
            .unwrap();
        assert_eq!(user.email, "alice@example.com");
        assert_ne!(user.password_hash, "password123");

        let (_, pair) = auth
            .login("alice@example.com", "password123", ClientMeta::default())
            .await
            .unwrap();
        let (actor, _) = auth.authenticate(&pair.access_token).await.unwrap();
        assert_eq!(actor.id, user.id);
        assert_eq!(actor.role, Role::User);
    }

    #[tokio::test]
    async fn duplicate_email_conflicts() {
        let auth = service();
        auth.register("a@b.io", "password123", "A").await.unwrap();
        let err = auth
            .register("A@B.io", "password123", "A")
            .await
            .unwrap_err();
        assert!(matches!(err, ServiceError::Conflict(_)));
    }

    #[tokio::test]
    async fn wrong_password_and_unknown_email_look_the_same() {
        let auth = service();
        auth.register("a@b.io", "password123", "A").await.unwrap();
        let e1 = auth
            .login("a@b.io", "wrong-password", ClientMeta::default())
            .await
            .unwrap_err();
        let e2 = auth
            .login("nobody@b.io", "password123", ClientMeta::default())
            .await
            .unwrap_err();
        assert!(matches!(e1, ServiceError::InvalidCredentials));
        assert!(matches!(e2, ServiceError::InvalidCredentials));
    }

    #[tokio::test]
    async fn refresh_rotates_and_detects_reuse() {
        let auth = service();
        auth.register("a@b.io", "password123", "A").await.unwrap();
        let (_, first) = auth
            .login("a@b.io", "password123", ClientMeta::default())
            .await
            .unwrap();

        let second = auth
            .refresh(&first.refresh_token, ClientMeta::default())
            .await
            .unwrap();
        assert_ne!(second.refresh_token, first.refresh_token);

        // Replaying the rotated token revokes the whole family ...
        let err = auth
            .refresh(&first.refresh_token, ClientMeta::default())
            .await
            .unwrap_err();
        assert!(matches!(err, ServiceError::Unauthorized(m) if m.contains("reuse")));
        // ... including the token that was still valid.
        assert!(
            auth.refresh(&second.refresh_token, ClientMeta::default())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn logout_revokes_refresh_token() {
        let auth = service();
        auth.register("a@b.io", "password123", "A").await.unwrap();
        let (_, pair) = auth
            .login("a@b.io", "password123", ClientMeta::default())
            .await
            .unwrap();
        auth.logout(&pair.refresh_token).await.unwrap();
        assert!(
            auth.refresh(&pair.refresh_token, ClientMeta::default())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn tampered_token_is_rejected() {
        let auth = service();
        auth.register("a@b.io", "password123", "A").await.unwrap();
        let (_, pair) = auth
            .login("a@b.io", "password123", ClientMeta::default())
            .await
            .unwrap();
        let mut token = pair.access_token;
        token.push('x');
        assert!(auth.authenticate(&token).await.is_err());
    }

    #[tokio::test]
    async fn policy_rejects_short_passwords() {
        let err = service()
            .register("a@b.io", "short", "A")
            .await
            .unwrap_err();
        assert!(matches!(err, ServiceError::Validation(_)));
    }
}
