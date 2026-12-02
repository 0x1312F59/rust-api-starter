# Architecture

## Layers

```text
            HTTP
              │
┌─────────────▼──────────────┐  crates/api
│ router · middleware ·      │  Axum handlers, extractors (ValidJson, AuthUser),
│ extractors · DTOs · OpenAPI│  problem-details errors, config, backend bootstrap
└─────────────┬──────────────┘
              │ Services (AuthService, ProjectService, ...)
┌─────────────▼──────────────┐  crates/application
│ use cases + authorization  │  who may do what, business rules, token logic
└─────────────┬──────────────┘
              │ Arc<dyn UserRepo>, Arc<dyn ProjectRepo>, ...
┌─────────────▼──────────────┐  crates/domain
│ entities · repository traits│  pure types, no I/O dependencies
└─────────────▲──────────────┘
              │ implemented by
   ┌──────────┼──────────────┬──────────────┐
infra-sql   infra-mongo   infra-memory
(SeaORM)    (mongodb)     (BTreeMap)
```

Dependencies only point downwards. `domain` has no web or database crates;
`application` knows the repository traits but not their implementations; only `api`
(through `bootstrap.rs`) knows which backends exist.

This is what makes several databases practical. A service such as `ProjectService` is
written once against `Arc<dyn ProjectRepo>`, unit-tested against the in-memory store, and
runs unchanged on PostgreSQL or MongoDB.

## A request, end to end

`PATCH /api/v1/projects/{id}` with a bearer token:

1. **Tower middleware** (outermost first): assign or keep `x-request-id` → open a tracing
   span tagged with it → security headers → record metrics → CORS → gzip → timeout →
   body-size limit → `Idempotency-Key` handling (authenticated `POST` only).
2. **Rate limiter** (only under `/api/v1`): per client IP; rejections are `429` problem
   documents with `retry-after`.
3. **Extractors**: `AuthUser` validates the JWT and *re-loads the user*, so a disabled
   account or a changed role applies immediately. `ValidJson<UpdateProjectRequest>`
   deserializes the body and runs `validator` rules. Failures become `400`/`401`/`422`
   problem responses before the handler runs.
4. **Handler**: maps the DTO to an `application::ProjectPatch` and calls the service.
5. **Service**: loads the project, checks the caller is owner or admin (otherwise
   `NotFound`, so other users' ids don't leak), applies the patch, validates, saves.
6. **Repository**: the configured backend writes the row/document.
7. **Errors** travel back as `RepoError` → `ServiceError` → `ApiError` and are rendered as
   `application/problem+json`. Internal errors are logged with the request id; the client
   only sees a generic message.

## OpenAPI is generated, not written

Each handler carries `#[utoipa::path(...)]` and is registered with
`OpenApiRouter::routes(routes!(handler))`. The same call adds the route to Axum and the
operation to the OpenAPI document, so a route can't exist without its documentation.

`docs::add_common_responses` then adds the responses every operation shares (`401` on
secured operations, `429` under `/api/v1`, `500` everywhere), so each handler only lists
what is specific to it.

Three tests guard the contract (`crates/api/tests/it/docs.rs`):

- a **snapshot** of the whole document, so any change shows up in review;
- a **structural check** that every operation has a summary, tags, an operation id, a
  success response, `500`, `401` when secured, `429` when rate limited, and the expected
  security requirement;
- the **served** `/openapi.json` must equal the generated document.

## Authentication

| Piece          | Choice                                                                    |
| -------------- | ------------------------------------------------------------------------- |
| Passwords      | Argon2id (default parameters), hashed on a blocking thread                |
| Access token   | HS256 JWT, 15 minutes, claims `sub`, `role`, `iss`, `iat`, `exp`, `jti`   |
| Refresh token  | 256 random bits, base64url; only its SHA-256 is stored                    |
| Rotation       | every refresh revokes the old token and issues a new one, atomically      |
| Reuse          | presenting a revoked token revokes **all** of the user's refresh tokens   |
| Login timing   | unknown emails are checked against a dummy hash, so they cost the same    |
| Deactivation   | revokes refresh tokens; access tokens fail on the next request            |
| Sessions       | a login starts a session (`sid` claim); its refresh tokens share the id   |
| Password change | signs out the other sessions; a reset signs out all of them             |

