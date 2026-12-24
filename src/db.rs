//! Database backend selection: SQLite (default) or PostgreSQL,
//! chosen by `DATABASE_URL`, plus `BASECAMP_DB_SCHEMA` for a
//! dedicated schema inside a shared Postgres database.
//!
//! Mirrors Janus's `core::connect_url` (Phase 1.5): one pool type
//! for both backends via sqlx's `Any` driver, queries written once
//! in the portable subset both engines accept: `$n` placeholders
//! (SQLite tolerates them, Postgres requires them), BIGINT/INTEGER
//! and DOUBLE PRECISION/REAL columns, unix-second timestamps,
//! `RETURNING id`, `ON CONFLICT DO UPDATE`. The subset includes
//! *type mapping*: the Any driver only decodes a small set of
//! Postgres types (text/varchar, int2/4/8, bool, float, bytea),
//! so catalog `name` columns must be cast `::text` and booleans
//! `::int` in SQL (see pg_schema_state / PATTERNS.md).
//!
//! Migrations live in two dialect directories with identical
//! versions: `migrations/sqlite/` (the original files, untouched —
//! checksums unchanged, existing databases keep working) and
//! `migrations/postgres/` (identity PKs, BIGINT, DOUBLE PRECISION;
//! REAL would be float4, and the Any driver decodes f64, not f32).
//! Keep them in lockstep: every schema change lands in both,
//! same version.

use anyhow::{Context, Result};

/// One pool type for both backends. `sqlite://…` is the starting
/// point (compose default, dev/test); `postgres://…` points at an
/// operator-provided Postgres. The Settings backend wizard
/// (src/backend.rs) migrates between them.
pub type Pool = sqlx::AnyPool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

impl Backend {
    pub fn as_str(&self) -> &'static str {
        match self {
            Backend::Sqlite => "sqlite",
            Backend::Postgres => "postgres",
        }
    }

    pub fn from_url(url: &str) -> Backend {
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            Backend::Postgres
        } else {
            Backend::Sqlite
        }
    }
}

/// The configured database: URL + optional Postgres schema.
/// Credentials live here (from the environment) and in the wizard
/// request only — never in code, never logged.
// No Debug derive on purpose: the URL carries a password, and a
// stray `{:?}` in a log line must not be able to print it.
#[derive(Clone)]
pub struct DbConfig {
    pub database_url: String,
    /// Postgres schema Basecamp lives in (BASECAMP_DB_SCHEMA),
    /// for a shared database (e.g. `app_dev` with a dedicated
    /// `basecamp` schema). Empty = `public`, pinned as
    /// search_path (never Postgres's `"$user",public` default). Ignored for SQLite, which has no
    /// schemas. Named after JANUS_DB_SCHEMA so the fleet reads
    /// the same way in every .env.
    pub db_schema: String,
}

impl DbConfig {
    pub fn from_env() -> Self {
        Self {
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "sqlite://basecamp.db?mode=rwc".to_string()),
            db_schema: std::env::var("BASECAMP_DB_SCHEMA")
                .unwrap_or_default()
                .trim()
                .to_string(),
        }
    }

    pub fn backend(&self) -> Backend {
        Backend::from_url(&self.database_url)
    }
}

/// Strict Postgres identifier whitelist for schema names. The name
/// ends up in `SET search_path` / `CREATE SCHEMA` / qualified table
/// names where bind parameters cannot go, so it is validated, never
/// merely escaped: letters/digits/underscore, not starting with a
/// digit, no reserved `pg_` prefix, within Postgres's 63-byte limit.
pub fn valid_schema_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && !name.to_ascii_lowercase().starts_with("pg_")
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What Postgres reports about the target schema, if it exists.
/// `usage`/`create` are for the connecting role (`current_user`);
/// a schema owner implicitly holds both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PgSchemaState {
    pub current_user: String,
    pub owner: String,
    pub usage: bool,
    pub create: bool,
}

/// Decision for a Postgres schema Basecamp wants to live in.
///
/// This exists because `CREATE SCHEMA IF NOT EXISTS` is a trap:
/// Postgres checks the CREATE privilege on the *database* before
/// the existence check, so a schema an admin pre-created and gave
/// to the app user (the least-privilege shape: app user has
/// CONNECT on the database, owns its schema, no database CREATE —
/// Travis's `app_dev`, one schema per app) still fails with
/// "permission denied for database". Existence must be checked
/// first, and creation attempted only when genuinely missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PgSchemaAction {
    /// Schema is missing: try to create it (needs CREATE on the
    /// database; failure is reported with the pre-create remedy).
    Create,
    /// Schema exists and the connecting role can use it: do not
    /// issue CREATE SCHEMA at all.
    UseExisting,
    /// Schema exists but the connecting role cannot use it.
    Denied,
}

