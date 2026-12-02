//! Router assembly and the HTTP server.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    body::Body,
    extract::DefaultBodyLimit,
    http::{HeaderName, HeaderValue, Method, Request, StatusCode, header},
    middleware,
    response::IntoResponse,
    routing::get,
};
use tower::ServiceBuilder;
use tower_governor::{
    GovernorError, GovernorLayer,
    governor::GovernorConfigBuilder,
    key_extractor::{KeyExtractor, PeerIpKeyExtractor, SmartIpKeyExtractor},
};
use tower_http::{
    compression::CompressionLayer,
    cors::{AllowOrigin, CorsLayer},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::{
    config::{Config, CorsConfig, RateLimitConfig},
    docs::{self, ApiDoc},
    error::{self, ProblemDetails},
    idempotency,
    middleware::{security_headers, track_metrics},
    routes,
    state::AppState,
    telemetry,
};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// Every documented route. `rate_limit` adds the limiter to `/api/v1`; the
/// OpenAPI document is identical either way.
pub fn openapi_router(rate_limit: Option<(&RateLimitConfig, bool)>) -> OpenApiRouter<AppState> {
    let mut v1 = routes::api_v1();
    if let Some((cfg, trust_proxy)) = rate_limit {
        v1 = if trust_proxy {
            with_rate_limit(v1, cfg, SmartIpKeyExtractor)
        } else {
            with_rate_limit(v1, cfg, PeerIpKeyExtractor)
        };
    }
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(routes::health::router())
        .nest("/api/v1", v1)
}

fn with_rate_limit<K>(
    router: OpenApiRouter<AppState>,
    cfg: &RateLimitConfig,
    key: K,
) -> OpenApiRouter<AppState>
where
    K: KeyExtractor + Send + Sync + 'static,
    K::Key: Send + Sync + 'static,
{
    // governor's `period` is the time to replenish ONE request.
    let period = Duration::from_nanos(1_000_000_000 / cfg.per_second.max(1));
    let Some(config) = GovernorConfigBuilder::default()
        .key_extractor(key)
        .period(period)
        .burst_size(cfg.burst)
        .use_headers()
        .finish()
    else {
        tracing::warn!("invalid rate limit settings, limiter disabled");
        return router;
    };
    let config = Arc::new(config);

    // Forget idle clients periodically so the key map does not grow forever.
    let limiter = config.limiter().clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            limiter.retain_recent();
        }
    });

    router.layer(GovernorLayer::new(config).error_handler(rate_limit_error))
}

/// Renders limiter rejections as problem details.
fn rate_limit_error(err: GovernorError) -> axum::http::Response<Body> {
    match err {
        GovernorError::TooManyRequests { wait_time, headers } => {
            let mut res = ProblemDetails::new(
                StatusCode::TOO_MANY_REQUESTS,
                Some(format!("rate limit exceeded, retry in {wait_time}s")),
            )
            .into_response_with(StatusCode::TOO_MANY_REQUESTS);
            if let Some(h) = headers {
                res.headers_mut().extend(h);
            }
            if let Ok(v) = HeaderValue::from_str(&wait_time.to_string()) {
                res.headers_mut().insert(header::RETRY_AFTER, v);
            }
            res
        }
        GovernorError::UnableToExtractKey => ProblemDetails::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some("could not determine client address".to_owned()),
        )
        .into_response_with(StatusCode::INTERNAL_SERVER_ERROR),
        GovernorError::Other { code, msg, .. } => {
            ProblemDetails::new(code, msg).into_response_with(code)
        }
    }
}

fn cors(cfg: &CorsConfig) -> CorsLayer {
    let origin = if cfg.origins.iter().any(|o| o == "*") {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(
            cfg.origins
                .iter()
                .filter_map(|o| HeaderValue::from_str(o).ok()),
        )
    };
    CorsLayer::new()
        .allow_origin(origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            REQUEST_ID,
            idempotency::HEADER,
        ])
        .expose_headers([REQUEST_ID, header::RETRY_AFTER, idempotency::REPLAYED])
        .max_age(Duration::from_secs(3600))
}

/// Builds the complete application router.
pub fn router(state: AppState) -> Router {
    let cfg = state.config.clone();
    let rate_limit = cfg
        .rate_limit
        .enabled
        .then_some((&cfg.rate_limit, cfg.server.trust_proxy_headers));
    let (mut app, mut api) = openapi_router(rate_limit).split_for_parts();
    docs::add_common_responses(&mut api);
    if cfg.docs.enabled {
        app = app.merge(docs::router(api, &cfg.docs));
    }
    if cfg.metrics.enabled
        && let Some(handle) = telemetry::prometheus()
    {
        app = app.route("/metrics", get(move || std::future::ready(handle.render())));
    }

    let request_id_span = |req: &Request<Body>| {
        let request_id = req
            .headers()
            .get(&REQUEST_ID)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-");
        tracing::info_span!(
            "http",
            method = %req.method(),
            uri = %req.uri(),
            request_id = %request_id,
        )
    };

    let idempotency_layer = middleware::from_fn_with_state(state.clone(), idempotency::idempotency);
    app.fallback(error::not_found).with_state(state).layer(
        // Outermost first: the request id exists before tracing starts,
        // and is copied onto the response at the end.
        ServiceBuilder::new()
            .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
            .layer(TraceLayer::new_for_http().make_span_with(request_id_span))
            .layer(PropagateRequestIdLayer::new(REQUEST_ID))
            .layer(middleware::from_fn_with_state(
                cfg.security.hsts,
                security_headers,
            ))
            .layer(middleware::from_fn(track_metrics))
            .layer(cors(&cfg.cors))
            .layer(CompressionLayer::new())
            .layer(TimeoutLayer::with_status_code(
                StatusCode::REQUEST_TIMEOUT,
                cfg.request_timeout(),
            ))
            .layer(DefaultBodyLimit::max(cfg.server.body_limit_bytes))
            .layer(idempotency_layer),
    )
}

/// Connects the database, builds the router and serves until SIGINT/SIGTERM.
pub async fn serve(config: Config) -> anyhow::Result<()> {
    let addr = config.addr()?;
    let state = AppState::from_config(config).await?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let worker = state.config.jobs.embedded_worker.then(|| {
        let runner = state.worker.clone();
        tokio::spawn(async move { runner.run(stopped(stop_rx)).await })
    });
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(
        "listening on http://{addr}  (Swagger UI: http://{addr}{})",
        docs::DOCS_PATH
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    tracing::info!("server stopped");
    let _ = stop_tx.send(true);
    if let Some(handle) = worker {
        let _ = handle.await;
    }
    Ok(())
}

/// Runs only the job worker until SIGINT/SIGTERM (`app worker`).
pub async fn run_worker(config: Config) -> anyhow::Result<()> {
    let state = AppState::from_config(config).await?;
    state.worker.run(shutdown_signal()).await;
    Ok(())
}

async fn stopped(mut rx: tokio::sync::watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received, draining connections");
}

impl IntoResponse for ProblemDetails {
    fn into_response(self) -> axum::response::Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        self.into_response_with(status)
    }
}
