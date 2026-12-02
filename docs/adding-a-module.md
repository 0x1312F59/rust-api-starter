# Adding a resource

## With the generator

```bash
cargo xtask make-resource comment --field body:text --field rating:int? --field hidden:bool
make snapshot
make lint && make test-all
```

`make-resource <name> [--plural <plural>] --field <name>:<type>[?] ...` scaffolds an
owner-scoped CRUD resource through every layer. Types: `string` (≤ 255 chars), `text`,
`int` (`i64`), `bool`, `datetime` (UTC); a trailing `?` makes the field optional. It
writes one file per layer:

| File                                          | Contents                                              |
| --------------------------------------------- | ----------------------------------------------------- |
| `crates/domain/src/comment.rs`                | `Comment` and the `CommentRepo` port                  |
| `crates/migration/src/m<timestamp>_create_comments.rs` | table, FK to `users` (cascade), `(owner_id, id)` index |
| `crates/infra-memory/src/comment.rs`          | in-memory implementation                              |
| `crates/infra-sql/src/comment.rs`             | SeaORM entity, conversions, implementation            |
| `crates/infra-mongo/src/comment.rs`           | document type, index, implementation                  |
| `crates/application/src/comments.rs`          | `CommentService`: ownership rule, text trimming/limits |
| `crates/api/src/routes/comments.rs`           | DTOs and five documented handlers                     |
| `crates/api/tests/it/comments.rs`             | E2E test: CRUD and owner isolation                    |

It then registers them at the `// xtask:<name>` markers (module lists, `Repos`,
`AllRepos`, `Services`, the migrator, the router, Mongo indexes, the test suite) and runs
`cargo fmt`. Keep the markers if you want to use the generator again. It refuses to
overwrite existing files and changes nothing if a marker is missing.

What it does not do, by design, because the right answer depends on the resource:
filters and search, relations to other resources (a comment *on a task*), uniqueness
rules, or soft delete. Add those by editing the generated files, using `projects` and
`tasks` as the reference.

## By hand

The demo resources (`projects`, `tasks`) show the full set of options. Following `tasks`
in each file:

### 1. Domain (`crates/domain`)

- A model and filter type (`model.rs` holds the demo ones). Use `Uuid` ids from `new_id()`
  (UUID v7) and `DateTime<Utc>` timestamps from `time::now()`.
- `repo.rs`: a repository trait, a field on `Repos` (and `from_single`), and the trait in
  the `AllRepos` bound. Document anything a backend must guarantee on the trait itself.

The compiler now lists every backend that still needs an implementation.

### 2. Backends

- **Memory** (`crates/infra-memory`): a `BTreeMap<Uuid, T>` in `State` and the trait
  impl; `paginate()` does the keyset logic.
- **SQL**:
  - a migration in `crates/migration/src/`, registered in `Migrator::migrations()`. Use
    `common::timestamp(...)` for timestamps, `string_len`/`text` for strings, and index
    the parent key together with `id`.
  - the SeaORM entity, conversions and trait impl in `crates/infra-sql`; reuse
    `repos::keyset()` and `contains_ci()`.
- **MongoDB** (`crates/infra-mongo`): a document type with conversions, a collection
  accessor, its index in `ensure_indexes()`, and the trait impl via `find_page()`.

### 3. Application (`crates/application`)

A service with the authorization rule (for comments on tasks: whoever can see the task,
so reuse `TaskService::get`), added to `Services`. Put unit tests next to it, running
against `infra_memory::MemoryStore::repos()`.

### 4. HTTP (`crates/api`)

- DTOs: a response, a create request, an update request (`Option<Option<T>>` with
  `deserialize_with = "nullable"` for clearable fields) and a list query. Derive
  `ToSchema`/`IntoParams` and `Validate`, and add `#[schema(example = ...)]` so Swagger
  shows realistic values.
- `routes/comments.rs`: handlers with `#[utoipa::path(...)]`. Give each one a doc comment
  (it becomes the summary), a `tag`, `security(("bearer_auth" = []))` if protected, and its
  specific error responses. `401`/`429`/`500` and the `Idempotency-Key` header on
  authenticated `POST`s are added automatically.
- `routes/mod.rs`: `.merge(comments::router())`.
- `docs.rs`: optionally a tag description.

### 5. Tests and contract

- `crates/api/tests/it/comments.rs` (and `mod comments;` in `main.rs`): CRUD, ownership,
  pagination, filters.
- `make snapshot` to accept the new OpenAPI document, then review the snapshot diff.
- `make lint && make test-all`. The `every_operation_is_fully_documented` test fails if a
  new operation misses a summary, tag or error response.
