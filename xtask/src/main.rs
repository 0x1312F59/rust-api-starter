//! Developer tasks.
//!
//! ```text
//! cargo xtask make-resource <name> [--plural <plural>] --field <name>:<type>[?] ...
//! ```
//!
//! Scaffolds an owner-scoped CRUD resource through every layer, the same
//! shape as `projects`: domain model and repository port, a migration, the
//! in-memory / SQL / MongoDB implementations, a service, routes with OpenAPI
//! docs, and an end-to-end test. New code is wired in at the `// xtask:...`
//! markers, then `cargo fmt` runs.
//!
//! Field types: `string` (≤255 chars), `text`, `int` (i64), `bool`,
//! `datetime` (UTC). A trailing `?` makes the field optional (nullable).
//!
//! Example:
//!
//! ```text
//! cargo xtask make-resource note --field title:string --field body:text? --field pinned:bool
//! ```

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("make-resource") => make_resource(&args[1..]),
        _ => {
            eprintln!(
                "usage: cargo xtask make-resource <name> [--plural <plural>] \
                 --field <name>:<string|text|int|bool|datetime>[?] ..."
            );
            std::process::exit(2);
        }
    }
}

// ------------------------------------------------------------------ model

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ty {
    String,
    Text,
    Int,
    Bool,
    DateTime,
}

struct Field {
    name: String,
    ty: Ty,
    optional: bool,
}

impl Field {
    fn parse(spec: &str) -> Result<Self> {
        let (name, ty) = spec
            .split_once(':')
            .with_context(|| format!("field `{spec}` must look like name:type"))?;
        let (ty, optional) = match ty.strip_suffix('?') {
            Some(t) => (t, true),
            None => (ty, false),
        };
        let ty = match ty {
            "string" => Ty::String,
            "text" => Ty::Text,
            "int" => Ty::Int,
            "bool" => Ty::Bool,
            "datetime" => Ty::DateTime,
            other => bail!("unknown field type `{other}` (string, text, int, bool, datetime)"),
        };
        check_ident(name, "field")?;
        ensure!(
            !["id", "owner_id", "created_at", "updated_at"].contains(&name),
            "`{name}` is generated automatically"
        );
        Ok(Self {
            name: name.to_owned(),
            ty,
            optional,
        })
    }

    fn is_text(&self) -> bool {
        matches!(self.ty, Ty::String | Ty::Text)
    }

    fn max_len(&self) -> usize {
        if self.ty == Ty::String { 255 } else { 10_000 }
    }

    /// The Rust type of the value, without `Option`.
    fn base(&self) -> &'static str {
        match self.ty {
            Ty::String | Ty::Text => "String",
            Ty::Int => "i64",
            Ty::Bool => "bool",
            Ty::DateTime => "DateTime<Utc>",
        }
    }

    fn rust(&self) -> String {
        opt(self.base(), self.optional)
    }

    fn pascal(&self) -> String {
        pascal(&self.name)
    }
}

fn opt(t: &str, optional: bool) -> String {
    if optional {
        format!("Option<{t}>")
    } else {
        t.to_owned()
    }
}

struct Resource {
    /// `blog_post`
    snake: String,
    /// `BlogPost`
    name: String,
    /// `blog_posts`
    plural: String,
    /// `BlogPosts`
    plural_pascal: String,
    /// `blog-posts`
    path: String,
    /// `Blog posts`
    title: String,
    fields: Vec<Field>,
}

fn check_ident(s: &str, what: &str) -> Result<()> {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else",
        "enum", "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match",
        "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait",
        "true", "try", "type", "unsafe", "use", "where", "while", "yield",
    ];
    let valid = s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !s.ends_with('_')
        && !s.contains("__");
    ensure!(valid, "{what} `{s}` must be snake_case (a-z, 0-9, _)");
    ensure!(!KEYWORDS.contains(&s), "{what} `{s}` is a Rust keyword");
    Ok(())
}

fn pascal(snake: &str) -> String {
    snake
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn pluralize(word: &str) -> String {
    if let Some(stem) = word.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'i', 'o', 'u'])
    {
        return format!("{stem}ies");
    }
    if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|e| word.ends_with(e))
    {
        return format!("{word}es");
    }
    format!("{word}s")
}

impl Resource {
    fn new(snake: &str, plural: Option<&str>, fields: Vec<Field>) -> Result<Self> {
        check_ident(snake, "resource name")?;
        let plural = plural.map_or_else(|| pluralize(snake), str::to_owned);
        check_ident(&plural, "plural")?;
        ensure!(plural != snake, "plural must differ from the name");
        const TAKEN: &[&str] = &[
            "user", "users", "project", "projects", "task", "tasks", "job", "jobs", "account",
            "auth", "health", "session", "sessions", "page", "repo", "time", "model", "error",
        ];
        ensure!(
            !TAKEN.contains(&snake) && !TAKEN.contains(&plural.as_str()),
            "`{snake}` clashes with an existing module"
        );
        ensure!(!fields.is_empty(), "give at least one --field");
        let mut seen = std::collections::HashSet::new();
        for f in &fields {
            ensure!(seen.insert(&f.name), "field `{}` given twice", f.name);
        }
        let title = {
            let words = plural.replace('_', " ");
            let mut c = words.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        };
        Ok(Self {
            name: pascal(snake),
            plural_pascal: pascal(&plural),
            path: plural.replace('_', "-"),
            snake: snake.to_owned(),
            plural,
            title,
            fields,
        })
    }

