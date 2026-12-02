use reqwest::{Method, StatusCode};
use serde_json::json;

use crate::common::{assert_problem, email_token, emails_to, spawn, spawn_with, wait_email};

#[tokio::test]
async fn registration_sends_a_verification_link() {
    let app = spawn().await;
    let me = app.user().await;

    let (_, body) = app.get("/api/v1/auth/me", &me.token).await;
    assert!(body["email_verified_at"].is_null());

    let token = email_token(&me.email, "Verify").await;
    let (status, body) = app
        .call(
            Method::POST,
            "/api/v1/auth/verify-email",
            None,
            Some(json!({ "token": token })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["email_verified_at"].is_string());

    // Single use.
    let (status, body) = app
        .call(
            Method::POST,
            "/api/v1/auth/verify-email",
            None,
            Some(json!({ "token": token })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_problem(&body, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/verify-email/resend",
            Some(&me.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "already verified");
}

#[tokio::test]
async fn resend_invalidates_the_previous_link() {
    let app = spawn().await;
    let me = app.user().await;
    let first = email_token(&me.email, "Verify").await;

    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/verify-email/resend",
            Some(&me.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    while emails_to(&me.email) < 2 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let second = email_token(&me.email, "Verify").await;
    assert_ne!(first, second);

    let verify = |t: String| {
        app.call(
            Method::POST,
            "/api/v1/auth/verify-email",
            None,
            Some(json!({ "token": t })),
        )
    };
    assert_eq!(verify(first).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(verify(second).await.0, StatusCode::OK);
}

#[tokio::test]
async fn unverified_login_is_refused_when_required() {
    let app = spawn_with(|c| c.account.require_verified_email = true).await;
    let email = crate::common::email("strict");
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({ "email": email, "password": "password123", "name": "S" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = app.login(&email, "password123").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_problem(&body, StatusCode::FORBIDDEN);

    let token = email_token(&email, "Verify").await;
    app.call(
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        Some(json!({ "token": token })),
    )
    .await;
    assert_eq!(app.login(&email, "password123").await.0, StatusCode::OK);
}

#[tokio::test]
async fn forgot_and_reset_password() {
    let app = spawn().await;
    let me = app.user().await;

    // Unknown addresses get the same answer and no email.
    let ghost = crate::common::email("ghost");
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/forgot-password",
            None,
            Some(json!({ "email": ghost })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/forgot-password",
            None,
            Some(json!({ "email": me.email.to_uppercase() })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let token = email_token(&me.email, "Reset").await;

    let reset = |pw: &str| {
        app.call(
            Method::POST,
            "/api/v1/auth/reset-password",
            None,
            Some(json!({ "token": token, "password": pw })),
        )
    };
    let (status, body) = reset("short").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(reset("new-password-1").await.0, StatusCode::NO_CONTENT);
    assert_eq!(
        reset("new-password-2").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Every session is gone, the old password too.
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": me.refresh })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login(&me.email, "password123").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = app.login(&me.email, "new-password-1").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["user"]["email_verified_at"].is_string(),
        "reset proves the mailbox"
    );
    assert!(emails_to(&ghost) == 0);
    wait_email(&me.email, "changed").await;
}

#[tokio::test]
async fn change_password_keeps_only_the_current_session() {
    let app = spawn().await;
    let me = app.user().await;
    let (_, other) = app.login(&me.email, "password123").await;

    let (status, body) = app
        .post(
            "/api/v1/auth/change-password",
            &me.token,
            json!({ "current_password": "wrong-password", "new_password": "new-password-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, _) = app
        .post(
            "/api/v1/auth/change-password",
            &me.token,
            json!({ "current_password": "password123", "new_password": "new-password-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let refresh = |t: String| {
        app.call(
            Method::POST,
            "/api/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": t })),
        )
    };
    assert_eq!(refresh(me.refresh.clone()).await.0, StatusCode::OK);
    let other_refresh = other["refresh_token"].as_str().unwrap().to_owned();
    assert_eq!(refresh(other_refresh).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sessions_can_be_listed_and_revoked() {
    let app = spawn().await;
    let me = app.user().await;
    let phone: serde_json::Value = app
        .client
        .post(app.url("/api/v1/auth/login"))
        .header("user-agent", "PhoneApp/1.0")
        .json(&json!({ "email": me.email, "password": "password123" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let (status, list) = app.get("/api/v1/auth/sessions", &me.token).await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["user_agent"], "PhoneApp/1.0", "newest first");
    assert_eq!(list[0]["current"], false);
    assert_eq!(list[1]["current"], true);
    assert_eq!(list[1]["ip"], "127.0.0.1");

    let phone_id = list[0]["id"].as_str().unwrap();
    let path = format!("/api/v1/auth/sessions/{phone_id}");
    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NO_CONTENT);
    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NOT_FOUND);
    // Another user cannot touch my sessions.
    let mallory = app.user().await;
    let (_, mine) = app.get("/api/v1/auth/sessions", &me.token).await;
    let my_id = mine[0]["id"].as_str().unwrap();
    let (status, _) = app
        .delete(&format!("/api/v1/auth/sessions/{my_id}"), &mallory.token)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The revoked phone token no longer refreshes. Replaying it also counts
    // as theft, which signs out every session of the account.
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": phone["refresh_token"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, list) = app.get("/api/v1/auth/sessions", &me.token).await;
    assert_eq!(list.as_array().unwrap().len(), 0);

    let me = app.session_for(&me.email).await;
    app.login(&me.email, "password123").await;
    let (_, list) = app.get("/api/v1/auth/sessions", &me.token).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let (status, _) = app
        .call(
            Method::POST,
            "/api/v1/auth/logout-all",
            Some(&me.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = app.get("/api/v1/auth/sessions", &me.token).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
}
