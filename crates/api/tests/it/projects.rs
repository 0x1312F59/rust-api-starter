use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::common::{TestApp, assert_problem, spawn};

async fn create(app: &TestApp, token: &str, name: &str) -> Value {
    let (status, body) = app
        .post("/api/v1/projects", token, json!({ "name": name }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

#[tokio::test]
async fn crud_round_trip() {
    let app = spawn().await;
    let me = app.user().await;

    let (status, p) = app
        .post(
            "/api/v1/projects",
            &me.token,
            json!({ "name": "  Website  ", "description": "Q1" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(p["name"], "Website");
    assert_eq!(p["owner_id"], me.id.as_str());
    let path = format!("/api/v1/projects/{}", p["id"].as_str().unwrap());

    let (status, got) = app.get(&path, &me.token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        got, p,
        "read-back must equal the created value on every backend"
    );

    let (status, updated) = app
        .patch(
            &path,
            &me.token,
            json!({ "name": "Website v2", "description": null }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["name"], "Website v2");
    assert_eq!(updated["description"], Value::Null);

    // An absent field is left alone.
    let (_, unchanged) = app.patch(&path, &me.token, json!({})).await;
    assert_eq!(unchanged["name"], "Website v2");

    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NO_CONTENT);
    let (status, body) = app.get(&path, &me.token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_problem(&body, status);
    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn projects_are_private_to_their_owner() {
    let app = spawn().await;
    let alice = app.user().await;
    let bob = app.user().await;
    let admin = app.admin().await;

    let p = create(&app, &alice.token, "Secret").await;
    let path = format!("/api/v1/projects/{}", p["id"].as_str().unwrap());

    assert_eq!(app.get(&path, &bob.token).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        app.patch(&path, &bob.token, json!({ "name": "x" })).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(app.delete(&path, &bob.token).await.0, StatusCode::NOT_FOUND);
    let (_, list) = app.get("/api/v1/projects", &bob.token).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    assert_eq!(app.get(&path, &admin.token).await.0, StatusCode::OK);
}

#[tokio::test]
async fn cursor_pagination_in_both_directions() {
    let app = spawn().await;
    let me = app.user().await;
    let mut ids = vec![];
    for i in 0..5 {
        ids.push(create(&app, &me.token, &format!("P{i}")).await["id"].clone());
    }

    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut path = "/api/v1/projects?limit=2&sort=created_at".to_owned();
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let (status, page) = app.get(&path, &me.token).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        pages += 1;
        seen.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].clone()),
        );
        match page["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen, ids);

    // Default sort is newest first.
    let (_, newest) = app.get("/api/v1/projects?limit=1", &me.token).await;
    assert_eq!(newest["items"][0]["id"], ids[4]);
}

#[tokio::test]
async fn search_is_case_insensitive_and_literal() {
    let app = spawn().await;
    let me = app.user().await;
    create(&app, &me.token, "Marketing Site").await;
    create(&app, &me.token, "100% coverage").await;
    create(&app, &me.token, "1000 coverage").await;
    create(&app, &me.token, "snake_case").await;
    create(&app, &me.token, "snakeXcase").await;

    let names = |body: Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let (_, body) = app.get("/api/v1/projects?q=MARKETING", &me.token).await;
    assert_eq!(names(body), ["Marketing Site"]);
    // `%` and `_` are matched literally, not as SQL wildcards.
    let (_, body) = app.get("/api/v1/projects?q=100%25", &me.token).await;
    assert_eq!(names(body), ["100% coverage"]);
    let (_, body) = app.get("/api/v1/projects?q=e_c", &me.token).await;
    assert_eq!(names(body), ["snake_case"]);
}

#[tokio::test]
async fn bad_query_parameters_are_reported() {
    let app = spawn().await;
    let me = app.user().await;
    let (status, body) = app.get("/api/v1/projects?cursor=@@@", &me.token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_problem(&body, status);
    let (status, body) = app.get("/api/v1/projects?limit=500", &me.token).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["errors"]["limit"].is_array());
    let (status, _) = app.get("/api/v1/projects?sort=name", &me.token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