    /// Replaces `{{Name}}`-style placeholders.
    fn fill(&self, template: &str) -> String {
        template
            .replace("{{Name}}", &self.name)
            .replace("{{snake}}", &self.snake)
            .replace("{{plural}}", &self.plural)
            .replace("{{Plural}}", &self.plural_pascal)
            .replace("{{path}}", &self.path)
            .replace("{{Title}}", &self.title)
    }

    fn each(&self, f: impl Fn(&Field) -> String) -> String {
        self.fields.iter().map(f).collect()
    }

    fn any(&self, f: impl Fn(&Field) -> bool) -> bool {
        self.fields.iter().any(f)
    }
}

// ------------------------------------------------------------------ command

fn make_resource(args: &[String]) -> Result<()> {
    let mut name = None;
    let mut plural = None;
    let mut fields = vec![];
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--field" | "-f" => {
                fields.push(Field::parse(it.next().context("--field needs a value")?)?)
            }
            "--plural" => plural = Some(it.next().context("--plural needs a value")?.clone()),
            flag if flag.starts_with('-') => bail!("unknown option {flag}"),
            value if name.is_none() => name = Some(value.to_owned()),
            value => bail!("unexpected argument {value}"),
        }
    }
    let res = Resource::new(
        &name.context("missing resource name")?,
        plural.as_deref(),
        fields,
    )?;

    let root = workspace_root()?;
    let migration = format!(
        "m{}_create_{}",
        chrono::Utc::now().format("%Y%m%d_%H%M%S"),
        res.plural
    );
    let files: Vec<(PathBuf, String)> = vec![
        (
            root.join(format!("crates/domain/src/{}.rs", res.snake)),
            domain(&res),
        ),
        (
            root.join(format!("crates/migration/src/{migration}.rs")),
            migration_file(&res),
        ),
        (
            root.join(format!("crates/infra-memory/src/{}.rs", res.snake)),
            memory(&res),
        ),
        (
            root.join(format!("crates/infra-sql/src/{}.rs", res.snake)),
            sql(&res),
        ),
        (
            root.join(format!("crates/infra-mongo/src/{}.rs", res.snake)),
            mongo(&res),
        ),
        (
            root.join(format!("crates/application/src/{}.rs", res.plural)),
            service(&res),
        ),
        (
            root.join(format!("crates/api/src/routes/{}.rs", res.plural)),
            routes(&res),
        ),
        (
            root.join(format!("crates/api/tests/it/{}.rs", res.plural)),
            e2e(&res),
        ),
    ];
    for (path, _) in &files {
        ensure!(!path.exists(), "{} already exists", path.display());
    }

    // Edits first: if a marker is missing nothing has been written yet.
    let n = &res.name;
    let (s, p) = (&res.snake, &res.plural);
    let edits: Vec<(&str, &str, String)> = vec![
        (
            "crates/domain/src/lib.rs",
            "domain-modules",
            format!("pub mod {s};\npub use {s}::{{{n}, {n}Repo}};"),
        ),
        (
            "crates/domain/src/repo.rs",
            "repos-fields",
            format!("pub {p}: Arc<dyn crate::{n}Repo>,"),
        ),
        (
            "crates/domain/src/repo.rs",
            "repos-init",
            format!("{p}: repo.clone(),"),
        ),
        (
            "crates/domain/src/repo.rs",
            "all-repos",
            format!("+ crate::{n}Repo"),
        ),
        (
            "crates/domain/src/repo.rs",
            "all-repos-impl",
            format!("+ crate::{n}Repo"),
        ),
        (
            "crates/migration/src/lib.rs",
            "migration-modules",
            format!("mod {migration};"),
        ),
        (
            "crates/migration/src/lib.rs",
            "migrations",
            format!("Box::new({migration}::Migration),"),
        ),
        (
            "crates/infra-memory/src/lib.rs",
            "memory-modules",
            format!("mod {s};"),
        ),
        (
            "crates/infra-memory/src/lib.rs",
            "memory-state",
            format!("{p}: BTreeMap<Uuid, domain::{n}>,"),
        ),
        (
            "crates/infra-sql/src/lib.rs",
            "sql-modules",
            format!("mod {s};"),
        ),
        (
            "crates/infra-mongo/src/lib.rs",
            "mongo-modules",
            format!("mod {s};"),
        ),
        (
            "crates/infra-mongo/src/lib.rs",
            "mongo-indexes",
            format!("self.{p}_indexes().await?;"),
        ),
        (
            "crates/application/src/lib.rs",
            "app-modules",
            format!("pub mod {p};"),
        ),
        (
            "crates/application/src/lib.rs",
            "app-exports",
            format!("pub use {p}::{{New{n}, {n}Patch, {n}Service}};"),
        ),
        (
            "crates/application/src/lib.rs",
            "services-fields",
            format!("pub {p}: {n}Service,"),
        ),
        (
            "crates/application/src/lib.rs",
            "services-init",
            format!("{p}: {n}Service::new(repos.clone()),"),
        ),
        (
            "crates/api/src/routes/mod.rs",
            "route-modules",
            format!("pub mod {p};"),
        ),
        (
            "crates/api/src/routes/mod.rs",
            "route-merge",
            format!(".merge({p}::router())"),
        ),
        (
            "crates/api/tests/it/main.rs",
            "test-modules",
            format!("mod {p};"),
        ),
    ];
    let mut patched: Vec<(PathBuf, String)> = vec![];
    for (file, marker, line) in edits {
        let path = root.join(file);
        let current = match patched.iter().position(|(p, _)| *p == path) {
            Some(i) => patched.remove(i).1,
            None => fs::read_to_string(&path).with_context(|| format!("reading {file}"))?,
        };
        let updated = insert_at_marker(&current, marker, &line)
            .with_context(|| format!("{file}: marker `// xtask:{marker}`"))?;
        patched.push((path, updated));
    }

    for (path, content) in patched.iter().chain(&files) {
        fs::write(path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    for (path, _) in &files {
        println!("  created  {}", rel(&root, path));
    }
    for (path, _) in &patched {
        println!("  updated  {}", rel(&root, path));
    }

    let fmt = Command::new(env!("CARGO"))
        .args(["fmt", "--all"])
        .current_dir(&root)
        .status();
    if !fmt.is_ok_and(|s| s.success()) {
        eprintln!("warning: `cargo fmt --all` failed; run it yourself");
    }

    println!(
        "\n{n} is ready at /api/v1/{}. Next:\n  \
         make snapshot   # accept the new endpoints in the OpenAPI snapshot\n  \
         make test       # or `make test-all` for every backend",
        res.path
    );
    Ok(())
}

fn workspace_root() -> Result<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    dir.parent()
        .map(Path::to_path_buf)
        .context("xtask must live in the workspace root")
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).display().to_string()
}

