//! Cross-cutting behaviour: rate limiting, request ids, metrics, errors.

use reqwest::StatusCode;

use crate::common::{assert_problem, spawn, spawn_with};

#[tokio::test]
async fn rate_limit_returns_problem_with_retry_after() {
    let app = spawn_with(|c| {
        c.rate_limit.enabled = true;
        c.rate_limit.per_second = 1;
        c.rate_limit.burst = 2;
    })
    .await;
    let url = app.url("/api/v1/auth/me");
    let mut last = None;
    for _ in 0..3 {
        last = Some(app.client.get(&url).send().await.unwrap());
    }
    let res = last.unwrap();
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().contains_key("retry-after"));
    let body: serde_json::Value = res.json().await.unwrap();
    assert_problem(&body, StatusCode::TOO_MANY_REQUESTS);

    // Health checks are never rate limited.
    for _ in 0..5 {
        let res = app
            .client
            .get(app.url("/health/live"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn request_id_is_generated_or_propagated() {
    let app = spawn().await;
    let res = app
        .client
        .get(app.url("/health/live"))
        .send()
        .await
        .unwrap();
    assert!(!res.headers()["x-request-id"].is_empty());

    let res = app
        .client
        .get(app.url("/health/live"))
        .header("x-request-id", "trace-me-123")
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["x-request-id"], "trace-me-123");
}

#[tokio::test]
async fn metrics_are_exposed() {
    let app = spawn().await;
    app.client
        .get(app.url("/health/live"))
        .send()
        .await
        .unwrap();
    let text = app
        .client
        .get(app.url("/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(text.contains("http_requests_total"), "{text}");
    assert!(text.contains(r#"path="/health/live""#));
}

#[tokio::test]
async fn unknown_routes_and_bad_bodies_are_problems() {
    let app = spawn().await;
    let res = app.client.get(app.url("/nope")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["content-type"], "application/problem+json");

    let me = app.user().await;
    let res = app
        .client
        .post(app.url("/api/v1/projects"))
        .bearer_auth(&me.token)
        .header("content-type", "application/json")
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    let res = app
        .client
        .post(app.url("/api/v1/projects"))
        .bearer_auth(&me.token)
        .body("name=x")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn oversized_bodies_are_rejected() {
    let app = spawn_with(|c| c.server.body_limit_bytes = 1024).await;
    let me = app.user().await;
    let res = app
        .client
        .post(app.url("/api/v1/projects"))
        .bearer_auth(&me.token)
        .json(&serde_json::json!({ "name": "x".repeat(4096) }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
