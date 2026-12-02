//! OpenAPI document and the documentation UIs.
//!
//! * `/docs`         Swagger UI (try requests, **Authorize** with a JWT)
//! * `/scalar`       Scalar API reference
//! * `/openapi.json` the raw OpenAPI document

use std::sync::Arc;

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use utoipa::{
    Modify, OpenApi,
    openapi::{
        self, ContentBuilder, RefOr, ResponseBuilder,
        path::{Operation, ParameterBuilder, ParameterIn},
        schema::Ref,
        security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
    },
};
use utoipa_scalar::{Scalar, Servable};
use utoipa_swagger_ui::SwaggerUi;

use crate::{config::DocsConfig, error::ProblemDetails, state::AppState};

pub const DOCS_PATH: &str = "/docs";
pub const SCALAR_PATH: &str = "/scalar";
pub const OPENAPI_PATH: &str = "/openapi.json";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Rust API Starter",
        description = include_str!("../openapi-intro.md"),
        license(name = "MIT", identifier = "MIT"),
    ),
    tags(
        (name = "Health", description = "Liveness and readiness probes"),
        (name = "Auth", description = "Registration, login and token lifecycle"),
        (name = "Account", description = "Email verification, password reset and change, sessions"),
        (name = "Users", description = "User administration"),
        (name = "Projects", description = "Projects owned by the caller"),
        (name = "Tasks", description = "Tasks inside a project"),
    ),
    components(schemas(ProblemDetails)),
    modifiers(&SecurityAddon),
)]
pub struct ApiDoc;

/// Registers the `bearer_auth` scheme referenced by protected operations;
/// this is what makes Swagger UI's **Authorize** button work.
struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer_auth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some("Access token from `POST /api/v1/auth/login`"))
                    .build(),
            ),
        );
    }
}

/// Adds the responses every operation can produce, so handlers only list the
/// ones specific to them:
///
/// * `401` on every operation that requires a bearer token,
/// * `429` on every `/api/v1` operation (rate limited),
/// * `500` everywhere.
pub fn add_common_responses(api: &mut openapi::OpenApi) {
    let components = api.components.get_or_insert_with(Default::default);
    let problem = |description: &str| {
        ResponseBuilder::new()
            .description(description)
            .content(
                "application/problem+json",
                ContentBuilder::new()
                    .schema(Some(Ref::from_schema_name("ProblemDetails")))
                    .build(),
            )
            .build()
    };
    components.responses.insert(
        "Unauthorized".into(),
        RefOr::T(problem("Missing, invalid or expired access token")),
    );
    components.responses.insert(
        "TooManyRequests".into(),
        RefOr::T(problem(
            "Rate limit exceeded; retry after the `retry-after` header",
        )),
    );
    components.responses.insert(
        "IdempotencyConflict".into(),
        RefOr::T(problem(
            "A request with the same Idempotency-Key is still being processed",
        )),
    );
    components.responses.insert(
        "InternalError".into(),
        RefOr::T(problem("Unexpected server error")),
    );

    for (path, item) in api.paths.paths.iter_mut() {
        let ops = [
            &mut item.get,
            &mut item.post,
            &mut item.put,
            &mut item.patch,
            &mut item.delete,
        ];
        for op in ops.into_iter().flatten() {
            let secured = op.security.as_ref().is_some_and(|s| !s.is_empty());
            if secured {
                insert_ref(op, "401", "Unauthorized");
            }
            if path.starts_with("/api/") {
                insert_ref(op, "429", "TooManyRequests");
            }
            insert_ref(op, "500", "InternalError");
        }
        // Authenticated POSTs accept an Idempotency-Key (see `idempotency`).
        if let Some(op) = item.post.as_mut()
            && path.starts_with("/api/")
            && op.security.as_ref().is_some_and(|s| !s.is_empty())
        {
            op.parameters.get_or_insert_with(Vec::new).push(RefOr::T(
                ParameterBuilder::new()
                    .name("Idempotency-Key")
                    .parameter_in(ParameterIn::Header)
                    .description(Some(
                        "Unique key (1-255 chars) that makes a retry of this request return \
                         the first response instead of running it again. Stored per user for \
                         `security.idempotency_ttl_secs`; replays carry \
                         `Idempotent-Replayed: true`.",
                    ))
                    .schema(Some(
                        utoipa::openapi::ObjectBuilder::new()
                            .schema_type(utoipa::openapi::schema::Type::String)
                            .min_length(Some(1))
                            .max_length(Some(255)),
                    ))
                    .build(),
            ));
            op.responses
                .responses
                .entry("409".into())
                .or_insert_with(|| RefOr::Ref(Ref::from_response_name("IdempotencyConflict")));
        }
    }
}

fn insert_ref(op: &mut Operation, status: &str, name: &str) {
    op.responses
        .responses
        .entry(status.into())
        .or_insert_with(|| RefOr::Ref(Ref::from_response_name(name)));
}

/// The complete OpenAPI document, built from the same router the server runs.
pub fn openapi() -> openapi::OpenApi {
    let mut api = crate::app::openapi_router(None).split_for_parts().1;
    add_common_responses(&mut api);
    api
}

/// Swagger UI, Scalar and the raw document, optionally behind Basic auth.
pub fn router(api: openapi::OpenApi, cfg: &DocsConfig) -> Router<AppState> {
    let swagger = SwaggerUi::new(DOCS_PATH)
        .url(OPENAPI_PATH, api.clone())
        .config(
            utoipa_swagger_ui::Config::default()
                .persist_authorization(true)
                .try_it_out_enabled(true)
                .display_request_duration(true),
        );
    let router = Router::new()
        .merge(swagger)
        .merge(Scalar::with_url(SCALAR_PATH, api));
    match &cfg.basic_auth {
        Some(creds) => router.layer(middleware::from_fn_with_state(
            Arc::new(format!("Basic {}", STANDARD.encode(creds))),
            basic_auth,
        )),
        None => router,
    }
}

async fn basic_auth(State(expected): State<Arc<String>>, req: Request, next: Next) -> Response {
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .map(HeaderValue::as_bytes)
        .unwrap_or_default();
    if constant_time_eq(given, expected.as_bytes()) {
        return next.run(req).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"api-docs\"")],
    )
        .into_response()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