/// Inserts `text` just before `// xtask:<marker>`. A marker on its own line
/// gets `text` as new line(s) above it with the same indentation; a marker
/// that rustfmt moved to the end of a code line gets `text` inline before it
/// (e.g. `+ IdempotencyRepo // xtask:all-repos`).
fn insert_at_marker(src: &str, marker: &str, text: &str) -> Result<String> {
    let needle = format!("// xtask:{marker}");
    let mut hits = src.match_indices(&needle).filter(|(i, _)| {
        // Exact marker: not a prefix of a longer one (all-repos vs all-repos-impl).
        src[i + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| c == '\n' || c == '\r')
    });
    let (at, _) = hits.next().context("marker not found")?;
    ensure!(hits.next().is_none(), "marker found more than once");

    let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    let before = &src[line_start..at];
    let mut out = String::with_capacity(src.len() + text.len() + 16);
    if before.trim().is_empty() {
        out.push_str(&src[..line_start]);
        for l in text.lines() {
            out.push_str(before);
            out.push_str(l);
            out.push('\n');
        }
        out.push_str(&src[line_start..]);
    } else {
        let code_end = line_start + before.trim_end().len();
        out.push_str(&src[..code_end]);
        out.push(' ');
        out.push_str(text);
        out.push_str(&src[code_end..]);
    }
    Ok(out)
}

// ------------------------------------------------------------------ templates

fn domain(r: &Resource) -> String {
    let fields = r.each(|f| format!("    pub {}: {},\n", f.name, f.rust()));
    r.fill(&format!(
        r#"//! {{{{Name}}}}: generated by `cargo xtask make-resource`. Owned by a user.

use async_trait::async_trait;
use chrono::{{DateTime, Utc}};
use uuid::Uuid;

use crate::{{Page, PageRequest, repo::RepoResult}};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct {{{{Name}}}} {{
    pub id: Uuid,
    pub owner_id: Uuid,
{fields}    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}}

#[async_trait]
pub trait {{{{Name}}}}Repo: Send + Sync {{
    async fn create(&self, item: &{{{{Name}}}}) -> RepoResult<()>;
    async fn find(&self, id: Uuid) -> RepoResult<Option<{{{{Name}}}}>>;
    async fn list(&self, owner_id: Uuid, page: &PageRequest) -> RepoResult<Page<{{{{Name}}}}>>;
    /// Overwrites the stored row. Fails with `RepoError::NotFound`.
    async fn update(&self, item: &{{{{Name}}}}) -> RepoResult<()>;
    /// Returns `false` when there was nothing to delete.
    async fn delete(&self, id: Uuid) -> RepoResult<bool>;
}}
"#
    ))
}

