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
   span tagged with it → record metrics → CORS → gzip → timeout → body-size limit.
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
| missing, or not visible to caller   | 404    |
| unique violation, self-demotion     | 409    |
| body too large                      | 413    |
| field validation / business rule    | 422    |
| rate limited                        | 429    |
| anything unexpected                 | 500    |
| readiness check: database down      | 503    |

All of these use the `ProblemDetails` schema in the OpenAPI document.