pub(crate) fn pg_schema_action(state: Option<&PgSchemaState>) -> PgSchemaAction {
    match state {
        None => PgSchemaAction::Create,
        Some(s) if s.usage && s.create => PgSchemaAction::UseExisting,
        Some(_) => PgSchemaAction::Denied,
    }
}

/// Look up a schema in `pg_namespace`. Returns the connecting
/// role and owner even when privileges are lacking, so error
/// messages can name the exact remedy. `pg_namespace` is readable
/// by every role, so this probe needs no special privilege.
///
/// The casts are load-bearing, not cosmetic: this runs through
/// sqlx's Any driver, whose Postgres type mapping only covers a
/// small portable subset (text/varchar, int2/4/8, bool, float,
/// bytea...). `current_user` and `pg_get_userbyid` return the
/// catalog `name` type, which Any cannot decode into String —
/// Janus's first real-Postgres migrate died exactly there
/// ("Any driver does not support the Postgres type
/// PgTypeInfo(Name)"). Catalog queries must cast `name` columns
/// to ::text and booleans to ::int at the SQL level.
pub(crate) async fn pg_schema_state<'e, E>(
    executor: E,
    schema: &str,
) -> Result<Option<PgSchemaState>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Any>,
{
    let row: Option<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT current_user::text, pg_get_userbyid(nspowner)::text, \
                has_schema_privilege(current_user, oid, 'USAGE')::int, \
                has_schema_privilege(current_user, oid, 'CREATE')::int \
         FROM pg_namespace WHERE nspname::text = $1",
    )
    .bind(schema)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|(current_user, owner, usage, create)| PgSchemaState {
        current_user,
        owner,
        usage: usage != 0,
        create: create != 0,
    }))
}


/// Can the connecting role create a schema in the current
/// database? The wizard's test-connect probe uses this to say
/// definitively whether a missing schema will be created by
/// Migrate or must be pre-created by an admin — instead of
/// letting the operator discover it mid-migration. `::int` cast
/// for the Any driver, as in pg_schema_state.
pub(crate) async fn pg_can_create_schema<'e, E>(executor: E) -> Result<bool, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Any>,
{
    let n: i64 = sqlx::query_scalar(
        "SELECT has_database_privilege(current_user, current_database(), 'CREATE')::int",
    )
    .fetch_one(executor)
    .await?;
    Ok(n != 0)
}

/// Actionable message when the schema exists but the connecting
/// role cannot use it.
pub(crate) fn pg_schema_denied_message(schema: &str, database: &str, state: &PgSchemaState) -> String {
    format!(
        "schema {schema} exists in database {database} but is owned by {} and user {} \
         lacks USAGE/CREATE on it — ask a Postgres admin to run \
         ALTER SCHEMA \"{schema}\" OWNER TO {}; (or GRANT USAGE, CREATE ON SCHEMA \"{schema}\" TO {};)",
        state.owner, state.current_user, state.current_user, state.current_user
    )
}

/// Actionable message when the schema is missing and creating it
/// was refused (no CREATE privilege on the database).
pub(crate) fn pg_schema_create_denied_message(schema: &str, database: &str, user: &str) -> String {
    format!(
        "schema {schema} does not exist in database {database} and user {user} lacks \
         CREATE privilege on the database — ask a Postgres admin to pre-create it with \
         CREATE SCHEMA \"{schema}\" AUTHORIZATION {user}; (least privilege: the app user \
         then needs CONNECT only, no CREATE on the database)"
    )
}

/// Connect to the configured backend, running migrations.
pub async fn connect(config: &DbConfig) -> Result<Pool> {
    connect_url(
        &config.database_url,
        config.backend(),
        true,
        std::time::Duration::from_secs(30),
        &config.db_schema,
    )
    .await
}