fn migration_file(r: &Resource) -> String {
    let cols = r.each(|f| {
        let c = format!("{{{{Plural}}}}::{}", f.pascal());
        let null = if f.optional { "_null" } else { "" };
        let def = match f.ty {
            Ty::String => format!("string_len{null}({c}, 255)"),
            Ty::Text => format!("text{null}({c})"),
            Ty::Int => format!("big_integer{null}({c})"),
            Ty::Bool => format!("boolean{null}({c})"),
            Ty::DateTime => format!("timestamp(manager, {c}, {})", f.optional),
        };
        format!("                    .col({def})\n")
    });
    let idents = r.each(|f| format!("    {},\n", f.pascal()));
    r.fill(&format!(
        r#"//! Creates `{{{{plural}}}}` (generated by `cargo xtask make-resource`).

use sea_orm_migration::{{prelude::*, schema::*}};

use crate::{{common::timestamp, m20261201_000001_create_users::Users}};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {{
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {{
        manager
            .create_table(
                Table::create()
                    .table({{{{Plural}}}}::Table)
                    .if_not_exists()
                    .col(uuid({{{{Plural}}}}::Id).primary_key())
                    .col(uuid({{{{Plural}}}}::OwnerId))
{cols}                    .col(timestamp(manager, {{{{Plural}}}}::CreatedAt, false))
                    .col(timestamp(manager, {{{{Plural}}}}::UpdatedAt, false))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_{{{{plural}}}}_owner")
                            .from({{{{Plural}}}}::Table, {{{{Plural}}}}::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_{{{{plural}}}}_owner_id")
                    .table({{{{Plural}}}}::Table)
                    .col({{{{Plural}}}}::OwnerId)
                    .col({{{{Plural}}}}::Id)
                    .to_owned(),
            )
            .await
    }}

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {{
        manager
            .drop_table(Table::drop().table({{{{Plural}}}}::Table).to_owned())
            .await
    }}
}}

#[derive(DeriveIden)]
enum {{{{Plural}}}} {{
    Table,
    Id,
    OwnerId,
{idents}    CreatedAt,
    UpdatedAt,
}}
"#
    ))
}

fn memory(r: &Resource) -> String {
    r.fill(
        r#"//! {{Name}} storage (generated by `cargo xtask make-resource`).

use async_trait::async_trait;
use domain::{Page, PageRequest, RepoError, {{Name}}, {{Name}}Repo, repo::RepoResult};
use uuid::Uuid;

use crate::{MemoryStore, paginate};

#[async_trait]
impl {{Name}}Repo for MemoryStore {
    async fn create(&self, item: &{{Name}}) -> RepoResult<()> {
        self.write().{{plural}}.insert(item.id, item.clone());
        Ok(())
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<{{Name}}>> {
        Ok(self.read().{{plural}}.get(&id).cloned())
    }

    async fn list(&self, owner_id: Uuid, page: &PageRequest) -> RepoResult<Page<{{Name}}>> {
        Ok(paginate(&self.read().{{plural}}, page, |i| i.owner_id == owner_id))
    }

    async fn update(&self, item: &{{Name}}) -> RepoResult<()> {
        let mut s = self.write();
        let slot = s.{{plural}}.get_mut(&item.id).ok_or(RepoError::NotFound)?;
        *slot = item.clone();
        Ok(())
    }

    async fn delete(&self, id: Uuid) -> RepoResult<bool> {
        Ok(self.write().{{plural}}.remove(&id).is_some())
    }
}
"#,
    )
}

fn sql(r: &Resource) -> String {
    let model = r.each(|f| {
        let ty = match f.ty {
            Ty::DateTime => opt("DateTimeUtc", f.optional),
            _ => f.rust(),
        };
        let attr = match (f.ty, f.optional) {
            (Ty::Text, false) => "        #[sea_orm(column_type = \"Text\")]\n",
            (Ty::Text, true) => "        #[sea_orm(column_type = \"Text\", nullable)]\n",
            _ => "",
        };
        format!("{attr}        pub {}: {ty},\n", f.name)
    });
    let to_domain = r.each(|f| format!("            {0}: m.{0},\n", f.name));
    let to_active = r.each(|f| {
        let v = if matches!(f.ty, Ty::String | Ty::Text) {
            format!("i.{}.clone()", f.name)
        } else {
            format!("i.{}", f.name)
        };
        format!("        {}: Set({v}),\n", f.name)
    });
    r.fill(&format!(
        r#"//! {{{{Name}}}} storage (generated by `cargo xtask make-resource`).

use async_trait::async_trait;
use domain::{{Page, PageRequest, RepoError, {{{{Name}}}}, {{{{Name}}}}Repo, repo::RepoResult}};
use sea_orm::{{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect}};
use uuid::Uuid;

use crate::{{SqlStore, map_err, repos::keyset}};

pub mod entity {{
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "{{{{plural}}}}")]
    pub struct Model {{
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        pub owner_id: Uuid,
{model}        pub created_at: DateTimeUtc,
        pub updated_at: DateTimeUtc,
    }}

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {{}}

    impl ActiveModelBehavior for ActiveModel {{}}
}}

use entity::{{Column, Entity}};

impl From<entity::Model> for {{{{Name}}}} {{
    fn from(m: entity::Model) -> Self {{
        Self {{
            id: m.id,
            owner_id: m.owner_id,
{to_domain}            created_at: m.created_at,
            updated_at: m.updated_at,
        }}
    }}
}}

fn active(i: &{{{{Name}}}}) -> entity::ActiveModel {{
    entity::ActiveModel {{
        id: Set(i.id),
        owner_id: Set(i.owner_id),
{to_active}        created_at: Set(i.created_at),
        updated_at: Set(i.updated_at),
    }}
}}

#[async_trait]
impl {{{{Name}}}}Repo for SqlStore {{
    async fn create(&self, item: &{{{{Name}}}}) -> RepoResult<()> {{
        Entity::insert(active(item))
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }}

    async fn find(&self, id: Uuid) -> RepoResult<Option<{{{{Name}}}}>> {{
        Ok(Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(Into::into))
    }}

    async fn list(&self, owner_id: Uuid, page: &PageRequest) -> RepoResult<Page<{{{{Name}}}}>> {{
        let (cond, order) = keyset(Column::Id, page);
        let rows: Vec<{{{{Name}}}}> = Entity::find()
            .filter(Column::OwnerId.eq(owner_id))
            .filter(cond)
            .order_by(Column::Id, order)
            .limit(page.fetch_limit())
            .all(&self.db)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(Into::into)
            .collect();
        Ok(Page::from_overfetch(rows, page, |i: &{{{{Name}}}}| i.id))
    }}

    async fn update(&self, item: &{{{{Name}}}}) -> RepoResult<()> {{
        let res = Entity::update_many()
            .set(active(item))
            .filter(Column::Id.eq(item.id))
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        // MySQL reports 0 affected rows when nothing changed, so check.
        if res.rows_affected == 0 && {{{{Name}}}}Repo::find(self, item.id).await?.is_none() {{
            return Err(RepoError::NotFound);
        }}
        Ok(())
    }}

    async fn delete(&self, id: Uuid) -> RepoResult<bool> {{
        Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map(|r| r.rows_affected > 0)
            .map_err(map_err)
    }}
}}
"#
    ))
}