A session is the chain of refresh tokens that started with one login. Each token stores
the session id, when the session began, and the user agent and IP of the last login or
refresh, which is what `GET /auth/sessions` lists. Revoking a session revokes its live
refresh token; its access token stays valid until it expires, as with logout.

## Account emails and background jobs

Registration, `forgot-password`, `reset-password` and `change-password` send email. The
service does not talk to SMTP: it stores a single-use token (only its SHA-256) and
enqueues an `email.send` job in the same database. The request returns at once, and a
slow or unavailable mail server neither fails nor delays it.

```text
AccountService ──enqueue──▶ jobs table ◀──claim── JobRunner ──▶ Mailer (smtp | log | memory)
```

The `JobRunner` (in `application::jobs`) polls for due jobs, claims a batch, runs the
handler registered for each job's `kind`, and then:

- marks it `done` on success;
- on failure, puts it back as `pending` with `run_at` pushed out by an exponential backoff
  (5 s, 10 s, 20 s, ... capped at 1 h), up to `max_attempts` (5);
- marks it `failed` after the last attempt, or at once when no handler exists for its kind.

A claim sets `locked_until`. If a worker dies mid-job, another worker takes the job over
once the lock expires, so delivery is *at least once*. Claiming is atomic on every backend
(see [database-backends.md](database-backends.md)), so any number of workers, embedded in
API replicas or run as `app worker`, can share the queue. Finished jobs and expired
idempotency keys are purged hourly.

New kinds of work are a `JobHandler` registered with `JobRunner::handler("kind", ...)` in
`AppState::with_store`, and `services.jobs.enqueue("kind", &payload)` from a service.

## Idempotency keys

`POST` requests with a bearer token may send `Idempotency-Key`. The middleware
(`crates/api/src/idempotency.rs`) stores a record keyed by `sha256(user id, key)` with a
fingerprint `sha256(method, path, body)` *before* running the handler:

| Situation                                        | Result                                   |
| ------------------------------------------------ | ---------------------------------------- |
| new key                                          | handler runs; response stored            |
| same key, same request, first one finished       | stored response, `Idempotent-Replayed: true` |
| same key, same request, first one still running  | `409`                                    |
| same key, different method/path/body            | `422`                                    |
| handler returned `5xx`                           | key released, so the client can retry    |

The first-write-wins insert is what makes this safe under concurrency: of two identical
requests arriving together, only one inserts the record and runs.

Rotation is a single conditional update (`... WHERE id = ? AND revoked_at IS NULL`) plus an
insert in one transaction. Two concurrent refreshes with the same token can't both succeed:
the loser sees zero affected rows and is treated as reuse.

## Pagination

Ids are UUID v7, which sort by creation time. Lists therefore use the primary key as the
keyset: `WHERE id > :after ORDER BY id LIMIT :n + 1`. The extra row tells whether a next
page exists without a `COUNT(*)`. This works the same on every backend, stays correct
while rows are inserted, and costs the same on page 1 and page 1000. The cursor handed to
clients is the base64url of the last id, opaque on purpose.

## Errors

| Source                              | Status |
| ----------------------------------- | ------ |
| malformed JSON / query, bad cursor  | 400    |
| missing/invalid token, bad login    | 401    |
| role not allowed                    | 403    |
| email not verified (when required)  | 403    |
| missing, or not visible to caller   | 404    |
| unique violation, self-demotion, idempotent request in progress | 409 |
| body too large                      | 413    |
| field validation / business rule, expired email link, reused idempotency key | 422 |
| rate limited                        | 429    |
| anything unexpected                 | 500    |
| readiness check: database down      | 503    |

All of these use the `ProblemDetails` schema in the OpenAPI document.
