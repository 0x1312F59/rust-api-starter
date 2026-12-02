//! `app`: one binary for every operational task.
//!
//! ```text
//! app serve                     # run the HTTP server (default)
//! app worker                    # run only the background job worker
//! app migrate up|down|fresh|status
//! app seed                      # demo admin + user with sample data
//! app create-admin --email ... --name ...   # password from APP_ADMIN_PASSWORD or prompt-free flag
//! app openapi [--out openapi.json]
//! app healthcheck               # exit 0 if /health/live answers 200 (for Docker)
//! ```

use std::path::PathBuf;

use anyhow::Context;
use api::{AppState, Config, bootstrap::Store, docs, telemetry};
use application::{Actor, NewProject, NewTask};
use clap::{Parser, Subcommand};
use domain::{Role, TaskPriority, TaskStatus};

#[derive(Parser)]
#[command(name = "app", version, about = "Rust API Starter")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP server (plus the job worker when
    /// `jobs.embedded_worker` is on).
    Serve,
    /// Run only the background job worker. Scale these separately from the
    /// API and set `APP_JOBS__EMBEDDED_WORKER=false` on the API.
    Worker,
    /// Manage the database schema (SQL migrations / MongoDB indexes).
    Migrate {
        #[command(subcommand)]
        action: MigrateAction,
    },
    /// Insert demo accounts and sample projects.
    Seed,
    /// Create an administrator account.
    CreateAdmin {
        #[arg(long)]
        email: String,
        #[arg(long, default_value = "Administrator")]
        name: String,
        /// Prefer the environment variable so the password stays out of
        /// shell history.
        #[arg(long, env = "APP_ADMIN_PASSWORD", hide_env_values = true)]
        password: String,
    },
    /// Probe `/health/live` on the local server; exit code 0 when healthy.
    /// Used by the Docker HEALTHCHECK (the distroless image has no curl).
    Healthcheck,
    /// Print the OpenAPI document (or write it to a file).
    Openapi {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum MigrateAction {
    /// Apply pending migrations.
    Up,
    /// Roll back the last N migrations (SQL only).
    Down {
        #[arg(long, default_value_t = 1)]
        steps: u32,
    },
    /// Drop everything and re-apply all migrations. Destroys data.
    Fresh {
        /// Required confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// Show applied and pending migrations.
    Status,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // `openapi` needs no configuration or database.
    if let Some(Command::Openapi { out }) = &cli.command {
        let json = serde_json::to_string_pretty(&docs::openapi())?;
        match out {
            Some(path) => {
                std::fs::write(path, json + "\n")
                    .with_context(|| format!("writing {}", path.display()))?;
                eprintln!("wrote {}", path.display());
            }
            None => println!("{json}"),
        }
        return Ok(());
    }

    let config = Config::load()?;
    if let Some(Command::Healthcheck) = cli.command {
        return healthcheck(config.server.port);
    }
    telemetry::init_tracing(&config.log);

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => api::serve(config).await,
        Command::Worker => api::run_worker(config).await,
        Command::Migrate { action } => migrate(&config, action).await,
        Command::Seed => seed(config).await,
        Command::CreateAdmin {
            email,
            name,
            password,
        } => {
            let state = connect(config).await?;
            let user = state
                .services
                .auth
                .create_user(&email, &password, &name, Role::Admin)
                .await?;
            println!("created admin {} ({})", user.email, user.id);
            Ok(())
        }
        Command::Openapi { .. } | Command::Healthcheck => unreachable!("handled above"),
    }
}

fn healthcheck(port: u16) -> anyhow::Result<()> {
    use std::{
        io::{Read, Write},
        net::TcpStream,
        time::Duration,
    };
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"GET /health/live HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut head = [0u8; 12];
    stream.read_exact(&mut head)?;
    anyhow::ensure!(
        head.ends_with(b" 200"),
        "unhealthy: {}",
        String::from_utf8_lossy(&head)
    );
    Ok(())
}

async fn connect(mut config: Config) -> anyhow::Result<AppState> {
    config.database.auto_migrate = true;
    AppState::from_config(config).await
}

async fn migrate(config: &Config, action: MigrateAction) -> anyhow::Result<()> {
    let store = Store::connect(&config.database).await?;
    println!("backend: {}", store.backend());
    match action {
        MigrateAction::Up => {
            store.migrate_up().await?;
            println!("migrations applied");
        }
        MigrateAction::Down { steps } => {
            store.migrate_down(steps).await?;
            println!("rolled back {steps} migration(s)");
        }
        MigrateAction::Fresh { yes } => {
            anyhow::ensure!(yes, "`migrate fresh` deletes all data; re-run with --yes");
            store.migrate_fresh().await?;
            println!("database reset");
        }
        MigrateAction::Status => {
            let status = store.migration_status().await?;
            if status.is_empty() {
                println!(
                    "no versioned migrations for this backend (indexes are created by `migrate up`)"
                );
            }
            for (name, applied) in status {
                println!("{} {name}", if applied { "[x]" } else { "[ ]" });
            }
        }
    }
    Ok(())
}

/// Demo data. Idempotent: existing accounts are left alone.
async fn seed(config: Config) -> anyhow::Result<()> {
    let state = connect(config).await?;
    let auth = &state.services.auth;

    let accounts = [
        ("admin@example.com", "Admin", Role::Admin),
        ("user@example.com", "Demo User", Role::User),
    ];
    for (email, name, role) in accounts {
        match auth.create_user(email, "password123", name, role).await {
            Ok(user) => {
                println!("created {role} {email} / password123");
                if role == Role::User {
                    sample_projects(&state, &Actor::from(&user)).await?;
                }
            }
            Err(application::ServiceError::Conflict(_)) => println!("{email} already exists"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

async fn sample_projects(state: &AppState, owner: &Actor) -> anyhow::Result<()> {
    let s = &state.services;
    let project = s
        .projects
        .create(
            owner,
            NewProject {
                name: "Website relaunch".into(),
                description: Some("Sample project created by `app seed`".into()),
            },
        )
        .await?;
    let tasks = [
        (
            "Write landing page copy",
            TaskStatus::Done,
            TaskPriority::High,
        ),
        (
            "Design pricing page",
            TaskStatus::InProgress,
            TaskPriority::Medium,
        ),
        ("Set up analytics", TaskStatus::Todo, TaskPriority::Low),
    ];
    for (title, status, priority) in tasks {
        s.tasks
            .create(
                owner,
                project.id,
                NewTask {
                    title: title.into(),
                    status: Some(status),
                    priority: Some(priority),
                    ..Default::default()
                },
            )
            .await?;
    }
    println!(
        "created sample project \"{}\" with {} tasks",
        project.name,
        tasks.len()
    );
    Ok(())
}
