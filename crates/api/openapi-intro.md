Production-ready REST API boilerplate in Rust (Axum, SeaORM, MongoDB).

**Getting started in Swagger UI**

1. `POST /api/v1/auth/register` to create an account.
2. `POST /api/v1/auth/login` and copy `access_token`.
3. Click **Authorize**, paste the token, and call any protected endpoint.

**Conventions**

* Errors are [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) problem details (`application/problem+json`).
* Lists use cursor pagination: pass `next_cursor` back as `cursor`.
* Every response carries an `x-request-id` header (send your own to correlate logs).
* `/api/v1` is rate limited per client IP; `429` responses include `retry-after`.
* Authenticated `POST`s accept an `Idempotency-Key` header: retrying with the same key returns the first response (`Idempotent-Replayed: true`) instead of repeating the action.
