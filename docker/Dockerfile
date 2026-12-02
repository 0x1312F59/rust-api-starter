# syntax=docker/dockerfile:1.7
#
# Multi-stage build → distroless runtime (~30 MB, no shell, runs as non-root).
#
#   docker build -f docker/Dockerfile -t rust-api-starter .
#   docker build -f docker/Dockerfile --build-arg FEATURES=postgres -t api-pg .

ARG RUST_VERSION=1

FROM rust:${RUST_VERSION}-slim-bookworm AS build
WORKDIR /src
# Backends compiled into the binary. Trim to what you deploy for a smaller,
# faster build.
ARG FEATURES=all-backends
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p cli --no-default-features --features "${FEATURES}" \
    && cp target/release/app /app \
    && mkdir -p /data

FROM gcr.io/distroless/cc-debian12:nonroot
WORKDIR /app
COPY --from=build /app /app/app
COPY config /app/config
COPY --from=build --chown=nonroot:nonroot /data /data
ENV APP_CONFIG_DIR=/app/config \
    APP_SERVER__HOST=0.0.0.0 \
    APP_SERVER__PORT=8080
EXPOSE 8080
VOLUME ["/data"]
HEALTHCHECK --interval=10s --timeout=3s --retries=3 CMD ["/app/app", "healthcheck"]
ENTRYPOINT ["/app/app"]
CMD ["serve"]
