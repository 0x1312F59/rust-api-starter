//! The OpenAPI document is part of the API contract, so it is tested like
//! code: a snapshot catches unintended changes, and structural checks enforce
//! documentation conventions on every operation.

use reqwest::StatusCode;
use serde_json::Value;

use crate::common::{spawn, spawn_with};

fn operations(spec: &Value) -> Vec<(String, String, Value)> {
    let mut ops = vec![];
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            ops.push((path.clone(), method.clone(), op.clone()));
        }
    }
    ops
}

/// Rebuilds objects with sorted keys. Some feature combinations turn on
/// `serde_json/preserve_order`, which would otherwise make the snapshot depend
/// on which backends were compiled in.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

#[test]
fn openapi_snapshot() {
    // Review intended changes with `cargo insta review` (or `make snapshot`).
    let spec = serde_json::to_value(api::docs::openapi()).unwrap();
    insta::assert_json_snapshot!("openapi", sorted(spec));
}

#[test]
fn every_operation_is_fully_documented() {
    let spec = serde_json::to_value(api::docs::openapi()).unwrap();
    let ops = operations(&spec);
    assert!(
        ops.len() >= 15,
        "expected all operations, got {}",
        ops.len()
    );

    for (path, method, op) in ops {
        let name = format!("{} {path}", method.to_uppercase());
        assert!(
            op["tags"].as_array().is_some_and(|t| !t.is_empty()),
            "{name}: no tag"
        );
        assert!(
            op["summary"].is_string(),
            "{name}: no summary (doc comment)"
        );
        assert!(op["operationId"].is_string(), "{name}: no operationId");
        let responses = op["responses"].as_object().unwrap();
        assert!(
            responses.keys().any(|k| k.starts_with('2')),
            "{name}: no success response"
        );
        assert!(responses.contains_key("500"), "{name}: no 500 response");

        let secured = op["security"].as_array().is_some_and(|s| !s.is_empty());
        if secured {
            assert!(responses.contains_key("401"), "{name}: secured but no 401");
        }
        let idempotent = op["parameters"]
            .as_array()
            .is_some_and(|ps| ps.iter().any(|p| p["name"] == "Idempotency-Key"));
        assert_eq!(
            idempotent,
            secured && method == "post" && path.starts_with("/api/"),
            "{name}: Idempotency-Key documented on the wrong operations"
        );
        if path.starts_with("/api/") {
            assert!(
                responses.contains_key("429"),
                "{name}: rate limited but no 429"
            );
        }
        const PUBLIC_AUTH: &[&str] = &[
            "register",
            "login",
            "refresh",
            "logout",
            "verify-email",
            "forgot-password",
            "reset-password",
        ];
        let public = path.starts_with("/health")
            || path
                .strip_prefix("/api/v1/auth/")
                .is_some_and(|rest| PUBLIC_AUTH.contains(&rest));
        assert_eq!(secured, !public, "{name}: unexpected security requirement");
    }
}

#[test]
fn bearer_scheme_is_registered() {
    let spec = serde_json::to_value(api::docs::openapi()).unwrap();
    let scheme = &spec["components"]["securitySchemes"]["bearer_auth"];
    assert_eq!(scheme["type"], "http");
    assert_eq!(scheme["scheme"], "bearer");
    assert_eq!(scheme["bearerFormat"], "JWT");
}

#[tokio::test]
async fn served_document_matches_generated_one() {
    let app = spawn().await;
    let served: Value = app
        .client
        .get(app.url("/openapi.json"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(served, serde_json::to_value(api::docs::openapi()).unwrap());

    for path in ["/docs/", "/scalar"] {
        let res = app.client.get(app.url(path)).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert!(res.text().await.unwrap().contains("<html"), "{path}");
    }
}

#[tokio::test]
async fn docs_can_be_protected_or_disabled() {
    let app = spawn_with(|c| c.docs.basic_auth = Some("ops:s3cret".into())).await;
    let res = app
        .client
        .get(app.url("/openapi.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = app
        .client
        .get(app.url("/openapi.json"))
        .basic_auth("ops", Some("s3cret"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // The API itself is not behind Basic auth.
    let res = app
        .client
        .get(app.url("/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let app = spawn_with(|c| c.docs.enabled = false).await;
    let res = app.client.get(app.url("/docs/")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