/// Connect to any Basecamp database URL (the configured backend,
/// or a migration target). `run_migrations` is false for
/// test-connect probes: probing must not write schema into
/// someone's database.
pub async fn connect_url(
    url: &str,
    backend: Backend,
    run_migrations: bool,
    acquire_timeout: std::time::Duration,
    db_schema: &str,
) -> Result<Pool> {
    // Fail loud on a bad schema name rather than silently landing
    // in public: the operator asked for a specific schema.
    if backend == Backend::Postgres && !db_schema.is_empty() {
        anyhow::ensure!(
            valid_schema_name(db_schema),
            "invalid BASECAMP_DB_SCHEMA {db_schema:?}: must be a plain identifier"
        );
    }
    // SQLite file may live outside the working directory; make
    // sure its parent exists for the plain-file form of the URL.
    if backend == Backend::Sqlite
        && let Some(path) = url
            .strip_prefix("sqlite://")
            .or_else(|| url.strip_prefix("sqlite:"))
            .and_then(|s| s.split('?').next())
        && let Some(parent) = std::path::Path::new(path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).ok();
    }
    // The Any driver dispatches on the URL scheme at runtime;
    // drivers must be registered once per process.
    sqlx::any::install_default_drivers();
    // search_path is per-connection in Postgres, so it is set in
    // after_connect: every pooled connection lands in the
    // Basecamp schema, and all the unqualified table names in
    // the codebase resolve there. The schema name passed
    // valid_schema_name above, so quoting it here cannot break
    // out of the statement.
    let schema = db_schema.to_string();
    // SQLite migrations run on a throwaway single-connection pool
    // with foreign_keys OFF, which is then closed; the real pool
    // is opened afterwards with foreign_keys ON from birth.
    // (Janus lesson: flipping the pragma on a live pool leaks
    // FK-OFF connections back into service; closing the migration
    // pool makes that impossible by construction. Basecamp has
    // no table-rebuild migration yet, but the shape is kept so
    // the first one doesn't have to rediscover it.)
    // In-memory SQLite is per-connection: the throwaway-pool
    // shape would migrate a database that then vanishes, so
    // :memory: migrates on the real pool below instead.
    let in_memory = url.contains(":memory:");
    if backend == Backend::Sqlite && run_migrations && !in_memory {
        let mig_pool = build_pool(url, backend, &schema, false, acquire_timeout, 1).await?;
        sqlx::query("PRAGMA journal_mode=WAL").execute(&mig_pool).await?;
        sqlx::migrate!("./migrations/sqlite")
            .run(&mig_pool)
            .await
            .context("running migrations")?;
        let violations: Vec<(String, i64, String, i64)> =
            sqlx::query_as("PRAGMA foreign_key_check").fetch_all(&mig_pool).await?;
        if !violations.is_empty() {
            anyhow::bail!("foreign key violations after migration: {violations:?}");
        }
        mig_pool.close().await;
    }
    let pool = build_pool(url, backend, &schema, true, acquire_timeout, 5).await?;
    if backend == Backend::Sqlite {
        sqlx::query("PRAGMA journal_mode=WAL").execute(&pool).await?;
        if run_migrations && in_memory {
            sqlx::migrate!("./migrations/sqlite")
                .run(&pool)
                .await
                .context("running migrations")?;
        }
    }
    if run_migrations && backend == Backend::Postgres && !db_schema.is_empty() {
        // Same existence-first rule as the migration wizard: a
        // pre-created schema owned by the app user must not need
        // CREATE on the database (CREATE SCHEMA IF NOT EXISTS
        // checks that privilege before existence). Create only
        // when genuinely missing; otherwise verify usability so
        // migrations cannot silently fall back to public via
        // search_path.
        match pg_schema_state(&pool, db_schema).await? {
            state if pg_schema_action(state.as_ref()) == PgSchemaAction::UseExisting => {}
            Some(state) => {
                anyhow::bail!(
                    "{}",
                    pg_schema_denied_message(db_schema, "the configured database", &state)
                );
            }
            None => {
                // Validated identifier above, so quoting is safe.
                if let Err(e) = sqlx::query(&format!("CREATE SCHEMA \"{db_schema}\""))
                    .execute(&pool)
                    .await
                {
                    let code = match &e {
                        sqlx::Error::Database(db) => {
                            db.code().map(|c| c.into_owned()).unwrap_or_default()
                        }
                        _ => String::new(),
                    };
                    if code == "42501" {
                        // Name the connecting role for the remedy.
                        // ::text: current_user is catalog `name`
                        // type, which the Any driver cannot decode.
                        let user: String = sqlx::query_scalar("SELECT current_user::text")
                            .fetch_one(&pool)
                            .await
                            .unwrap_or_else(|_| "the app user".to_string());
                        anyhow::bail!(
                            "{}",
                            pg_schema_create_denied_message(
                                db_schema,
                                "the configured database",
                                &user
                            )
                        );
                    } else if code != "42P06" {
                        // 42P06 duplicate_schema: created concurrently
                        // between probe and create.
                        return Err(e).context("creating Basecamp schema");
                    }
                }
            }
        }
    }
    if run_migrations && backend == Backend::Postgres {
        sqlx::migrate!("./migrations/postgres").run(&pool).await?;
    }
    Ok(pool)
}