fn mongo(r: &Resource) -> String {
    let doc_fields = r.each(|f| {
        let ty = match f.ty {
            Ty::DateTime => opt("bson::DateTime", f.optional),
            _ => f.rust(),
        };
        let default = if f.optional {
            "    #[serde(default)]\n"
        } else {
            ""
        };
        format!("{default}    {}: {ty},\n", f.name)
    });
    let to_doc = r.each(|f| {
        let v = match (f.ty, f.optional) {
            (Ty::DateTime, false) => format!("bdt(i.{})", f.name),
            (Ty::DateTime, true) => format!("i.{}.map(bdt)", f.name),
            (Ty::String | Ty::Text, _) => format!("i.{}.clone()", f.name),
            _ => format!("i.{}", f.name),
        };
        format!("            {}: {v},\n", f.name)
    });
    let to_domain = r.each(|f| {
        let v = match (f.ty, f.optional) {
            (Ty::DateTime, false) => format!("dt(d.{})", f.name),
            (Ty::DateTime, true) => format!("d.{}.map(dt)", f.name),
            _ => format!("d.{}", f.name),
        };
        format!("            {}: {v},\n", f.name)
    });
    r.fill(&format!(
        r#"//! {{{{Name}}}} storage (generated by `cargo xtask make-resource`).

use async_trait::async_trait;
use domain::{{Page, PageRequest, RepoError, {{{{Name}}}}, {{{{Name}}}}Repo, repo::RepoResult}};
use mongodb::{{
    Collection, IndexModel,
    bson::{{self, doc}},
}};
use serde::{{Deserialize, Serialize}};
use uuid::Uuid;

use crate::{{
    MongoStore,
    docs::{{bdt, buuid, dt, uuid}},
    find_page, map_err,
}};

#[derive(Debug, Serialize, Deserialize)]
struct {{{{Name}}}}Doc {{
    #[serde(rename = "_id")]
    id: bson::Uuid,
    owner_id: bson::Uuid,
{doc_fields}    created_at: bson::DateTime,
    updated_at: bson::DateTime,
}}

impl From<&{{{{Name}}}}> for {{{{Name}}}}Doc {{
    fn from(i: &{{{{Name}}}}) -> Self {{
        Self {{
            id: buuid(i.id),
            owner_id: buuid(i.owner_id),
{to_doc}            created_at: bdt(i.created_at),
            updated_at: bdt(i.updated_at),
        }}
    }}
}}

impl TryFrom<{{{{Name}}}}Doc> for {{{{Name}}}} {{
    type Error = RepoError;

    fn try_from(d: {{{{Name}}}}Doc) -> Result<Self, Self::Error> {{
        Ok(Self {{
            id: uuid(d.id),
            owner_id: uuid(d.owner_id),
{to_domain}            created_at: dt(d.created_at),
            updated_at: dt(d.updated_at),
        }})
    }}
}}

impl MongoStore {{
    fn {{{{plural}}}}(&self) -> Collection<{{{{Name}}}}Doc> {{
        self.db.collection("{{{{plural}}}}")
    }}

    pub(crate) async fn {{{{plural}}}}_indexes(&self) -> RepoResult<()> {{
        self.{{{{plural}}}}()
            .create_index(IndexModel::builder().keys(doc! {{ "owner_id": 1, "_id": 1 }}).build())
            .await
            .map(|_| ())
            .map_err(map_err)
    }}
}}

#[async_trait]
impl {{{{Name}}}}Repo for MongoStore {{
    async fn create(&self, item: &{{{{Name}}}}) -> RepoResult<()> {{
        self.{{{{plural}}}}()
            .insert_one({{{{Name}}}}Doc::from(item))
            .await
            .map(|_| ())
            .map_err(map_err)
    }}

    async fn find(&self, id: Uuid) -> RepoResult<Option<{{{{Name}}}}>> {{
        self.{{{{plural}}}}()
            .find_one(doc! {{ "_id": buuid(id) }})
            .await
            .map_err(map_err)?
            .map({{{{Name}}}}::try_from)
            .transpose()
    }}

    async fn list(&self, owner_id: Uuid, page: &PageRequest) -> RepoResult<Page<{{{{Name}}}}>> {{
        find_page(
            &self.{{{{plural}}}}(),
            doc! {{ "owner_id": buuid(owner_id) }},
            page,
            |i: &{{{{Name}}}}| i.id,
        )
        .await
    }}

    async fn update(&self, item: &{{{{Name}}}}) -> RepoResult<()> {{
        let res = self
            .{{{{plural}}}}()
            .replace_one(doc! {{ "_id": buuid(item.id) }}, {{{{Name}}}}Doc::from(item))
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {{
            return Err(RepoError::NotFound);
        }}
        Ok(())
    }}

    async fn delete(&self, id: Uuid) -> RepoResult<bool> {{
        self.{{{{plural}}}}()
            .delete_one(doc! {{ "_id": buuid(id) }})
            .await
            .map(|r| r.deleted_count > 0)
            .map_err(map_err)
    }}
}}
"#
    ))
}

