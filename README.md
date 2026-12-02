# rust-api-starter

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.94%2B-orange.svg)](Cargo.toml)
[![Axum](https://img.shields.io/badge/axum-0.8-blueviolet.svg)](crates/api/Cargo.toml)
[![OpenAPI](https://img.shields.io/badge/OpenAPI-3.1-85ea2d.svg)](crates/api/tests/it/snapshots/it__docs__openapi.snap)

A production-shaped REST API boilerplate in Rust. Clone it, rename the demo resources, and
start with authentication, account self-service, background jobs and email, documentation,
pagination, error handling, observability and a test suite already in place. New CRUD
resources are scaffolded with one command.

The same binary runs on **PostgreSQL, MySQL, MariaDB, SQLite, MongoDB** or an
**in-memory** store. Pick one with `DATABASE_URL`; no code changes. One end-to-end test
suite runs unchanged against all six.

Every endpoint is documented in **Swagger UI** and **Scalar**, generated from the code
itself, so the docs cannot drift from the routes.

![Swagger UI served at /docs](docs/images/swagger.png)

## Features

- **Axum 0.8** on Tokio, split into clean layers: `domain` → `application` → storage
  backends → `api`.
- **OpenAPI 3.1 via utoipa.** Routes are registered through `utoipa-axum`, so a handler
  can't be routed without being documented. Ships Swagger UI (`/docs`, with **Authorize**
  for JWTs), Scalar (`/scalar`) and `/openapi.json`. The document is snapshot-tested, and a
  test checks that every operation has a summary, tags, error responses and the right
  security scheme.
- **Multiple databases behind one set of repository traits.** SeaORM covers
  PostgreSQL/MySQL/MariaDB/SQLite with one implementation and portable migrations; the
  official driver covers MongoDB; an in-memory store needs no setup. Each backend is a cargo
  feature, so a production build can include only the one it uses.
- **Auth that holds up**: Argon2id password hashing, 15-minute JWT access tokens, and
  rotating single-use refresh tokens stored only as hashes. Reusing a rotated token revokes
  the whole session family. Roles and disabled accounts take effect on the next request.
  Login timing doesn't reveal which emails exist.
- **Account self-service**: email verification (optionally required before login),
  forgot/reset password, change password, and a list of logged-in devices that can be
  signed out one by one or all at once. Email links carry single-use tokens stored as
  hashes; "forgot password" answers the same for unknown addresses.
- **Background jobs and email.** A job queue stored in the application database (no Redis
  or broker), with atomic claiming on every backend, retries with exponential backoff and
  takeover of jobs whose worker died. Emails go through it: SMTP via `lettre` (rustls), a
  log driver for development, an in-memory one for tests. The worker runs inside
  `app serve` or as separate `app worker` processes.
- **`Idempotency-Key`** on authenticated `POST`s: a retried request gets the stored first
  response (`Idempotent-Replayed: true`) instead of creating a duplicate. Keys are scoped
  per user; reusing a key for a different request is rejected.
- **Security headers**: `nosniff`, `X-Frame-Options`, `Referrer-Policy`, a strict CSP on API
  responses, optional HSTS.
- **RBAC**: `user` and `admin` roles. Ownership checks return `404`, not `403`, so other
  users' resources don't leak.
- **Demo domain**: projects and tasks with keyset (cursor) pagination, filters, a
  case-insensitive search that escapes `%`/`_`, soft delete with transactional cascade, and
  PATCH semantics that tell an absent field apart from `null`.
- **Uniform errors**: every failure is an [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)
  `application/problem+json` document, with per-field messages on validation errors.
- **Operations**: per-IP rate limiting with `retry-after`, request IDs (generated or
  propagated), structured JSON logs, Prometheus metrics, CORS, gzip, request timeout, body
  size limit, liveness/readiness probes and graceful shutdown.
- **Resource generator**: `cargo xtask make-resource note --field title:string ...` writes
  the model, migration, all three storage backends, service, documented routes and an E2E
  test, and wires them in.
- **One `app` binary** for `serve`, `worker`, `migrate up|down|fresh|status`, `seed`,
  `create-admin`, `openapi` and a Docker `healthcheck`.
- **Docker**: a multi-stage build into a distroless, non-root image (~75 MB with every
  backend), and a compose file with each database as an opt-in profile.

## Supported databases

| Backend    | `DATABASE_URL` example                                 | Cargo feature | Notes                                                    |
| ---------- | ------------------------------------------------------ | ------------- | -------------------------------------------------------- |
| PostgreSQL | `postgres://app:app@localhost:5432/app`                | `postgres`    | Default build                                            |
| MySQL      | `mysql://app:app@localhost:3306/app`                   | `mysql`       | Tested on 8.4                                            |
| MariaDB    | `mariadb://app:app@localhost:3306/app`                 | `mysql`       | Tested on 11.4; uses the MySQL driver                    |
| SQLite     | `sqlite://app.db?mode=rwc`                             | `sqlite`      | Default build; good for development and small deploys     |
| MongoDB    | `mongodb://localhost:27017/app?directConnection=true`  | `mongo`       | Needs a replica set (transactions); compose provides one |
| In-memory  | `memory://`                                            | always        | Data is lost on restart; for demos and tests             |

`all-backends` enables every feature. [docs/database-backends.md](docs/database-backends.md)
explains how the dialect differences are handled.

## Quick start

**Docker** (nothing else needed):

```bash
docker compose up --build              # API on SQLite → http://localhost:8080/docs
make up DB=postgres                    # or mysql | mariadb | mongo
docker compose exec api /app/app seed  # demo accounts + sample data
```

**Locally** (Rust 1.94+):

```bash
cp .env.example .env
make run                    # SQLite in ./app.db, Swagger at http://localhost:8080/docs
make run DB=memory          # no files at all
make db-up && make run DB=postgres
make seed                   # admin@example.com / user@example.com, password: password123
```

Emails (verification, password reset) are printed to the log by default. To see them in a
real inbox, start [Mailpit](https://mailpit.axllent.org/) and point the API at it:

```bash
make mail                   # SMTP on :51025, inbox at http://localhost:58025
APP_MAIL__DRIVER=smtp APP_MAIL__SMTP__PORT=51025 APP_MAIL__SMTP__TLS=none make run
```

## Trying the API

In Swagger UI: register, log in, click **Authorize**, paste `access_token`, done. The
browser remembers the token across reloads. With curl:

```bash
curl -s localhost:8080/api/v1/auth/register -H 'content-type: application/json' \
  -d '{"email":"jane@example.com","password":"correct-horse","name":"Jane"}'

TOKEN=$(curl -s localhost:8080/api/v1/auth/login -H 'content-type: application/json' \
  -d '{"email":"jane@example.com","password":"correct-horse"}' | jq -r .access_token)

curl -s localhost:8080/api/v1/projects -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"name":"Website relaunch"}'

curl -s "localhost:8080/api/v1/projects?limit=10&q=web" -H "authorization: Bearer $TOKEN"

# Safe to retry: the second call returns the first response, nothing is created twice.
curl -s localhost:8080/api/v1/projects -H "authorization: Bearer $TOKEN" \
  -H 'idempotency-key: 7f9c0e52-create-site' \
  -H 'content-type: application/json' -d '{"name":"Landing page"}'
```

A validation failure looks like this:

```json
{
  "type": "about:blank",
  "title": "Unprocessable Entity",
  "status": 422,
  "detail": "request validation failed",
  "errors": {
    "email": ["must be a valid email address"],
    "password": ["must be 8-128 characters"]
  }
}
```

## Endpoints

| Method                 | Path                                          | Auth  |
| ---------------------- | --------------------------------------------- | ----- |
| GET                    | `/health/live`, `/health/ready`               | -     |
| POST                   | `/api/v1/auth/register`, `/login`, `/refresh`, `/logout` | - |
| GET                    | `/api/v1/auth/me`                             | user  |
| POST                   | `/api/v1/auth/verify-email`, `/forgot-password`, `/reset-password` | - |
| POST                   | `/api/v1/auth/verify-email/resend`, `/change-password`, `/logout-all` | user |
| GET                    | `/api/v1/auth/sessions`                       | user  |
| DELETE                 | `/api/v1/auth/sessions/{id}`                  | user  |
| GET                    | `/api/v1/users`                               | admin |
| GET / PATCH            | `/api/v1/users/{id}`                          | self / admin |
| GET / POST             | `/api/v1/projects`                            | user  |
| GET / PATCH / DELETE   | `/api/v1/projects/{id}`                       | owner / admin |
| GET / POST             | `/api/v1/projects/{project_id}/tasks`         | owner / admin |
| GET / PATCH / DELETE   | `/api/v1/projects/{project_id}/tasks/{task_id}` | owner / admin |
| GET                    | `/docs`, `/scalar`, `/openapi.json`           | optional Basic |
| GET                    | `/metrics`                                    | -     |

Lists accept `limit` (1-100), `cursor` (from `next_cursor`) and `sort` (`created_at` or
`-created_at`). Projects add `q`; tasks add `q`, `status` and `priority`.

## Configuration

Settings load in this order, later sources winning: built-in defaults,
[`config/default.toml`](config/default.toml), `config/{APP_ENV}.toml`, then environment
variables (`APP_SECTION__KEY`). The most common ones:

| Variable                          | Default                         | Purpose                                        |
| --------------------------------- | ------------------------------- | ---------------------------------------------- |
| `APP_ENV`                         | `development`                   | `development`, `test` or `production`          |
| `DATABASE_URL`                    | `sqlite://app.db?mode=rwc`      | Selects the backend by scheme                  |
| `APP_JWT__SECRET`                 | dev value                       | ≥ 32 bytes; production refuses the dev value   |
| `PORT` / `APP_SERVER__PORT`       | `8080`                          | Listen port                                    |
| `APP_DATABASE__AUTO_MIGRATE`      | `true` (`false` in production)  | Migrate on startup                             |
| `APP_DOCS__ENABLED`               | `true` (`false` in production)  | Serve Swagger UI / Scalar / OpenAPI            |
| `APP_DOCS__BASIC_AUTH`            | unset                           | `user:password` to protect the docs            |
| `APP_CORS__ORIGINS`               | `["*"]` (`[]` in production)    | Allowed origins                                |
| `APP_RATE_LIMIT__PER_SECOND` / `__BURST` | `20` / `40`              | Per-IP limit on `/api/v1`                      |
| `APP_SERVER__TRUST_PROXY_HEADERS` | `false`                         | Use `X-Forwarded-For` behind a trusted proxy   |
| `APP_ACCOUNT__FRONTEND_URL`       | `http://localhost:3000`         | Base of the links in emails                    |
| `APP_ACCOUNT__REQUIRE_VERIFIED_EMAIL` | `false`                     | Refuse login until the email is verified       |
| `APP_MAIL__DRIVER`                | `log` (`smtp` in production)    | `log`, `smtp` or `memory` (tests)              |
| `APP_MAIL__FROM`                  | `Rust API Starter <no-reply@localhost>` | Sender of every email                  |
| `APP_MAIL__SMTP__HOST` / `__PORT` / `__TLS` | `localhost` / `587` / `starttls` | SMTP server; `tls` for port 465     |
| `APP_MAIL__SMTP__USERNAME` / `__PASSWORD` | unset                   | SMTP credentials                               |
| `APP_JOBS__EMBEDDED_WORKER`       | `true`                          | Run the job worker inside `app serve`          |
| `APP_SECURITY__HSTS`              | `false` (`true` in production)  | Send `Strict-Transport-Security`               |
| `APP_SECURITY__IDEMPOTENCY_TTL_SECS` | `86400`                      | How long `Idempotency-Key` responses are kept  |
| `APP_LOG__FORMAT`                 | `pretty` (`json` in production) | Log output                                     |

Invalid settings stop the process at startup with a clear message.

## The `app` binary

```text
app serve                              run the HTTP server (default command), plus the job worker
app worker                             run only the job worker
app migrate up | down --steps N | fresh --yes | status
app seed                               demo accounts and sample data (idempotent)
app create-admin --email a@b.c         password from APP_ADMIN_PASSWORD
app openapi [--out openapi.json]       export the OpenAPI document (no DB needed)
app healthcheck                        exit 0 when /health/live answers 200
```

In production, run `app migrate up` as a release step; `auto_migrate` is off there. To
scale the worker separately, run `app worker` processes and set
`APP_JOBS__EMBEDDED_WORKER=false` on the API.

## Generating a resource

```bash
cargo xtask make-resource note --field title:string --field body:text? --field pinned:bool
make snapshot     # accept the new endpoints in the OpenAPI snapshot
make test-all
```

This creates `/api/v1/notes` with list (cursor pagination), create, get, partial update
and delete, owned by the calling user (admins see all), on every backend. Field types are
`string` (≤ 255 chars), `text`, `int`, `bool` and `datetime`; `?` makes a field optional,
and `null` clears it in a PATCH. Generated files are plain code meant to be edited; the
generator never touches them again. [docs/adding-a-module.md](docs/adding-a-module.md)
lists what it writes and what to do by hand for things it does not cover (filters,
relations between resources).

## Project layout

```text
crates/
├─ domain/         entities, pagination, repository traits (no web/DB dependencies)
├─ application/    services: auth, account, users, projects, tasks; job queue and runner
├─ infra-memory/   in-memory backend (also used by the service unit tests)
├─ infra-sql/      SeaORM backend for PostgreSQL / MySQL / MariaDB / SQLite
├─ migration/      portable schema migrations
├─ infra-mongo/    MongoDB backend
├─ api/            Axum router, extractors, middleware, OpenAPI, config, bootstrap
│  └─ tests/it/    end-to-end suite (real server, real HTTP, any backend)
└─ cli/            the `app` binary
xtask/             `cargo xtask make-resource` generator
```

How a request flows through these layers, and why they are split this way:
[docs/architecture.md](docs/architecture.md). Adding a resource is a checklist in
[docs/adding-a-module.md](docs/adding-a-module.md).

## Testing

```bash
make test        # unit tests + E2E suite on a throwaway SQLite file, no Docker
make test-all    # starts every database in Docker, runs the E2E suite on each backend
make test-db DB=mysql
make lint        # rustfmt check + clippy -D warnings, default and all features
make ci          # lint + test-all
```

The end-to-end tests start the real router (and job worker) on a random port and talk
HTTP to it. They cover auth flows (rotation, reuse detection, deactivation), email
verification and password reset through the delivered emails, sessions, idempotent
retries, security headers, ownership isolation,
pagination in both directions, literal `%`/`_` search, cascading soft delete, rate
limiting, body limits, request IDs, metrics, and the OpenAPI document. If an API change is
intended, accept the new contract with `make snapshot`.

## Limitations

- **SQL Server is not supported.** SeaORM's MSSQL driver is not open source. A backend
  can still be added by implementing the repository traits by hand (e.g. with `tiberius`).
- **MongoDB needs a replica set** (or a sharded cluster), because token rotation and
  cascading deletes use multi-document transactions. A single-node replica set is enough;
  `docker-compose.yml` starts one.
- **The rate limiter keeps state in memory**, per process. With several replicas, each one
  enforces the limit on its own; use a shared store (e.g. Redis) or the gateway's limiter
  if you need a global one.
- **No cache layer.** Nothing here needs one yet: idempotency keys, jobs and rate-limit
  state live in the database or in memory. Add Redis (or similar) when you have a hot read
  path to cache or need cross-replica rate limiting.
- **The job queue polls the database** (every second by default). That is plenty for
  emails and similar work, and needs no extra infrastructure, but it is not a message
  broker: for high throughput or fan-out, use a real queue. Delivery is at least once, so
  job handlers should be idempotent.
- **Emails are plain text.** Templates are Rust functions in `application/src/mail.rs`;
  swap in a template engine if you need HTML.
- **JWTs are signed with HS256** (shared secret). Switch to RS256/EdDSA in
  `application/src/auth.rs` if other services must verify tokens without the secret.

## License

[MIT](LICENSE)
