use reqwest::{Method, StatusCode};
use serde_json::json;

use crate::common::{assert_problem, email, spawn};

#[tokio::test]
async fn register_validates_input_per_field() {
    let app = spawn().await;
    let (status, body) = app
        .call(
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({ "email": "not-an-email", "password": "short", "name": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_problem(&body, status);
    for field in ["email", "password", "name"] {
        assert!(
            body["errors"][field].is_array(),
            "missing error for {field}: {body}"
        );
    }
}

#[tokio::test]
async fn duplicate_email_is_rejected_case_insensitively() {
    let app = spawn().await;
    let addr = email("dup");
    let register = |e: String| {
        app.call(
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({ "email": e, "password": "password123", "name": "X" })),
        )
    };
    assert_eq!(register(addr.clone()).await.0, StatusCode::CREATED);
    let (status, body) = register(addr.to_uppercase()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_problem(&body, status);
}

#[tokio::test]
async fn login_failures_are_indistinguishable() {
    let app = spawn().await;
    let me = app.user().await;
    let (s1, b1) = app.login(&me.email, "wrong-password").await;
    let (s2, b2) = app.login(&email("ghost"), "password123").await;
    assert_eq!(s1, StatusCode::UNAUTHORIZED);
    assert_eq!(s2, StatusCode::UNAUTHORIZED);
    assert_eq!(b1["detail"], b2["detail"]);
}

#[tokio::test]
async fn me_requires_a_valid_token() {
    let app = spawn().await;
    let me = app.user().await;

    let (status, body) = app.get("/api/v1/auth/me", &me.token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["email"], me.email.as_str());
    assert_eq!(body["role"], "user");
    assert!(body.get("password_hash").is_none());

    let res = app
        .client
        .get(app.url("/api/v1/auth/me"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(res.headers()["www-authenticate"], "Bearer");
    assert_eq!(res.headers()["content-type"], "application/problem+json");

    let (status, _) = app.get("/api/v1/auth/me", "garbage.token.here").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn refresh_rotates_and_reuse_revokes_everything() {
    let app = spawn().await;
    let me = app.user().await;
    let refresh = |t: String| {
        app.call(
            Method::POST,
            "/api/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": t })),
        )
    };

    let (status, second) = refresh(me.refresh.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["token_type"], "Bearer");
    let second_refresh = second["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(second_refresh, me.refresh);

    // New access token works.
    let (status, _) = app
        .get("/api/v1/auth/me", second["access_token"].as_str().unwrap())
        .await;
    assert_eq!(status, StatusCode::OK);

    // Replaying the first refresh token is treated as theft ...
    let (status, body) = refresh(me.refresh.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body["detail"].as_str().unwrap().contains("reuse"));
    // ... and kills the legitimate successor too.
    assert_eq!(refresh(second_refresh).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_revokes_the_refresh_token() {
    let app = spawn().await;
    let me = app.user().await;
    let body = json!({ "refresh_token": me.refresh });
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/logout",
            None,
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // Idempotent.
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/logout",
            None,
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(Method::POST, "/api/v1/auth/refresh", None, Some(body))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
