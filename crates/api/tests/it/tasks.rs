use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::common::{TestApp, spawn};

async fn project(app: &TestApp, token: &str) -> String {
    let (_, p) = app
        .post("/api/v1/projects", token, json!({ "name": "Tasks" }))
        .await;
    format!("/api/v1/projects/{}/tasks", p["id"].as_str().unwrap())
}

#[tokio::test]
async fn task_lifecycle() {
    let app = spawn().await;
    let me = app.user().await;
    let tasks = project(&app, &me.token).await;

    let (status, t) = app
        .post(
            &tasks,
            &me.token,
            json!({ "title": "Ship it", "due_at": "2027-01-15T09:30:00.123Z" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{t}");
    assert_eq!(t["status"], "todo");
    assert_eq!(t["priority"], "medium");
    assert_eq!(t["due_at"], "2027-01-15T09:30:00.123Z");
    let path = format!("{tasks}/{}", t["id"].as_str().unwrap());

    let (status, got) = app.get(&path, &me.token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got, t);

    let (status, t) = app
        .patch(
            &path,
            &me.token,
            json!({ "status": "done", "due_at": null }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(t["status"], "done");
    assert_eq!(t["due_at"], Value::Null);

    let (status, _) = app
        .patch(&path, &me.token, json!({ "status": "archived" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&path, &me.token).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn filters_combine() {
    let app = spawn().await;
    let me = app.user().await;
    let tasks = project(&app, &me.token).await;
    let specs = [
        ("Fix login bug", "todo", "high"),
        ("Fix footer", "done", "low"),
        ("Write docs", "todo", "low"),
        ("Fix signup BUG", "in_progress", "high"),
    ];
    for (title, status, priority) in specs {
        let (s, _) = app
            .post(
                &tasks,
                &me.token,
                json!({ "title": title, "status": status, "priority": priority }),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let count = |body: Value| body["items"].as_array().unwrap().len();

    assert_eq!(
        count(app.get(&format!("{tasks}?status=todo"), &me.token).await.1),
        2
    );
    assert_eq!(
        count(
            app.get(&format!("{tasks}?priority=high"), &me.token)
                .await
                .1
        ),
        2
    );
    assert_eq!(
        count(app.get(&format!("{tasks}?q=bug"), &me.token).await.1),
        2
    );
    assert_eq!(
        count(
            app.get(
                &format!("{tasks}?q=fix&priority=low&status=done"),
                &me.token
            )
            .await
            .1
        ),
        1
    );
}

#[tokio::test]
async fn deleting_a_project_deletes_its_tasks() {
    let app = spawn().await;
    let me = app.user().await;
    let tasks = project(&app, &me.token).await;
    let (_, t) = app.post(&tasks, &me.token, json!({ "title": "x" })).await;
    let task_path = format!("{tasks}/{}", t["id"].as_str().unwrap());

    let project_path = tasks.trim_end_matches("/tasks").to_owned();
    assert_eq!(
        app.delete(&project_path, &me.token).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.get(&task_path, &me.token).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(app.get(&tasks, &me.token).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tasks_are_scoped_to_their_project_and_owner() {
    let app = spawn().await;
    let alice = app.user().await;
    let bob = app.user().await;
    let a_tasks = project(&app, &alice.token).await;
    let b_tasks = project(&app, &bob.token).await;
    let (_, t) = app
        .post(&a_tasks, &alice.token, json!({ "title": "x" }))
        .await;
    let id = t["id"].as_str().unwrap();

    // Bob can't reach Alice's task through her project ...
    assert_eq!(
        app.get(&format!("{a_tasks}/{id}"), &bob.token).await.0,
        StatusCode::NOT_FOUND
    );
    // ... nor by putting its id under his own project.
    assert_eq!(
        app.get(&format!("{b_tasks}/{id}"), &bob.token).await.0,
        StatusCode::NOT_FOUND
    );
}
