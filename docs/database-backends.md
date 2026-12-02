# Database backends

The backend is chosen at startup from the `DATABASE_URL` scheme
(`crates/api/src/bootstrap.rs`). Each one is a cargo feature; a binary built without a
backend's feature refuses that URL with a message saying which feature to enable.

```bash
cargo build -p cli --no-default-features --features postgres      # PostgreSQL only
cargo build -p cli --features all-backends                         # everything
docker build -f docker/Dockerfile --build-arg FEATURES=mongo .     # MongoDB-only image
```

## How one codebase serves five databases

| Concern                 | PostgreSQL           | MySQL / MariaDB            | SQLite                 | MongoDB                         |
| ----------------------- | -------------------- | -------------------------- | ---------------------- | ------------------------------- |
| Implementation          | `infra-sql` (SeaORM) | same                       | same                   | `infra-mongo`                   |
| Schema                  | `migration` crate    | same migrations            | same migrations        | `ensure_indexes()`              |
| UUID storage            | `uuid`               | `BINARY(16)`               | blob                   | BSON binary subtype 4           |
| Timestamps              | `timestamptz`        | `DATETIME(6)`, UTC         | text (RFC 3339)        | BSON date (ms)                  |
| Enums                   | `varchar`            | `varchar`                  | text                   | string                          |
| Case-insensitive search | `LOWER(col) LIKE`    | same                       | same                   | `$regex` with `i`, escaped      |
| Unique violation        | `23505`              | `1062`                     | `2067`                 | `11000`                         |
| Transactions            | yes                  | yes (InnoDB)               | yes                    | replica set required            |
| Job claim               | conditional `UPDATE` | same                       | same                   | `findOneAndUpdate`              |

The rules that keep the backends interchangeable:

- **Timestamps are truncated to milliseconds** before they are stored
  (`domain::time::now`). MongoDB keeps only milliseconds; truncating at the source means a
  value read back from any backend equals the value written. The E2E suite asserts that a
  created resource and its read-back are identical.
- **MySQL gets `DATETIME(6)` instead of `TIMESTAMP`.** sea-query maps
  `timestamp_with_time_zone` to MySQL `TIMESTAMP`, which stores whole seconds and overflows
  in 2038 (`crates/migration/src/common.rs`).
- **Enums are strings.** No PostgreSQL `CREATE TYPE`, no MySQL `ENUM`, so the same
  migration runs everywhere and adding a variant needs no schema change.
- **Search lower-cases both sides.** PostgreSQL `LIKE` is case-sensitive, MySQL's depends
  on the collation and SQLite folds only ASCII. User input is escaped so `%` and `_` match
  literally. The escape character is `!` because backslash handling differs between MySQL
  and the others.
- **Unique violations become `RepoError::Conflict`.** SeaORM normalizes the SQL codes; the
  MongoDB backend checks for `11000` itself. Services see one error type.
- **Ordering uses the UUID v7 primary key**, whose byte order is creation order in every
  storage format listed above.
- **MariaDB URLs** (`mariadb://`) are rewritten to `mysql://` for the sqlx MySQL driver.
- **Claims are conditional writes, not locks.** `SELECT ... FOR UPDATE SKIP LOCKED` would
  be the usual way to claim jobs, but SQLite has no row locks. Instead the worker reads
  candidates and claims each with `UPDATE ... WHERE id = ? AND <still runnable>`; only the
  worker whose update affects the row owns the job. Single-use email tokens are consumed
  the same way. MongoDB does both with one `findOneAndUpdate`.
- **Idempotency keys use first-write-wins inserts** on a unique key (`idempotency_keys.id`
  or Mongo `_id`), so concurrent identical requests cannot both run.
- **New columns on existing tables are nullable.** Migration 3 adds session fields to
  `refresh_tokens`; rows from before it read back as single-token sessions. Each column is
  added in its own `ALTER TABLE`, because SQLite accepts one change per statement.
- **In-memory SQLite** (`sqlite::memory:`) is forced to a single pooled connection,
  because each connection to `:memory:` is a separate empty database.

## MongoDB specifics

- Token rotation and project deletion (which cascades to tasks) use multi-document
  transactions, which MongoDB only allows on a replica set or sharded cluster. The compose
  service runs `mongod --replSet rs0` and its healthcheck initiates the set.
- Connecting from the host to that single-node set needs `?directConnection=true`, because
  the member advertises itself as `localhost:27017` inside the container.
- The database name comes from the URL path (`mongodb://host/mydb`); it defaults to `app`.
- `app migrate up` creates the indexes (unique `email`, unique `token_hash` on refresh and
  email tokens, `(owner_id, _id)`, `(project_id, _id)`, `(status, run_at)` on jobs,
  `expires_at` on idempotency keys). `app migrate fresh --yes` drops the database.

## Adding another backend

1. Create `crates/infra-<name>` and implement every trait in `domain::repo` (the
   `AllRepos` bound lists them: `Database`, `UserRepo`, `TokenRepo`, `ProjectRepo`,
   `TaskRepo`, `OneTimeTokenRepo`, `JobRepo`, `IdempotencyRepo`). `infra-memory` is the
   shortest reference implementation.
2. Honour the contracts documented on the traits: soft-deleted rows are invisible to
   `find`/`list`, `rotate` is atomic and returns `false` on an already-revoked token,
   `soft_delete` on a project cascades to its tasks, duplicate emails/token hashes return
   `RepoError::Conflict`, `consume` and `claim` never hand the same token or job to two
   callers, and `IdempotencyRepo::begin` stores only the first record for a key.
3. Add a feature and a `Store` variant in `crates/api/src/bootstrap.rs`, plus the URL
   scheme in `Backend::from_url`.
4. Add a service to `docker-compose.yml` and a `URL_<name>` line plus a `BACKENDS` entry in
   the `Makefile`. Run `make test-db DB=<name>`: the whole E2E suite is the conformance
   test.
