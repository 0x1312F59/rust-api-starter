# Common tasks. Every target is a thin wrapper over cargo / docker compose,
# so nothing here is required, just convenient.

SHELL := /bin/bash
.DEFAULT_GOAL := help

DB ?= sqlite
COMPOSE := docker compose
ALL_DB_PROFILES := --profile postgres --profile mysql --profile mariadb --profile mongo

# Connection strings for the databases started by docker-compose.yml.
URL_memory   := memory://
URL_sqlite   := sqlite://app.db?mode=rwc
URL_postgres := postgres://app:app@127.0.0.1:55432/app
URL_mysql    := mysql://app:app@127.0.0.1:53306/app
URL_mariadb  := mariadb://app:app@127.0.0.1:53307/app
URL_mongo    := mongodb://127.0.0.1:57017/app?directConnection=true

# Same, as seen from the api container.
INNER_postgres := postgres://app:app@postgres:5432/app
INNER_mysql    := mysql://app:app@mysql:3306/app
INNER_mariadb  := mariadb://app:app@mariadb:3306/app
INNER_mongo    := mongodb://mongo:27017/app?directConnection=true

BACKENDS := memory sqlite postgres mysql mariadb mongo

.PHONY: help
help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'

.PHONY: run
run: ## Run the API locally (DB=sqlite|memory|postgres|mysql|mariadb|mongo)
	DATABASE_URL='$(URL_$(DB))' cargo run -p cli --features all-backends -- serve

.PHONY: worker
worker: ## Run only the background job worker (DB=...)
	DATABASE_URL='$(URL_$(DB))' cargo run -p cli --features all-backends -- worker

.PHONY: mail
mail: ## Start Mailpit (SMTP localhost:51025, inbox http://localhost:58025)
	$(COMPOSE) --profile mail up -d --wait mailpit
	@echo "Inbox: http://localhost:58025  (run with APP_MAIL__DRIVER=smtp APP_MAIL__SMTP__PORT=51025 APP_MAIL__SMTP__TLS=none)"

.PHONY: seed
seed: ## Create demo accounts + sample data (DB=...)
	DATABASE_URL='$(URL_$(DB))' cargo run -p cli --features all-backends -- seed

.PHONY: db-up
db-up: ## Start every database container and wait until healthy
	$(COMPOSE) $(ALL_DB_PROFILES) up -d --wait postgres mysql mariadb mongo

.PHONY: db-down
db-down: ## Stop database containers and delete their data
	$(COMPOSE) $(ALL_DB_PROFILES) down -v

.PHONY: up
up: ## Run API + database in Docker (DB=sqlite|postgres|mysql|mariadb|mongo)
ifeq ($(DB),sqlite)
	$(COMPOSE) up --build -d --wait api
else
	DATABASE_URL='$(INNER_$(DB))' $(COMPOSE) --profile $(DB) up --build -d --wait
endif
	@echo "Swagger UI: http://localhost:$${API_PORT:-8080}/docs"

.PHONY: down
down: ## Stop the Docker stack
	$(COMPOSE) $(ALL_DB_PROFILES) down

.PHONY: fmt
fmt: ## Format the code
	cargo fmt --all

.PHONY: lint
lint: ## rustfmt check + clippy (warnings are errors), default and all features
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo clippy --workspace --all-targets --features api/all-backends -- -D warnings

.PHONY: test
test: ## Unit tests + E2E suite on SQLite (no Docker needed)
	cargo test --workspace

.PHONY: test-db
test-db: ## E2E suite against one backend (DB=...)
	TEST_DATABASE_URL='$(URL_$(DB))' cargo test -p api --features all-backends --test it

.PHONY: test-all
test-all: db-up ## E2E suite against every backend
	@set -e; for b in $(BACKENDS); do \
		echo "==> $$b"; \
		$(MAKE) --no-print-directory test-db DB=$$b; \
	done

.PHONY: snapshot
snapshot: ## Accept an intended OpenAPI change (rewrites the snapshot)
	INSTA_UPDATE=always cargo test -p api --test it openapi_snapshot

.PHONY: openapi
openapi: ## Write the OpenAPI document to openapi.json
	cargo run -q -p cli -- openapi --out openapi.json

.PHONY: deny
deny: ## License / advisory checks (needs cargo-deny)
	cargo deny --workspace --all-features check

.PHONY: ci
ci: lint test-all ## Everything CI would run, locally
