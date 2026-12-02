use crate::common::{spawn, spawn_with};

#[tokio::test]
async fn hardening_headers_are_set() {
    let app = spawn().await;
    let res = app
        .client
        .get(app.url("/health/live"))
        .send()
        .await
        .unwrap();
    let h = res.headers();
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("default-src 'none'")
    );
    assert!(
        h.get("strict-transport-security").is_none(),
        "off by default"
    );

    // The docs UI needs scripts, so no strict CSP there.
    let res = app.client.get(app.url("/docs/")).send().await.unwrap();
    assert!(res.headers().get("content-security-policy").is_none());
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn hsts_when_enabled() {
    let app = spawn_with(|c| c.security.hsts = true).await;
    let res = app
        .client
        .get(app.url("/health/live"))
        .send()
        .await
        .unwrap();
    assert!(
        res.headers()["strict-transport-security"]
            .to_str()
            .unwrap()
            .starts_with("max-age=")
    );
}
