# Adding a resource

The demo resources (`projects`, `tasks`) are there to be copied, renamed or deleted. This
checklist adds a new one, `comments` on tasks as the example, and shows where each piece
lives. Follow `tasks` in each file as a template.

## 1. Domain (`crates/domain`)

- `model.rs`: add `Comment` and `CommentFilter`. Use `Uuid` ids from `new_id()` (UUID v7)
  and `DateTime<Utc>` timestamps from `time::now()`.
- `repo.rs`: add a `CommentRepo` trait (`create`, `find`, `list`, `update`, `soft_delete`)
  and a `comments` field on `Repos`. Document anything a backend must guarantee on the
  trait itself.

The compiler now lists every backend that still needs an implementation.

## 2. Backends

- **Memory** (`crates/infra-memory/src/lib.rs`): add a `BTreeMap<Uuid, Comment>` to
  `State` and implement the trait; `paginate()` does the keyset logic.
- **SQL**:
  - `crates/migration/src/m<date>_create_comments.rs`: a new migration, registered in
    `Migrator::migrations()`. Use `common::timestamp(...)` for timestamps,
    `string_len`/`text` for strings, and add an index on `(task_id, id)`.
  - `crates/infra-sql/src/entities.rs`: the SeaORM entity.
  - `crates/infra-sql/src/convert.rs`: `TryFrom<Model>` and `comment_active()`.
  - `crates/infra-sql/src/repos.rs`: the trait impl; reuse `keyset()` and `contains_ci()`.
- **MongoDB**:
  - `crates/infra-mongo/src/docs.rs`: `CommentDoc` and its conversions.
  - `crates/infra-mongo/src/lib.rs`: a `comments()` collection, its index in
    `ensure_indexes()`, and the trait impl via `find_page()`.

## 3. Application (`crates/application`)

Add `CommentService` with the authorization rule (a comment is visible to whoever can see
its task: reuse `TaskService::get`). Add it to `Services`. Put unit tests next to it,
running against `infra_memory::MemoryStore::repos()`.

## 4. HTTP (`crates/api`)

- `dto.rs`: `CommentResponse`, `CreateCommentRequest`, `UpdateCommentRequest`
  (`Option<Option<T>>` with `deserialize_with = "nullable"` for clearable fields) and a list
  query. Derive `ToSchema`/`IntoParams` and `Validate`, and add `#[schema(example = ...)]` so
  Swagger shows realistic values.
- `routes/comments.rs`: handlers with `#[utoipa::path(...)]`. Give each one a doc comment
  (it becomes the summary), a `tag`, `security(("bearer_auth" = []))` if protected, and its
  specific error responses. `401`/`429`/`500` are added automatically.
- `routes/mod.rs`: `.merge(comments::router())`.
- `docs.rs`: add the `Comments` tag with a description.

## 5. Tests and contract

- Add `crates/api/tests/it/comments.rs` (and `mod comments;` in `main.rs`): CRUD, ownership,
  pagination, filters.
- `make snapshot` to accept the new OpenAPI document, then review the snapshot diff.
- `make lint && make test-all`. The `every_operation_is_fully_documented` test fails if a
  new operation misses a summary, tag or error response.
