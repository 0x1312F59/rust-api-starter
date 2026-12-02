//! Request extractors: validated JSON/query bodies and the authenticated
//! caller.

use std::net::{IpAddr, SocketAddr};

use application::{Actor, ClientMeta};
use axum::{
    Json,
    extract::{
        ConnectInfo, FromRequest, FromRequestParts, Query, Request, rejection::JsonRejection,
    },
    http::{header, request::Parts},
};
use domain::User;
use serde::de::DeserializeOwned;
use validator::Validate;

use crate::{error::ApiError, state::AppState};

/// JSON body that is deserialized *and* validated. Malformed JSON becomes a
/// `400`/`413`/`415` problem; validation failures a `422` with field errors.
pub struct ValidJson<T>(pub T);

impl<S, T> FromRequest<S> for ValidJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(|rej: JsonRejection| ApiError::Request(rej.status(), rej.body_text()))?;
        value.validate()?;
        Ok(Self(value))
    }
}

/// Query string that is deserialized and validated.
pub struct ValidQuery<T>(pub T);

impl<S, T> FromRequestParts<S> for ValidQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(|rej| ApiError::bad_request(rej.body_text()))?;
        value.validate()?;
        Ok(Self(value))
    }
}

/// The authenticated caller, from `Authorization: Bearer <access token>`.
pub struct AuthUser {
    pub actor: Actor,
    pub user: User,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                v.strip_prefix("Bearer ")
                    .or_else(|| v.strip_prefix("bearer "))
            })
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                application::ServiceError::Unauthorized("missing bearer token".into())
            })?;
        let (actor, user) = state.services.auth.authenticate(token).await?;
        Ok(Self { actor, user })
    }
}

/// User agent and IP of the caller, recorded on login sessions. The IP comes
/// from `X-Forwarded-For` / `X-Real-IP` only when
/// `server.trust_proxy_headers` is set.
pub struct ClientInfo(pub ClientMeta);

impl FromRequestParts<AppState> for ClientInfo {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let forwarded = || {
            header("x-forwarded-for")
                .and_then(|v| v.split(',').next().map(|s| s.trim().to_owned()))
                .or_else(|| header("x-real-ip"))
                .and_then(|v| v.parse::<IpAddr>().ok())
        };
        let peer = || {
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip())
        };
        let ip = if state.config.server.trust_proxy_headers {
            forwarded().or_else(peer)
        } else {
            peer()
        };
        Ok(Self(ClientMeta {
            user_agent: header("user-agent"),
            ip: ip.map(|ip| ip.to_string()),
        }))
    }
}