/// Open a pool whose every connection gets the same session state
/// in after_connect: SQLite foreign_keys per `fk_on` (OFF only for
/// the throwaway migration pool), Postgres search_path pinned to
/// the Basecamp schema. The schema name passed valid_schema_name
/// in connect_url, so quoting it here cannot break out.
/// The `SET search_path` every Postgres connection gets.
///
/// Always pinned, blank schema included: Postgres's own default
/// (`"$user", public`) would land tables in a user-named schema
/// when one exists, while inspect/wipe look in `public` — the
/// wizard would report an empty target and migrate into a
/// schema nobody checks. No `, public` fallthrough either:
/// nothing here needs public-schema objects (no extensions;
/// `pg_catalog` is always searched implicitly), and a fallthrough
/// would let an unqualified name silently resolve to somebody
/// else's public table. The schema passed valid_schema_name in
/// connect_url (or is the literal `public`), so quoting is safe.
fn pg_search_path_statement(schema: &str) -> String {
    let effective = if schema.is_empty() { "public" } else { schema };
    format!("SET search_path TO \"{effective}\"")
}

async fn build_pool(
    url: &str,
    backend: Backend,
    schema: &str,
    fk_on: bool,
    acquire_timeout: std::time::Duration,
    max_connections: u32,
) -> Result<Pool> {
    let schema = schema.to_string();
    sqlx::any::AnyPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(acquire_timeout)
        .after_connect(move |conn, _meta| {
            let schema = schema.clone();
            Box::pin(async move {
                if backend == Backend::Sqlite {
                    let pragma = if fk_on {
                        "PRAGMA foreign_keys=ON"
                    } else {
                        "PRAGMA foreign_keys=OFF"
                    };
                    sqlx::query(pragma).execute(&mut *conn).await?;
                }
                if backend == Backend::Postgres {
                    sqlx::query(&pg_search_path_statement(&schema))
                        .execute(conn)
                        .await?;
                }
                Ok(())
            })
        })
        .connect(url)
        .await
        .context("connecting to database")
}

/// Test helper: fresh in-memory SQLite pool with migrations run,
/// the shape every module's tests used to hand-roll.
#[cfg(test)]
pub(crate) async fn test_pool() -> Pool {
    // Unique temp file per call: :memory: is per-connection, and
    // the pool may open several. Files land in the OS temp dir;
    // tests are short-lived and the OS reaps them.
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "basecamp-test-{}-{n}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    connect_url(
        &format!("sqlite://{}?mode=rwc", path.display()),
        Backend::Sqlite,
        true,
        std::time::Duration::from_secs(5),
        "",
    )
    .await
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_name_whitelist() {
        assert!(valid_schema_name("basecamp"));
        assert!(valid_schema_name("_basecamp2"));
        assert!(!valid_schema_name(""));
        assert!(!valid_schema_name("pg_basecamp"));
        assert!(!valid_schema_name("2basecamp"));
        assert!(!valid_schema_name("band-scope"));
        assert!(!valid_schema_name("basecamp\"; DROP TABLE profiles; --"));
        assert!(!valid_schema_name(&"a".repeat(64)));
    }

    #[test]
    fn schema_action_decision() {
        assert_eq!(pg_schema_action(None), PgSchemaAction::Create);
        let usable = PgSchemaState {
            current_user: "basecamp".into(),
            owner: "basecamp".into(),
            usage: true,
            create: true,
        };
        assert_eq!(pg_schema_action(Some(&usable)), PgSchemaAction::UseExisting);
        let denied = PgSchemaState { create: false, ..usable };
        assert_eq!(pg_schema_action(Some(&denied)), PgSchemaAction::Denied);
    }

    #[tokio::test]
    async fn sqlite_memory_connect_runs_migrations() {
        let pool = test_pool().await;
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skills")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
    #[test]
    fn search_path_always_pinned_no_public_fallthrough() {
        // Blank schema means public — pinned, so a user-named
        // schema can never capture the tables via "$user".
        assert_eq!(pg_search_path_statement(""), "SET search_path TO \"public\"");
        assert_eq!(
            pg_search_path_statement("basecamp"),
            "SET search_path TO \"basecamp\""
        );
    }

}
