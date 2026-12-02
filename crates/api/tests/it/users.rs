use reqwest::StatusCode;
use serde_json::json;

use crate::common::{assert_problem, spawn};

#[tokio::test]
async fn only_admins_list_users() {
    let app = spawn().await;
    let user = app.user().await;
    let admin = app.admin().await;

    let (status, body) = app.get("/api/v1/users", &user.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_problem(&body, status);

    let (status, body) = app.get("/api/v1/users?limit=100", &admin.token).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().unwrap().len() >= 2);
}

#[tokio::test]
async fn users_see_only_themselves() {
    let app = spawn().await;
    let a = app.user().await;
    let b = app.user().await;
    assert_eq!(
        app.get(&format!("/api/v1/users/{}", a.id), &a.token)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        app.get(&format!("/api/v1/users/{}", b.id), &a.token)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn promotion_takes_effect_immediately() {
    let app = spawn().await;
    let admin = app.admin().await;
    let user = app.user().await;

    let (status, body) = app
        .patch(
            &format!("/api/v1/users/{}", user.id),
            &admin.token,
            json!({ "role": "admin" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["role"], "admin");
    // The old access token still says "user", but roles are re-read per request.
    assert_eq!(
        app.get("/api/v1/users", &user.token).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn deactivation_locks_the_user_out() {
    let app = spawn().await;
    let admin = app.admin().await;
    let user = app.user().await;

    let (status, _) = app
        .patch(
            &format!("/api/v1/users/{}", user.id),
            &admin.token,
            json!({ "is_active": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    assert_eq!(
        app.get("/api/v1/auth/me", &user.token).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login(&user.email, "password123").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, _) = app
        .call(
            reqwest::Method::POST,
            "/api/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": user.refresh })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admins_cannot_lock_themselves_out() {
    let app = spawn().await;
    let admin = app.admin().await;
    let path = format!("/api/v1/users/{}", admin.id);
    let (status, _) = app
        .patch(&path, &admin.token, json!({ "role": "user" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .patch(&path, &admin.token, json!({ "is_active": false }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}