fn service(r: &Resource) -> String {
    let new_fields = r.each(|f| format!("    pub {}: {},\n", f.name, f.rust()));
    let patch_fields = r.each(|f| {
        format!(
            "    pub {}: Option<{}>,\n",
            f.name,
            if f.optional {
                f.rust()
            } else {
                f.base().to_owned()
            }
        )
    });
    let create = r.each(|f| {
        let n = &f.name;
        let v = match (f.is_text(), f.optional) {
            (true, false) => format!("required_text(\"{n}\", &input.{n}, {})?", f.max_len()),
            (true, true) => format!(
                "optional_text(\"{n}\", input.{n}.as_deref(), {})?",
                f.max_len()
            ),
            _ => format!("input.{n}"),
        };
        format!("            {n}: {v},\n")
    });
    let apply = r.each(|f| {
        let n = &f.name;
        let v = match (f.is_text(), f.optional) {
            (true, false) => format!("required_text(\"{n}\", &v, {})?", f.max_len()),
            (true, true) => format!("optional_text(\"{n}\", v.as_deref(), {})?", f.max_len()),
            _ => "v".to_owned(),
        };
        format!("        if let Some(v) = patch.{n} {{\n            item.{n} = {v};\n        }}\n")
    });
    let mut helpers = vec![];
    if r.any(|f| f.is_text() && f.optional) {
        helpers.push("optional_text");
    }
    if r.any(|f| f.is_text() && !f.optional) {
        helpers.push("required_text");
    }
    let helpers: String = helpers.iter().map(|h| format!(", {h}")).collect();
    let chrono = if r.any(|f| f.ty == Ty::DateTime) {
        "use chrono::{DateTime, Utc};\n"
    } else {
        ""
    };
    r.fill(&format!(
        r#"//! {{{{Name}}}} use cases (generated by `cargo xtask make-resource`).
//! Users see and change only their own {{{{plural}}}}; admins see all.

{chrono}use domain::{{Page, PageRequest, Repos, {{{{Name}}}}, new_id, time}};
use uuid::Uuid;

use crate::{{Actor, ServiceError, ServiceResult{helpers}}};

#[derive(Debug, Clone)]
pub struct New{{{{Name}}}} {{
{new_fields}}}

/// Partial update: `None` keeps a field. For optional fields `Some(None)`
/// clears it.
#[derive(Debug, Clone, Default)]
pub struct {{{{Name}}}}Patch {{
{patch_fields}}}

#[derive(Clone)]
pub struct {{{{Name}}}}Service {{
    repos: Repos,
}}

impl {{{{Name}}}}Service {{
    pub fn new(repos: Repos) -> Self {{
        Self {{ repos }}
    }}

    pub async fn create(&self, actor: &Actor, input: New{{{{Name}}}}) -> ServiceResult<{{{{Name}}}}> {{
        let now = time::now();
        let item = {{{{Name}}}} {{
            id: new_id(),
            owner_id: actor.id,
{create}            created_at: now,
            updated_at: now,
        }};
        self.repos.{{{{plural}}}}.create(&item).await?;
        Ok(item)
    }}

    /// The caller's own {{{{plural}}}}.
    pub async fn list(&self, actor: &Actor, page: &PageRequest) -> ServiceResult<Page<{{{{Name}}}}>> {{
        Ok(self.repos.{{{{plural}}}}.list(actor.id, page).await?)
    }}

    /// Other users' {{{{plural}}}} are reported as missing.
    pub async fn get(&self, actor: &Actor, id: Uuid) -> ServiceResult<{{{{Name}}}}> {{
        self.repos
            .{{{{plural}}}}
            .find(id)
            .await?
            .filter(|i| actor.can_access(i.owner_id))
            .ok_or(ServiceError::NotFound("{{{{snake}}}}"))
    }}

    pub async fn update(
        &self,
        actor: &Actor,
        id: Uuid,
        patch: {{{{Name}}}}Patch,
    ) -> ServiceResult<{{{{Name}}}}> {{
        let mut item = self.get(actor, id).await?;
{apply}        item.updated_at = time::now();
        self.repos.{{{{plural}}}}.update(&item).await?;
        Ok(item)
    }}

    pub async fn delete(&self, actor: &Actor, id: Uuid) -> ServiceResult<()> {{
        let item = self.get(actor, id).await?;
        self.repos.{{{{plural}}}}.delete(item.id).await?;
        Ok(())
    }}
}}
"#
    ))
}

