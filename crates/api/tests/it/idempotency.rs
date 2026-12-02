use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::common::{TestApp, assert_problem, spawn};

async fn create(
    app: &TestApp,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Option<String>, Value) {
    let res = app
        .client
        .post(app.url("/api/v1/projects"))
        .bearer_auth(token)
        .header("idempotency-key", key)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = res.status();
    let replayed = res
        .headers()
        .get("idempotent-replayed")
        .map(|v| v.to_str().unwrap().to_owned());
    (status, replayed, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn retry_with_same_key_returns_the_first_response() {
    let app = spawn().await;
    let me = app.user().await;
    let key = uuid::Uuid::now_v7().to_string();

    let (s1, r1, b1) = create(&app, &me.token, &key, json!({ "name": "Once" })).await;
    assert_eq!(s1, StatusCode::CREATED);
    assert_eq!(r1, None);
    let (s2, r2, b2) = create(&app, &me.token, &key, json!({ "name": "Once" })).await;
    assert_eq!(s2, StatusCode::CREATED);
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(b1["id"], b2["id"]);

    let (_, list) = app.get("/api/v1/projects", &me.token).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "created once");
}

#[tokio::test]
async fn same_key_with_another_body_is_rejected() {
    let app = spawn().await;
    let me = app.user().await;
    create(&app, &me.token, "k-1", json!({ "name": "A" })).await;
    let (status, _, body) = create(&app, &me.token, "k-1", json!({ "name": "B" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_problem(&body, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn keys_are_scoped_per_user() {
    let app = spawn().await;
    let alice = app.user().await;
    let bob = app.user().await;
    let (_, _, a) = create(&app, &alice.token, "shared", json!({ "name": "P" })).await;
    let (status, replayed, b) = create(&app, &bob.token, "shared", json!({ "name": "P" })).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replayed, None);
    assert_ne!(a["id"], b["id"]);
}

#[tokio::test]
async fn invalid_keys_and_anonymous_calls() {
    let app = spawn().await;
    let me = app.user().await;
    let long = "x".repeat(256);
    let (status, _, _) = create(&app, &me.token, &long, json!({ "name": "P" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Without a valid token the key is ignored and auth fails as usual.
    let (status, _, _) = create(&app, "not-a-jwt", "k", json!({ "name": "P" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