fn routes(r: &Resource) -> String {
    let schema_ty = |f: &Field| match f.ty {
        Ty::DateTime => "String, format = DateTime",
        Ty::Int => "i64",
        Ty::Bool => "bool",
        Ty::String | Ty::Text => "String",
    };
    let response = r.each(|f| format!("    pub {}: {},\n", f.name, f.rust()));
    let from = r.each(|f| format!("            {0}: i.{0},\n", f.name));
    let create_req = r.each(|f| {
        let v = match (f.is_text(), f.optional) {
            (true, false) => format!("    #[validate(length(min = 1, max = {}))]\n", f.max_len()),
            (true, true) => format!("    #[validate(length(max = {}))]\n", f.max_len()),
            _ => String::new(),
        };
        format!("{v}    pub {}: {},\n", f.name, f.rust())
    });
    let update_req = r.each(|f| {
        if f.optional {
            let st = schema_ty(f);
            let (vt, extra) = st.split_once(", ").map_or((st, ""), |(a, b)| (a, b));
            let extra = if extra.is_empty() {
                String::new()
            } else {
                format!(", {extra}")
            };
            format!(
                "    #[serde(default, deserialize_with = \"nullable\")]\n    \
                 #[schema(value_type = Option<{vt}>, nullable{extra})]\n    \
                 pub {}: Option<{}>,\n",
                f.name,
                f.rust()
            )
        } else {
            let v = if f.is_text() {
                format!("    #[validate(length(min = 1, max = {}))]\n", f.max_len())
            } else {
                String::new()
            };
            format!("{v}    pub {}: Option<{}>,\n", f.name, f.base())
        }
    });
    let to_input = r.each(|f| format!("        {0}: req.{0},\n", f.name));
    let nullable = if r.any(|f| f.optional) {
        "nullable, "
    } else {
        ""
    };
    r.fill(&format!(
        r#"//! `/{{{{path}}}}` (generated by `cargo xtask make-resource`).

use application::{{New{{{{Name}}}}, {{{{Name}}}}Patch}};
use axum::{{
    Json,
    extract::{{Path, State}},
    http::StatusCode,
}};
use chrono::{{DateTime, Utc}};
use domain::{{{{Name}}}};
use serde::{{Deserialize, Serialize}};
use utoipa::ToSchema;
use utoipa_axum::{{router::OpenApiRouter, routes}};
use uuid::Uuid;
use validator::Validate;

use crate::{{
    dto::{{{nullable}PageQuery, PageResponse}},
    error::{{ApiResult, ProblemDetails}},
    extract::{{AuthUser, ValidJson, ValidQuery}},
    routes::PROBLEM,
    state::AppState,
}};

#[derive(Debug, Serialize, ToSchema)]
pub struct {{{{Name}}}}Response {{
    pub id: Uuid,
    pub owner_id: Uuid,
{response}    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}}

impl From<{{{{Name}}}}> for {{{{Name}}}}Response {{
    fn from(i: {{{{Name}}}}) -> Self {{
        Self {{
            id: i.id,
            owner_id: i.owner_id,
{from}            created_at: i.created_at,
            updated_at: i.updated_at,
        }}
    }}
}}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct Create{{{{Name}}}}Request {{
{create_req}}}

/// Partial update. Omit a field to keep it; send `null` to clear an optional
/// one.
#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct Update{{{{Name}}}}Request {{
{update_req}}}

pub fn router() -> OpenApiRouter<AppState> {{
    OpenApiRouter::new()
        .routes(routes!(list_{{{{plural}}}}, create_{{{{snake}}}}))
        .routes(routes!(get_{{{{snake}}}}, update_{{{{snake}}}}, delete_{{{{snake}}}}))
}}

/// List the caller's {{{{plural}}}}.
#[utoipa::path(
    get,
    path = "/{{{{path}}}}",
    tag = "{{{{Title}}}}",
    params(PageQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "A page of {{{{plural}}}}", body = PageResponse<{{{{Name}}}}Response>),
        (status = 400, description = "Invalid cursor", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid query parameter", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn list_{{{{plural}}}}(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidQuery(query): ValidQuery<PageQuery>,
) -> ApiResult<Json<PageResponse<{{{{Name}}}}Response>>> {{
    let page = state
        .services
        .{{{{plural}}}}
        .list(&auth.actor, &query.page_request()?)
        .await?;
    Ok(Json(PageResponse::from_page(page, {{{{Name}}}}Response::from)))
}}

/// Create a {{{{snake}}}} owned by the caller.
#[utoipa::path(
    post,
    path = "/{{{{path}}}}",
    tag = "{{{{Title}}}}",
    request_body = Create{{{{Name}}}}Request,
    security(("bearer_auth" = [])),
    responses(
        (status = 201, description = "Created", body = {{{{Name}}}}Response),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn create_{{{{snake}}}}(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidJson(req): ValidJson<Create{{{{Name}}}}Request>,
) -> ApiResult<(StatusCode, Json<{{{{Name}}}}Response>)> {{
    let input = New{{{{Name}}}} {{
{to_input}    }};
    let item = state.services.{{{{plural}}}}.create(&auth.actor, input).await?;
    Ok((StatusCode::CREATED, Json(item.into())))
}}

/// Get a {{{{snake}}}}. Owners and admins only; others get `404`.
#[utoipa::path(
    get,
    path = "/{{{{path}}}}/{{id}}",
    tag = "{{{{Title}}}}",
    params(("id" = Uuid, Path, description = "{{{{Name}}}} id")),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Found", body = {{{{Name}}}}Response),
        (status = 404, description = "Not found", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn get_{{{{snake}}}}(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<{{{{Name}}}}Response>> {{
    let item = state.services.{{{{plural}}}}.get(&auth.actor, id).await?;
    Ok(Json(item.into()))
}}

/// Partially update a {{{{snake}}}}.
#[utoipa::path(
    patch,
    path = "/{{{{path}}}}/{{id}}",
    tag = "{{{{Title}}}}",
    params(("id" = Uuid, Path, description = "{{{{Name}}}} id")),
    request_body = Update{{{{Name}}}}Request,
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Updated", body = {{{{Name}}}}Response),
        (status = 404, description = "Not found", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn update_{{{{snake}}}}(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    ValidJson(req): ValidJson<Update{{{{Name}}}}Request>,
) -> ApiResult<Json<{{{{Name}}}}Response>> {{
    let patch = {{{{Name}}}}Patch {{
{to_input}    }};
    let item = state
        .services
        .{{{{plural}}}}
        .update(&auth.actor, id, patch)
        .await?;
    Ok(Json(item.into()))
}}

/// Delete a {{{{snake}}}}.
#[utoipa::path(
    delete,
    path = "/{{{{path}}}}/{{id}}",
    tag = "{{{{Title}}}}",
    params(("id" = Uuid, Path, description = "{{{{Name}}}} id")),
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "Not found", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn delete_{{{{snake}}}}(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {{
    state.services.{{{{plural}}}}.delete(&auth.actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}}
"#
    ))
}

fn e2e(r: &Resource) -> String {
    let sample = |f: &Field, alt: bool| -> String {
        match (f.ty, alt) {
            (Ty::String, false) => "\"sample\"".into(),
            (Ty::String, true) => "\"changed\"".into(),
            (Ty::Text, false) => "\"Lorem ipsum.\"".into(),
            (Ty::Text, true) => "\"Dolor sit amet.\"".into(),
            (Ty::Int, false) => "42".into(),
            (Ty::Int, true) => "7".into(),
            (Ty::Bool, false) => "true".into(),
            (Ty::Bool, true) => "false".into(),
            (Ty::DateTime, false) => "\"2030-01-01T00:00:00Z\"".into(),
            (Ty::DateTime, true) => "\"2031-06-15T12:30:00Z\"".into(),
        }
    };
    let mut body = String::new();
    for f in &r.fields {
        let _ = write!(body, "\"{}\": {}, ", f.name, sample(f, false));
    }
    let first = &r.fields[0];
    let (fname, falt) = (&first.name, sample(first, true));
    r.fill(&format!(
        r#"//! Generated by `cargo xtask make-resource`. Extend with your own cases.

use reqwest::StatusCode;
use serde_json::json;

use crate::common::spawn;

#[tokio::test]
async fn {{{{plural}}}}_crud_is_owner_scoped() {{
    let app = spawn().await;
    let me = app.user().await;
    let other = app.user().await;

    let (status, created) = app
        .post("/api/v1/{{{{path}}}}", &me.token, json!({{ {body} }}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{{created}}");
    let path = format!("/api/v1/{{{{path}}}}/{{}}", created["id"].as_str().unwrap());

    assert_eq!(app.get(&path, &me.token).await.0, StatusCode::OK);
    assert_eq!(app.get(&path, &other.token).await.0, StatusCode::NOT_FOUND);
    let (_, list) = app.get("/api/v1/{{{{path}}}}", &me.token).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let (_, list) = app.get("/api/v1/{{{{path}}}}", &other.token).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    let (status, updated) = app
        .patch(&path, &me.token, json!({{ "{fname}": {falt} }}))
        .await;
    assert_eq!(status, StatusCode::OK, "{{updated}}");
    assert_eq!(updated["{fname}"], json!({falt}));
    assert_eq!(app.patch(&path, &other.token, json!({{}})).await.0, StatusCode::NOT_FOUND);

    assert_eq!(app.delete(&path, &other.token).await.0, StatusCode::NOT_FOUND);
    assert_eq!(app.delete(&path, &me.token).await.0, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&path, &me.token).await.0, StatusCode::NOT_FOUND);
}}
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(pascal("blog_post"), "BlogPost");
        assert_eq!(pluralize("category"), "categories");
        assert_eq!(pluralize("day"), "days");
        assert_eq!(pluralize("box"), "boxes");
        assert_eq!(pluralize("note"), "notes");
        assert!(check_ident("Note", "x").is_err());
        assert!(check_ident("type", "x").is_err());
        assert!(Field::parse("owner_id:string").is_err());
        assert!(Field::parse("title:float").is_err());
    }

    #[test]
    fn markers_on_their_own_line_and_inline() {
        let src = "fn x() {\n    a,\n    // xtask:fields\n}\n";
        assert_eq!(
            insert_at_marker(src, "fields", "b,").unwrap(),
            "fn x() {\n    a,\n    b,\n    // xtask:fields\n}\n"
        );
        let src = "T: A\n    + B // xtask:all-repos\n    + C // xtask:all-repos-impl\n";
        assert_eq!(
            insert_at_marker(src, "all-repos", "+ D").unwrap(),
            "T: A\n    + B + D // xtask:all-repos\n    + C // xtask:all-repos-impl\n"
        );
        assert!(insert_at_marker(src, "missing", "x").is_err());
    }
}
