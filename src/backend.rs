//! "Change backend" migration: move Basecamp's data from the
//! current database to a new one (SQLite <-> PostgreSQL), the
//! JamWiki/Gogs setup-wizard shape, mirrored from Janus Phase 1.5.
//!
//! The contract, same as Janus:
//!   * The app NEVER writes `.env`. In a Kubernetes/Helm deployment
//!     that file is a managed secret; the wizard tests, migrates,
//!     then tells the operator what to update (`DATABASE_URL`,
//!     plus `BASECAMP_DB_SCHEMA` when a schema is in play). They
//!     restart Basecamp pointing at the new backend. The old
//!     database is untouched and remains the fallback.
//!   * Target credentials exist only for the duration of one
//!     request: never stored, never logged. Failure diagnostics
//!     give the admin an actionable error *category* (unreachable,
//!     auth failed, no pg_hba entry, ...); the server log gets the
//!     sanitized underlying detail; neither ever contains the
//!     password or a credential-bearing URL.
//!   * Sessions and auth flows do NOT migrate. They are ephemeral
//!     by design — everyone logs in again on the new backend,
//!     which is also what you want after a backend move (and a
//!     copied session table would be a copied credential store).
//!     Everything durable does migrate, ids preserved: app users,
//!     profiles (including student PIN hashes, so PINs keep
//!     working), parent/teacher links, skills/words, attempts,
//!     mastery, sets, badges, goals, recommendations, rewards,
//!     redemptions, the coin ledger, module bests, plan days,
//!     notifications, and settings (including the item-signing
//!     secret).
//!   * Seed/overlay files are untouched: rows copy as-is (source,
//!     locked and tombstone flags included), `*-user.csv` overlays
//!     remain files in DATA_DIR, and Reload seed data keeps
//!     working after the switch exactly as before.
//!   * A non-empty target is refused unless the operator
//!     explicitly confirms a wipe (typed WIPE in the wizard,
//!     `--wipe` in the CLI). "Non-empty" means: any table
//!     Basecamp does not own, or any Basecamp table with rows.
//!     An already-migrated but empty Basecamp schema is fine
//!     (migrations are idempotent).
//!
//! Gating (Travis, 2026-12-19): the wizard lives on the Settings
//! page under `/api/settings/backend*`, which the auth middleware
//! already classifies Admin — standalone mode's implicit local
//! user can run it (single local user), Janus mode requires the
//! app admin role; anonymous/read/edit are denied by the same
//! middleware as every other Settings endpoint, CSRF included.
//! There is no password re-entry: Basecamp has no local password
//! to re-enter (identity is Janus's), so admin role + CSRF +
//! attempt rate limiting is the control.
//!
//! This module is shared by the Settings wizard (handlers below)
//! and the CLI twin (`basecamp migrate-db` / `basecamp test-db`
//! in main.rs), so the headless/Kubernetes-job path runs exactly
//! the same code.

use crate::auth::CurrentUser;
use crate::db::{Backend, DbConfig, Pool};
use anyhow::{Context, Result, bail};
use axum::{
    Json, Router,
    extract::{ConnectInfo, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// Tables copied, in foreign-key order (parents before children,
/// so FK constraints hold at every step). Column lists are
/// explicit — never `SELECT *` — so a schema change breaks this
/// loudly in review instead of silently copying the wrong shape.
/// When a migration adds a table/column, extend this list in the
/// same commit (the spec test below pins the exclusions).
struct TableSpec {
    name: &'static str,
    /// (column, kind). Every column is INTEGER/BIGINT,
    /// REAL/DOUBLE PRECISION or TEXT in both dialects; that
    /// portability is what makes this copy a simple value shuffle
    /// with no type translation.
    columns: &'static [(&'static str, Kind)],
    order_by: &'static str,
    /// Has an identity/serial `id` whose sequence needs resetting
    /// after inserting explicit ids (Postgres only).
    has_identity: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Int,
    Text,
    Real,
}

use Kind::{Int, Real, Text};

const TABLES: &[TableSpec] = &[
    // People first: app_users (Janus side table) and profiles
    // (local profile incl. student PIN hash — PINs keep working
    // after the move; only sessions are ephemeral). parent_links /
    // teacher_links carry the schema's only declared FKs, to
    // profiles(id), so profiles must land before them.
    TableSpec {
        name: "app_users",
        columns: &[
            ("sub", Text), ("username", Text), ("display_name", Text), ("picture", Text),
            ("colour", Text), ("roles_json", Text), ("first_seen_at", Int),
            ("last_login_at", Int), ("email", Text), ("email_verified", Int),
        ],
        order_by: "sub",
        has_identity: false,
    },
    TableSpec {
        name: "profiles",
        columns: &[
            ("id", Int), ("janus_sub", Text), ("display_name", Text), ("avatar", Text),
            ("kind", Text), ("pin_hash", Text), ("pin_failures", Int),
            ("pin_locked_until", Int), ("enabled", Int), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "parent_links",
        columns: &[
            ("parent_sub", Text), ("student_id", Int),
        ],
        order_by: "parent_sub, student_id",
        has_identity: false,
    },
    TableSpec {
        name: "teacher_links",
        columns: &[
            ("teacher_sub", Text), ("student_id", Int), ("class_name", Text),
        ],
        order_by: "teacher_sub, student_id",
        has_identity: false,
    },
    // Content: seed/overlay working store, copied as-is
    // (source + tombstone flags travel with the rows).
    TableSpec {
        name: "school_boards",
        columns: &[
            ("id", Int), ("name", Text), ("created_at", Int), ("slug", Text),
            ("description", Text), ("city", Text), ("address", Text),
            ("phone", Text), ("email", Text), ("website", Text),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "schools",
        columns: &[
            ("id", Int), ("board_id", Int), ("name", Text), ("city", Text),
            ("address", Text), ("created_at", Int), ("slug", Text),
            ("description", Text), ("phone", Text), ("email", Text),
            ("website", Text),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "teacher_schools",
        columns: &[("teacher_sub", Text), ("school_id", Int), ("is_primary", Int)],
        order_by: "teacher_sub, school_id",
        has_identity: false,
    },
    TableSpec {
        name: "board_admin_boards",
        columns: &[("sub", Text), ("board_id", Int)],
        order_by: "sub, board_id",
        has_identity: false,
    },
    TableSpec {
        name: "school_admin_schools",
        columns: &[("sub", Text), ("school_id", Int)],
        order_by: "sub, school_id",
        has_identity: false,
    },
    TableSpec {
        name: "closures",
        columns: &[
            ("id", Int), ("school_year_id", Int), ("board_id", Int),
            ("school_id", Int), ("name", Text), ("kind", Text),
            ("starts_on", Text), ("ends_on", Text), ("source", Text),
            ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "school_years",
        columns: &[
            ("id", Int), ("label", Text), ("starts_on", Text),
            ("ends_on", Text), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "classrooms",
        columns: &[
            ("id", Int), ("name", Text), ("teacher_sub", Text), ("created_at", Int),
            ("description", Text), ("google_classroom_url", Text),
            ("floor", Text), ("room_number", Text), ("school_year_id", Int),
            ("status", Text), ("closed_at", Int), ("school_id", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "classroom_students",
        columns: &[("classroom_id", Int), ("student_id", Int)],
        order_by: "classroom_id, student_id",
        has_identity: false,
    },
    // Pheme forum: persisted class boards (unlike ephemeral
    // practice chat, which is in-memory and never copied).
    TableSpec {
        name: "forum_boards",
        columns: &[
            ("id", Int), ("classroom_id", Int), ("title", Text),
            ("description", Text), ("created_by", Text), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "forum_threads",
        columns: &[
            ("id", Int), ("board_id", Int), ("title", Text),
            ("author_sub", Text), ("author_name", Text),
            ("author_profile_id", Int), ("pinned", Int), ("locked", Int),
            ("deleted", Int), ("created_at", Int), ("last_post_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "forum_posts",
        columns: &[
            ("id", Int), ("thread_id", Int), ("body", Text),
            ("author_sub", Text), ("author_name", Text),
            ("author_profile_id", Int), ("deleted", Int), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "forum_flags",
        columns: &[
            ("id", Int), ("post_id", Int), ("flagged_by", Text),
            ("reason", Text), ("resolved", Int), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "invites",
        columns: &[
            ("id", Int), ("token_hash", Text), ("role_intent", Text), ("email", Text),
            ("username", Text), ("display_name", Text), ("student_id", Int),
            ("classroom_id", Int), ("inviter_sub", Text), ("status", Text),
            ("expires_at", Int), ("created_at", Int), ("claimed_sub", Text),
            ("claimed_at", Int), ("school_id", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "skills",
        columns: &[
            ("slug", Text), ("name", Text), ("subject", Text), ("strand", Text),
            ("grade", Int), ("expectation", Text), ("template", Text),
            ("params_json", Text), ("prereqs", Text), ("source", Text), ("deleted", Int),
            ("template_version", Text),
        ],
        order_by: "slug",
        has_identity: false,
    },
    TableSpec {
        name: "subjects",
        columns: &[
            ("slug", Text), ("name", Text), ("icon", Text),
            ("description", Text), ("sort", Int),
        ],
        order_by: "sort, slug",
        has_identity: false,
    },
    TableSpec {
        name: "strands",
        columns: &[("subject_slug", Text), ("name", Text), ("sort", Int)],
        order_by: "subject_slug, sort, name",
        has_identity: false,
    },
    TableSpec {
        name: "curriculum_entries",
        columns: &[
            ("id", Int), ("jurisdiction", Text), ("subject", Text),
            ("grade_min", Int), ("grade_max", Int), ("strand", Text),
            ("code", Text), ("title", Text), ("bullets", Text),
            ("source_url", Text), ("source_verified", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "skill_curriculum",
        columns: &[("skill_slug", Text), ("entry_id", Int)],
        order_by: "skill_slug, entry_id",
        has_identity: false,
    },
    TableSpec {
        name: "words",
        columns: &[
            ("word", Text), ("level", Int), ("kind", Text), ("hint", Text),
            ("source", Text), ("deleted", Int),
        ],
        order_by: "word",
        has_identity: false,
    },
    // Student progress + economy. No declared FKs here (ids are
    // plain BIGINTs), but rewards precede redemptions and the
    // ledger stays immutable history, copied verbatim.
    TableSpec {
        name: "attempts",
        columns: &[
            ("id", Int), ("student_id", Int), ("skill", Text), ("template", Text),
            ("first_try_correct", Int), ("final_correct", Int), ("hints", Int),
            ("ms", Int), ("misconception", Text), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "mastery",
        columns: &[
            ("student_id", Int), ("skill", Text), ("state", Text), ("attempts", Int),
            ("first_correct", Int), ("best_accuracy", Real), ("last_at", Int),
            ("solid_at", Int), ("review_due", Int),
        ],
        order_by: "student_id, skill",
        has_identity: false,
    },
    TableSpec {
        name: "sets_completed",
        columns: &[
            ("id", Int), ("student_id", Int), ("skill", Text), ("subject", Text),
            ("items", Int), ("accuracy", Real), ("avg_ms", Int), ("coins", Int),
            ("credit_minutes", Real), ("created_at", Int), ("day", Text),
            ("source", Text), ("recommendation_id", Int),
            ("typing_wpm", Real), ("typing_accuracy", Real),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "badges",
        columns: &[
            ("student_id", Int), ("skill", Text), ("awarded_at", Int),
        ],
        order_by: "student_id, skill",
        has_identity: false,
    },
    TableSpec {
        name: "goals",
        columns: &[
            ("student_id", Int), ("minutes_math", Int), ("minutes_language", Int),
            ("days_per_week", Int), ("backpack_minutes", Int),
        ],
        order_by: "student_id",
        has_identity: false,
    },
    TableSpec {
        name: "goal_subjects",
        columns: &[("student_id", Int), ("subject", Text), ("minutes", Int)],
        order_by: "student_id, subject",
        has_identity: false,
    },
    TableSpec {
        name: "recommendations",
        columns: &[
            ("id", Int), ("student_id", Int), ("skill", Text), ("by_sub", Text),
            ("note", Text), ("done", Int), ("created_at", Int),
            ("source", Text), ("done_at", Int), ("set_id", Int),
            ("classroom_id", Int), ("classroom_name", Text), ("school_year_label", Text),
            ("school_name", Text), ("board_name", Text),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "rewards",
        columns: &[
            ("id", Int), ("parent_sub", Text), ("student_id", Int), ("name", Text),
            ("price", Int), ("stock", Int), ("cooldown_days", Int), ("active", Int),
            ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "redemptions",
        columns: &[
            ("id", Int), ("reward_id", Int), ("student_id", Int), ("name", Text),
            ("price", Int), ("status", Text), ("created_at", Int), ("decided_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "ledger",
        columns: &[
            ("id", Int), ("student_id", Int), ("delta", Int), ("reason", Text),
            ("ref", Text), ("created_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "module_best",
        columns: &[
            ("student_id", Int), ("skill", Text), ("best_accuracy", Real),
            ("best_avg_ms", Int), ("coins_paid", Int), ("speed_bonus_paid", Int),
            ("best_wpm", Real),
        ],
        order_by: "student_id, skill",
        has_identity: false,
    },
    TableSpec {
        name: "plan_days",
        columns: &[
            ("student_id", Int), ("day", Text), ("completed", Int),
        ],
        order_by: "student_id, day",
        has_identity: false,
    },
    // Notifications, then settings — which includes the
    // persisted item-signing secret, so in-flight signed item
    // tokens stay valid across the move.
    TableSpec {
        name: "arena_runs",
        columns: &[
            ("id", Int), ("student_id", Int), ("subject", Text),
            ("level", Real), ("band_low", Real), ("band_high", Real),
            ("items", Int), ("correct", Int), ("started_at", Int),
            ("finished_at", Int), ("detail_json", Text),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "set_jars",
        columns: &[
            ("id", Int), ("student_id", Int), ("skill", Text), ("subject", Text),
            ("target_items", Int), ("answered", Int), ("results_json", Text),
            ("source", Text), ("recommendation_id", Int), ("status", Text),
            ("completed_set_id", Int), ("created_at", Int), ("updated_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "backpack_sessions",
        columns: &[
            ("id", Int), ("student_id", Int), ("goal_minutes", Int),
            ("weighted_minutes", Real), ("answered", Int), ("pack_json", Text),
            ("status", Text), ("started_at", Int), ("ended_at", Int),
            ("correct", Int), ("touched_json", Text),
            ("completed_json", Text), ("goal_reached", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "hike_streak_milestones",
        columns: &[
            ("student_id", Int), ("run_start_day", Int),
            ("milestone", Int), ("capers", Int), ("awarded_at", Int),
        ],
        order_by: "student_id, run_start_day, milestone",
        has_identity: false,
    },
    TableSpec {
        name: "notifications",
        columns: &[
            ("id", Int), ("sub", Text), ("text", Text), ("created_at", Int),
            ("read_at", Int),
        ],
        order_by: "id",
        has_identity: true,
    },
    TableSpec {
        name: "settings",
        columns: &[
            ("key", Text), ("value", Text),
        ],
        order_by: "key",
        has_identity: false,
    },
];

/// Every table Basecamp owns (copied or deliberately not). Used
/// to decide whether a target is "non-empty": unknown tables or
/// rows in known tables both count. `sessions` and `auth_flows`
/// are the deliberate exclusions — ephemeral auth state.
const BASECAMP_TABLES: &[&str] = &[
    "app_users", "profiles", "parent_links", "teacher_links", "school_boards", "schools", "teacher_schools", "board_admin_boards", "school_admin_schools", "closures", "school_years", "classrooms", "classroom_students", "invites", "skills", "subjects", "strands", "curriculum_entries", "skill_curriculum", "words", "attempts", "mastery", "sets_completed", "badges", "goals", "goal_subjects", "recommendations", "rewards", "redemptions", "ledger", "module_best", "plan_days", "arena_runs", "set_jars", "backpack_sessions", "hike_streak_milestones", "notifications", "settings",
            "forum_boards", "forum_threads", "forum_posts", "forum_flags", "sessions", "auth_flows", "_sqlx_migrations",
];

#[derive(Debug, Clone)]
pub struct Target {
    pub backend: Backend,
    /// Full connection URL, credentials included. Lives only in
    /// memory for one request; returned to the admin in the
    /// completion screen (they typed it), never persisted.
    pub url: String,
    /// Human display with NO password:
    /// `postgres basecamp@host:5432/app_dev (schema basecamp)`
    /// or `sqlite /app/db/basecamp.db`. This is the form that may
    /// appear in logs.
    pub display: String,
    /// `DATABASE_URL=…` with the password masked, for display.
    pub env_assignment_masked: String,
    /// Pieces of the display, kept separately so error messages
    /// can name the host/port/user/database the operator typed.
    /// No password field exists here on purpose.
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    /// Postgres schema Basecamp should live in inside
    /// `database` (shared-database deployments: e.g. database
    /// `app_dev`, schema `basecamp`). Empty = `public`
    /// (pinned as search_path, never Postgres's `"$user",public`
    /// default). Always empty for SQLite.
    pub schema: String,
}

impl Target {
    /// The environment the operator must set after migrating: the
    /// URL, plus BASECAMP_DB_SCHEMA when a schema is in play
    /// (the schema is not part of the URL; Basecamp applies it
    /// as search_path on every pooled connection).
    pub fn env_assignment(&self) -> String {
        if self.schema.is_empty() {
            format!("DATABASE_URL={}", self.url)
        } else {
            format!("DATABASE_URL={}\nBASECAMP_DB_SCHEMA={}", self.url, self.schema)
        }
    }

    /// Effective schema for catalog scoping: an explicit schema,
    /// or `public` when none was chosen. Non-empty checks and
    /// wipe NEVER look outside this schema — in a shared database
    /// the other schemas are somebody else's data.
    pub fn effective_schema(&self) -> &str {
        if self.schema.is_empty() { "public" } else { &self.schema }
    }
}

/// Is `target` the same database (and schema) as `current`?
///
/// Compared on normalized identity, never on the display string:
/// display spellings differ for the same database — an omitted
/// `:5432`, host case, `localhost` vs `127.0.0.1` vs
/// `host.docker.internal`, a blank schema
/// vs explicit `public`, a SQLite path spelled through `.`/`..`
/// or a symlinked directory. A guard that misses those lets a
/// wipe destroy the only copy, so normalization errs toward
/// "same": the username is ignored (same database+schema under
/// another login is still the same data).
fn same_database(current: &Target, target: &Target) -> bool {
    if current.backend != target.backend {
        return false;
    }
    match current.backend {
        Backend::Postgres => {
            fn norm_host(h: &str) -> String {
                let h = h.trim().trim_end_matches('.').to_ascii_lowercase();
                match h.as_str() {
                    // host.docker.internal is the host as seen
                    // from inside the compose container; an
                    // operator describing the current database
                    // from the host (localhost) and the target
                    // from the container's seat (or vice versa)
                    // is naming the same Postgres. Erring toward
                    // "same" only ever refuses a migration; the
                    // other direction could wipe the only copy.
                    "127.0.0.1" | "::1" | "[::1]" | "host.docker.internal"
                    | "host.containers.internal" => "localhost".to_string(),
                    _ => h,
                }
            }
            fn norm_port(p: u16) -> u16 {
                if p == 0 { 5432 } else { p }
            }
            norm_host(&current.host) == norm_host(&target.host)
                && norm_port(current.port) == norm_port(target.port)
                && current.database == target.database
                && current.effective_schema() == target.effective_schema()
        }
        Backend::Sqlite => {
            fn norm_path(p: &str) -> std::path::PathBuf {
                use std::path::{Component, Path, PathBuf};
                let path = Path::new(p);
                // Existing file (or symlinked parent) resolves
                // through the filesystem; a not-yet-created
                // target canonicalizes via its parent.
                if let Ok(c) = std::fs::canonicalize(path) {
                    return c;
                }
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
                    && let Ok(c) = std::fs::canonicalize(parent)
                {
                    return c.join(name);
                }
                // Lexical fallback: absolutize, fold `.`/`..`.
                let abs = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("/"))
                        .join(path)
                };
                let mut out = PathBuf::new();
                for comp in abs.components() {
                    match comp {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            out.pop();
                        }
                        c => out.push(c.as_os_str()),
                    }
                }
                out
            }
            current.database == target.database
                || norm_path(&current.database) == norm_path(&target.database)
        }
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Build a target from the wizard form fields.
#[allow(clippy::too_many_arguments)]
pub fn target_from_form(
    kind: &str,
    host: &str,
    port: u16,
    database: &str,
    username: &str,
    password: &str,
    sqlite_path: &str,
    schema: &str,
) -> Result<Target> {
    match kind {
        "postgres" => {
            let host = host.trim();
            let database = database.trim();
            let username = username.trim();
            // Host goes into a URL authority; reject anything that
            // could smuggle in a different authority/path.
            anyhow::ensure!(
                !host.is_empty()
                    && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)),
                "invalid host"
            );
            anyhow::ensure!(port > 0, "invalid port");
            anyhow::ensure!(
                !database.is_empty() && !username.is_empty(),
                "database and username required"
            );
            let schema = schema.trim();
            anyhow::ensure!(
                schema.is_empty() || crate::db::valid_schema_name(schema),
                "invalid schema name (plain identifier, no pg_ prefix)"
            );
            let url = format!(
                "postgres://{}:{}@{}:{}/{}",
                percent_encode(username),
                percent_encode(password),
                host,
                port,
                percent_encode(database),
            );
            let display = if schema.is_empty() {
                format!("postgres {username}@{host}:{port}/{database}")
            } else {
                format!("postgres {username}@{host}:{port}/{database} (schema {schema})")
            };
            let mut env_assignment_masked = format!(
                "DATABASE_URL=postgres://{}:••••@{}:{}/{}",
                percent_encode(username),
                host,
                port,
                percent_encode(database),
            );
            if !schema.is_empty() {
                env_assignment_masked.push_str(&format!("\nBASECAMP_DB_SCHEMA={schema}"));
            }
            Ok(Target {
                backend: Backend::Postgres,
                display,
                env_assignment_masked,
                url,
                host: host.to_string(),
                port,
                database: database.to_string(),
                username: username.to_string(),
                schema: schema.to_string(),
            })
        }
        "sqlite" => {
            let path = sqlite_path.trim();
            anyhow::ensure!(!path.is_empty() && !path.contains('?'), "invalid sqlite path");
            let url = format!("sqlite://{path}?mode=rwc");
            Ok(Target {
                backend: Backend::Sqlite,
                display: format!("sqlite {path}"),
                env_assignment_masked: format!("DATABASE_URL={url}"),
                url,
                host: String::new(),
                port: 0,
                database: path.to_string(),
                username: String::new(),
                schema: String::new(),
            })
        }
        _ => bail!("unknown database type"),
    }
}

/// Build a target from a URL (CLI `--to`, and describing the
/// current backend). Display/masked forms strip the password.
#[allow(dead_code)] // convenience wrapper; used by tests
pub fn target_from_url(url: &str) -> Result<Target> {
    target_from_url_schema(url, "")
}

/// As above, with a Postgres schema (CLI `--schema`, or the
/// current backend's BASECAMP_DB_SCHEMA for display).
pub fn target_from_url_schema(url: &str, schema: &str) -> Result<Target> {
    let schema = schema.trim();
    anyhow::ensure!(
        schema.is_empty() || crate::db::valid_schema_name(schema),
        "invalid schema name (plain identifier, no pg_ prefix)"
    );
    if let Some(rest) = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))
    {
        // authority[/database][?params]; userinfo may contain an
        // encoded password but never a literal '@'.
        let (authority, path) = match rest.split_once('/') {
            Some((a, p)) => (a, p),
            None => (rest, ""),
        };
        let database = percent_decode(path.split('?').next().unwrap_or(""));
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (u, h),
            None => ("", authority),
        };
        let username = percent_decode(userinfo.split(':').next().unwrap_or(""));
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
                (h.trim_matches(['[', ']']).to_string(), p.parse().unwrap_or(5432))
            }
            _ => (hostport.trim_matches(['[', ']']).to_string(), 5432),
        };
        let display = if schema.is_empty() {
            format!("postgres {username}@{hostport}/{database}")
        } else {
            format!("postgres {username}@{hostport}/{database} (schema {schema})")
        };
        // Masked env line: rebuild without the password.
        let mut masked = format!(
            "DATABASE_URL=postgres://{}:••••@{}/{}",
            percent_encode(&username),
            hostport,
            percent_encode(&database),
        );
        if !schema.is_empty() {
            masked.push_str(&format!("\nBASECAMP_DB_SCHEMA={schema}"));
        }
        Ok(Target {
            backend: Backend::Postgres,
            url: url.to_string(),
            display,
            env_assignment_masked: masked,
            host,
            port,
            database,
            username,
            schema: schema.to_string(),
        })
    } else if url.starts_with("sqlite:") {
        let path = url
            .strip_prefix("sqlite://")
            .or_else(|| url.strip_prefix("sqlite:"))
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap_or("");
        Ok(Target {
            backend: Backend::Sqlite,
            url: url.to_string(),
            display: format!("sqlite {path}"),
            env_assignment_masked: format!("DATABASE_URL={url}"),
            host: String::new(),
            port: 0,
            database: path.to_string(),
            username: String::new(),
            schema: String::new(),
        })
    } else {
        bail!("unsupported database URL (expected postgres://… or sqlite:…)")
    }
}

/// A target failure in two layers:
///   * `message` — the actionable category shown to the admin
///     (wizard UI, CLI). Built only from values the operator
///     typed (host/port/user/database) plus the error class;
///     never a raw driver string.
///   * `detail` — the sanitized underlying error, for the server
///     log and `basecamp test-db --verbose`. Scrubbed of the
///     target password (raw and percent-encoded) and the full
///     URL before it exists, so logging it is always safe.
#[derive(Debug, Clone)]
pub struct TargetError {
    pub message: String,
    pub detail: String,
}

impl TargetError {
    fn msg(message: impl Into<String>) -> Self {
        let message = message.into();
        TargetError { detail: message.clone(), message }
    }
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for TargetError {
    fn from(message: String) -> Self {
        TargetError::msg(message)
    }
}

impl From<&str> for TargetError {
    fn from(message: &str) -> Self {
        TargetError::msg(message)
    }
}

/// The password embedded in a target URL, if any. Exists only so
/// it can be scrubbed out of error text; never logged/returned.
fn url_password(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split('/').next()?;
    let userinfo = authority.rsplit_once('@')?.0;
    let encoded = userinfo.split_once(':')?.1;
    if encoded.is_empty() {
        None
    } else {
        Some(percent_decode(encoded))
    }
}

/// Remove anything credential-shaped from error text: the full
/// URL, the password, and its percent-encoded form.
fn scrub(text: &str, target: &Target) -> String {
    let mut out = text.replace(&target.url, &target.display);
    if let Some(password) = url_password(&target.url) {
        out = out.replace(&password, "••••");
        out = out.replace(&percent_encode(&password), "••••");
    }
    out
}

fn log_target_failure(context: &str, target: &Target, err: &TargetError) {
    // Host/port/db/user are in `display`; the password is not,
    // and `detail` was scrubbed when the error was categorized.
    eprintln!(
        "basecamp backend: {context} failed for {}: {} [detail: {}]",
        target.display, err.message, err.detail
    );
}

/// Map a driver error to an operator-actionable category. The
/// categories are deliberately coarse (unreachable / auth /
/// missing database / pg_hba / ...) — enough to fix the usual
/// Docker-host Postgres traps without echoing raw server text
/// to the browser. (Janus's table, renamed.)
fn categorize(err: &sqlx::Error, target: &Target) -> TargetError {
    let detail = scrub(&err.to_string(), target);
    let hostport = format!("{}:{}", target.host, target.port);
    let message = match err {
        sqlx::Error::Io(io) => {
            let text = io.to_string().to_lowercase();
            if text.contains("lookup")
                || text.contains("name or service not known")
                || text.contains("temporary failure in name resolution")
                || text.contains("nodename nor servname")
                || text.contains("no such host")
            {
                format!(
                    "could not resolve host {} (DNS) — check the hostname; from inside the container, `getent hosts {}` should answer",
                    target.host, target.host
                )
            } else {
                match io.kind() {
                    std::io::ErrorKind::ConnectionRefused => format!(
                        "could not reach {hostport} (connection refused) — nothing is listening there, or Postgres listen_addresses does not include the interface the container arrives on"
                    ),
                    std::io::ErrorKind::TimedOut => format!(
                        "could not reach {hostport} (timed out) — a firewall is likely dropping the connection"
                    ),
                    std::io::ErrorKind::HostUnreachable | std::io::ErrorKind::NetworkUnreachable => format!(
                        "no route to host {hostport} — from inside Docker this usually means \
                         host.docker.internal points at the wrong bridge gateway; it should be \
                         the compose network gateway (see README troubleshooting)"
                    ),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted => {
                        format!("connection to {hostport} was reset by the server")
                    }
                    _ => format!("could not reach {hostport} ({})", io.kind()),
                }
            }
        }
        // Pool acquire timeout is how a silently-dropped
        // connection (firewall, wrong bridge) usually presents.
        sqlx::Error::PoolTimedOut => format!(
            "could not reach {hostport} (timed out) — a firewall is likely dropping the connection, or the host is not answering"
        ),
        sqlx::Error::Database(db) => {
            let code = db.code().map(|c| c.into_owned()).unwrap_or_default();
            let server = db.message();
            let lower = server.to_lowercase();
            if lower.contains("no pg_hba.conf entry") {
                // PG's message names the source host as *it* sees
                // it (the container's bridge IP) — that is the
                // address the operator needs for pg_hba.conf, and
                // it is not a secret. Extract only that token.
                let seen = server
                    .split("for host \"")
                    .nth(1)
                    .and_then(|rest| rest.split('"').next())
                    .filter(|h| {
                        !h.is_empty()
                            && h.chars().all(|c| c.is_ascii_alphanumeric() || ".:-".contains(c))
                    });
                match seen {
                    Some(h) => format!(
                        "no pg_hba.conf entry for host {h}, user {}, database {} — add a host line covering that address and reload Postgres",
                        target.username, target.database
                    ),
                    None => format!(
                        "no pg_hba.conf entry for user {}, database {} — check pg_hba.conf and reload Postgres",
                        target.username, target.database
                    ),
                }
            } else if code == "28P01" || lower.contains("password authentication failed") {
                format!("authentication failed for user {}", target.username)
            } else if code == "3D000" || lower.contains("does not exist") && lower.contains("database") {
                format!(
                    "database {} does not exist — create it first (CREATE DATABASE {} OWNER {};)",
                    target.database, target.database, target.username
                )
            } else if lower.contains("does not exist") && lower.contains("role") {
                format!(
                    "role {} does not exist — create it first (CREATE USER {} WITH PASSWORD '…'; )",
                    target.username, target.username
                )
            } else if code == "28000" {
                format!(
                    "Postgres rejected the login for user {} (check pg_hba.conf and that the role exists)",
                    target.username
                )
            } else if code == "42501" {
                format!(
                    "permission denied for user {} on database {}",
                    target.username, target.database
                )
            } else if code == "57P03" {
                "Postgres is starting up or in recovery; try again shortly".to_string()
            } else if code == "53300" {
                "Postgres has too many connections already".to_string()
            } else if lower.contains("unable to open database file") {
                format!(
                    "could not open SQLite file {} (directory missing or not writable by the api user)",
                    target.database
                )
            } else if lower.contains("readonly") {
                format!("SQLite file {} is read-only for the api user", target.database)
            } else if lower.contains("database is locked") {
                format!("SQLite file {} is locked by another process", target.database)
            } else if code.is_empty() {
                "the target database rejected the connection".to_string()
            } else {
                format!("the target database rejected the connection (SQLSTATE {code})")
            }
        }
        sqlx::Error::Protocol(_) => format!(
            "the server at {hostport} did not answer like PostgreSQL — wrong host/port, or something else is listening there"
        ),
        sqlx::Error::Tls(_) => format!(
            "TLS handshake with {hostport} failed — check whether the server requires/forbids SSL"
        ),
        sqlx::Error::Configuration(_) | sqlx::Error::InvalidArgument(_) => {
            "invalid target database configuration".to_string()
        }
        // Decoding/mapping failures mean we *reached* the
        // database and it answered — the bug is in Basecamp's
        // driver layer (e.g. an Any-driver-unsupported column
        // type), not in connectivity. Saying "could not connect"
        // here sent Travis debugging his firewall for a
        // type-cast bug (Janus, 2026-12-18).
        sqlx::Error::Decode(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::AnyDriverError(_)
        | sqlx::Error::TypeNotFound { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnIndexOutOfBounds { .. } => {
            "internal driver error talking to the target database \
             (the database answered, but Basecamp could not decode its reply — \
             this is a Basecamp bug; the server log has the detail)"
                .to_string()
        }
        sqlx::Error::Encode(_) => {
            "internal driver error encoding a value for the target database \
             (this is a Basecamp bug; the server log has the detail)"
                .to_string()
        }
        _ => "could not connect to the target database".to_string(),
    };
    TargetError { message, detail }
}

/// Categorize an anyhow chain from `connect_url`: find the sqlx
/// error inside it if there is one, else fall back to generic
/// with the scrubbed chain as detail.
fn categorize_anyhow(err: &anyhow::Error, target: &Target) -> TargetError {
    for cause in err.chain() {
        if let Some(sqlx_err) = cause.downcast_ref::<sqlx::Error>() {
            let mut categorized = categorize(sqlx_err, target);
            categorized.detail = scrub(&format!("{err:#}"), target);
            return categorized;
        }
    }
    TargetError {
        message: "could not connect to the target database".to_string(),
        detail: scrub(&format!("{err:#}"), target),
    }
}

/// Connect to a target with a short timeout.
///
/// A single-connection probe goes first, on purpose: a pool
/// swallows the underlying refusal/DNS/auth error behind its own
/// acquire timeout ("pool timed out"), which would miscategorize
/// a refused connection as a firewall drop. One bare connection
/// surfaces the real driver error; only then do we build the
/// pool the migration actually uses.
async fn connect_target(target: &Target, create_schema: bool) -> Result<Pool, TargetError> {
    use sqlx::Connection as _;
    sqlx::any::install_default_drivers();
    let probe = tokio::time::timeout(
        Duration::from_secs(5),
        sqlx::AnyConnection::connect(&target.url),
    )
    .await;
    match probe {
        Ok(Ok(mut conn)) => {
            // Migrating (not probing) ensures the schema if
            // needed: test-connect must not write anything into
            // someone's shared database. Existence is checked
            // FIRST, on purpose: CREATE SCHEMA IF NOT EXISTS
            // makes Postgres check CREATE privilege on the
            // database before the existence check, so the
            // least-privilege shape — admin pre-creates the
            // schema owned by the app user, who has CONNECT only
            // (Travis's app_dev: one schema per app, each owned
            // by its app user) — would still fail with
            // "permission denied for database". Only a genuinely
            // missing schema is created. The name passed
            // valid_schema_name, so quoting it is safe.
            if create_schema && target.backend == Backend::Postgres {
                use crate::db::{PgSchemaAction, pg_schema_action, pg_schema_state};
                let state = match pg_schema_state(&mut conn, target.effective_schema()).await {
                    Ok(state) => state,
                    Err(e) => {
                        let _ = conn.close().await;
                        let err = categorize(&e, target);
                        log_target_failure("inspect schema", target, &err);
                        return Err(err);
                    }
                };
                match pg_schema_action(state.as_ref()) {
                    PgSchemaAction::UseExisting => {}
                    PgSchemaAction::Denied => {
                        let state = state.expect("denied implies schema exists");
                        let _ = conn.close().await;
                        let mut message = crate::db::pg_schema_denied_message(
                            target.effective_schema(),
                            &target.database,
                            &state,
                        );
                        if target.schema.is_empty() {
                            message.push_str(
                                " — or set a dedicated schema instead of using public",
                            );
                        }
                        let err = TargetError::msg(message);
                        log_target_failure("inspect schema", target, &err);
                        return Err(err);
                    }
                    PgSchemaAction::Create if target.schema.is_empty() => {
                        // public itself is missing. Only an
                        // explicitly named schema is created;
                        // refuse here, before any wipe, rather
                        // than failing in migrations afterwards.
                        let _ = conn.close().await;
                        let err = TargetError::msg(format!(
                            "schema public does not exist in database {} — set a \
                             dedicated schema, or ask a Postgres admin to create public",
                            target.database
                        ));
                        log_target_failure("inspect schema", target, &err);
                        return Err(err);
                    }
                    PgSchemaAction::Create => {
                        let created = sqlx::query(&format!(
                            "CREATE SCHEMA \"{}\"",
                            target.schema
                        ))
                        .execute(&mut conn)
                        .await;
                        if let Err(e) = created {
                            let code = match &e {
                                sqlx::Error::Database(db) => {
                                    db.code().map(|c| c.into_owned()).unwrap_or_default()
                                }
                                _ => String::new(),
                            };
                            // 42P06 duplicate_schema: created
                            // concurrently between probe and
                            // create. Re-check usability instead
                            // of failing.
                            if code == "42P06" {
                                match pg_schema_state(&mut conn, &target.schema).await {
                                    Ok(state)
                                        if pg_schema_action(state.as_ref())
                                            == PgSchemaAction::UseExisting => {}
                                    Ok(Some(state)) => {
                                        let _ = conn.close().await;
                                        let err = TargetError::msg(
                                            crate::db::pg_schema_denied_message(
                                                &target.schema,
                                                &target.database,
                                                &state,
                                            ),
                                        );
                                        log_target_failure("inspect schema", target, &err);
                                        return Err(err);
                                    }
                                    _ => {
                                        let _ = conn.close().await;
                                        let err = categorize(&e, target);
                                        log_target_failure("create schema", target, &err);
                                        return Err(err);
                                    }
                                }
                            } else if code == "42501" {
                                let _ = conn.close().await;
                                let mut err = TargetError::msg(
                                    crate::db::pg_schema_create_denied_message(
                                        &target.schema,
                                        &target.database,
                                        &target.username,
                                    ),
                                );
                                err.detail = scrub(&e.to_string(), target);
                                log_target_failure("create schema", target, &err);
                                return Err(err);
                            } else {
                                let _ = conn.close().await;
                                let err = categorize(&e, target);
                                log_target_failure("create schema", target, &err);
                                return Err(err);
                            }
                        }
                    }
                }
            }
            let _ = conn.close().await;
        }
        Ok(Err(e)) => {
            let err = categorize(&e, target);
            log_target_failure("target connect", target, &err);
            return Err(err);
        }
        Err(_) => {
            let err = TargetError::msg(format!(
                "could not reach {}:{} (timed out) — a firewall is likely dropping the connection, or the host is not answering",
                target.host, target.port
            ));
            log_target_failure("target connect", target, &err);
            return Err(err);
        }
    }
    crate::db::connect_url(&target.url, target.backend, false, Duration::from_secs(5), &target.schema)
        .await
        .map_err(|e| {
            let err = categorize_anyhow(&e, target);
            log_target_failure("target connect", target, &err);
            err
        })
}

/// What test-connect learned about a target. Returned to the
/// wizard (and printed by the CLI twin) so the operator sees the
/// schema state and any non-empty warning *before* Migrate, not
/// as a refusal halfway through it.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub target_display: String,
    pub backend: &'static str,
    /// Effective Postgres schema (blank form field = public);
    /// empty for SQLite.
    pub schema: String,
    /// Tables already in the target schema/file.
    pub tables: Vec<String>,
    /// Why Migrate would refuse this target without a wipe.
    pub non_empty_reason: Option<String>,
    pub warnings: Vec<String>,
}

/// Test-connect: run the same probe Migrate runs — connect, then
/// inspect the target schema through the catalog (values cast to
/// text for the Any driver) and the non-empty check — but write
/// nothing: no schema created, no migrations, no rows. (A SQLite
/// target file may be created empty by opening it — that is the
/// file the operator just named, and the wizard says so.) A
/// check that only does `SELECT 1` can pass while the migration
/// it guards dies on the first catalog query, so this does not
/// stop at `SELECT 1`.
pub async fn test_connect(target: &Target) -> Result<ProbeReport, TargetError> {
    let pool = connect_target(target, false).await?;
    let outcome = probe_target(&pool, target).await;
    pool.close().await;
    outcome
}

async fn probe_target(pool: &Pool, target: &Target) -> Result<ProbeReport, TargetError> {
    // CAST: Postgres `SELECT 1` is int4; the portable subset
    // decodes i64 everywhere (SQLite is indifferent).
    let one = tokio::time::timeout(
        Duration::from_secs(5),
        sqlx::query_scalar::<_, i64>("SELECT CAST(1 AS BIGINT)").fetch_one(pool),
    )
    .await;
    match one {
        Ok(Ok(1)) => {}
        Ok(Ok(_)) => return Err(TargetError::msg("target database answered unexpectedly")),
        Ok(Err(e)) => {
            let err = categorize(&e, target);
            log_target_failure("test-connect query", target, &err);
            return Err(err);
        }
        Err(_) => {
            let err = TargetError::msg(format!(
                "could not reach {}:{} (timed out)",
                target.host, target.port
            ));
            log_target_failure("test-connect query", target, &err);
            return Err(err);
        }
    }

    let mut warnings = Vec::new();
    if target.backend == Backend::Postgres {
        // The real schema probe, exactly as Migrate will run it:
        // existence + USAGE/CREATE for the connecting role.
        let state = crate::db::pg_schema_state(pool, target.effective_schema())
            .await
            .map_err(|e| {
                let err = categorize(&e, target);
                log_target_failure("test-connect schema probe", target, &err);
                err
            })?;
        match crate::db::pg_schema_action(state.as_ref()) {
            crate::db::PgSchemaAction::UseExisting => {
                if target.schema.is_empty() {
                    warnings.push(
                        "blank schema means public; in a shared database a dedicated                          schema (e.g. basecamp) owned by the app user is the safer shape"
                            .to_string(),
                    );
                }
            }
            crate::db::PgSchemaAction::Denied => {
                let state = state.expect("denied implies schema exists");
                let mut message = crate::db::pg_schema_denied_message(
                    target.effective_schema(),
                    &target.database,
                    &state,
                );
                if target.schema.is_empty() {
                    message.push_str(
                        " — or set a dedicated schema above instead of using public",
                    );
                }
                let err = TargetError::msg(message);
                log_target_failure("test-connect schema probe", target, &err);
                return Err(err);
            }
            crate::db::PgSchemaAction::Create => {
                if target.schema.is_empty() {
                    // public itself is missing: Migrate will not
                    // invent it (only an explicitly named schema
                    // is created), so name the remedy now.
                    let err = TargetError::msg(format!(
                        "schema public does not exist in database {} — set a dedicated                          schema above, or ask a Postgres admin to create public",
                        target.database
                    ));
                    log_target_failure("test-connect schema probe", target, &err);
                    return Err(err);
                }
                let can_create = crate::db::pg_can_create_schema(pool).await.map_err(|e| {
                    let err = categorize(&e, target);
                    log_target_failure("test-connect schema probe", target, &err);
                    err
                })?;
                if can_create {
                    warnings.push(format!(
                        "schema {} does not exist yet; Migrate will create it (user {}                          has CREATE on database {}). Least privilege alternative: an                          admin pre-creates it owned by the app user and revokes that                          CREATE privilege",
                        target.schema, target.username, target.database
                    ));
                } else {
                    let err = TargetError::msg(crate::db::pg_schema_create_denied_message(
                        &target.schema,
                        &target.database,
                        &target.username,
                    ));
                    log_target_failure("test-connect schema probe", target, &err);
                    return Err(err);
                }
            }
        }
    }

    let tables = target_user_tables(pool, target).await.map_err(|e| {
        let err = TargetError {
            message: "could not inspect the target database".to_string(),
            detail: scrub(&format!("{e:#}"), target),
        };
        log_target_failure("test-connect inspect", target, &err);
        err
    })?;
    let non_empty_reason = non_empty_reason(pool, target).await.map_err(|e| {
        let err = TargetError {
            message: "could not inspect the target database".to_string(),
            detail: scrub(&format!("{e:#}"), target),
        };
        log_target_failure("test-connect inspect", target, &err);
        err
    })?;
    if let Some(reason) = &non_empty_reason {
        warnings.push(format!(
            "{reason}. Migrate will refuse this target unless you confirm the wipe"
        ));
    }
    Ok(ProbeReport {
        target_display: target.display.clone(),
        backend: target.backend.as_str(),
        schema: if target.backend == Backend::Postgres {
            target.effective_schema().to_string()
        } else {
            String::new()
        },
        tables,
        non_empty_reason,
        warnings,
    })
}

/// Tables in the target's Basecamp schema ONLY. In a shared
/// database (app_dev with a basecamp schema), other schemas are
/// somebody else's data: the non-empty check must not refuse
/// because of them, and wipe must never reach them.
async fn target_user_tables(pool: &Pool, target: &Target) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = match target.backend {
        Backend::Sqlite => {
            sqlx::query_as(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .fetch_all(pool)
            .await?
        }
        Backend::Postgres => {
            // ::text casts: pg_tables name columns are catalog
            // `name` type, which the Any driver cannot decode
            // into String (see db::pg_schema_state).
            sqlx::query_as(
                "SELECT tablename::text FROM pg_tables WHERE schemaname::text = $1",
            )
                .bind(target.effective_schema())
                .fetch_all(pool)
                .await?
        }
    };
    Ok(rows.into_iter().map(|(n,)| n).collect())
}

/// Why a target counts as non-empty, or None if it is safe to use.
async fn non_empty_reason(pool: &Pool, target: &Target) -> Result<Option<String>> {
    let tables = target_user_tables(pool, target).await?;
    for table in &tables {
        if !BASECAMP_TABLES.contains(&table.as_str()) {
            return Ok(Some(format!(
                "target schema {} already contains a table Basecamp does not own: {table}",
                target.effective_schema()
            )));
        }
    }
    for table in BASECAMP_TABLES.iter().filter(|t| **t != "_sqlx_migrations") {
        if tables.iter().any(|t| t == table) {
            // Schema-qualified on Postgres (never resolved via
            // search_path), and a count failure propagates: an
            // error swallowed as 0 would wave a non-empty — or
            // unreadable — target through as empty.
            let sql = match target.backend {
                Backend::Postgres => format!(
                    "SELECT COUNT(*) FROM \"{}\".\"{table}\"",
                    target.effective_schema()
                ),
                Backend::Sqlite => format!("SELECT COUNT(*) FROM \"{table}\""),
            };
            let count: i64 = sqlx::query_scalar(&sql)
                .fetch_one(pool)
                .await
                .with_context(|| format!("counting rows in target table {table}"))?;
            if count > 0 {
                return Ok(Some(format!("target table {table} already has {count} row(s)")));
            }
        }
    }
    Ok(None)
}

/// Drop every user table in the target. Only reached after
/// explicit wipe confirmation (typed WIPE in the wizard, `--wipe`
/// in the CLI, where shell access is already the authority).
/// Table names come from the target's own catalog, quoted
/// defensively.
async fn wipe_target(pool: &Pool, target: &Target) -> Result<()> {
    let backend = target.backend;
    let tables = target_user_tables(pool, target).await?;
    // One connection for the whole wipe: SQLite's foreign_keys
    // pragma is per-connection, and dropping a parent table
    // while children reference it needs FK checks off (Postgres
    // CASCADE handles its side). We are destroying the target on
    // purpose, after explicit confirmation — referential
    // integrity of the doomed schema is not a concern.
    let mut conn = pool.acquire().await?;
    if backend == Backend::Sqlite {
        sqlx::query("PRAGMA foreign_keys=OFF").execute(&mut *conn).await?;
    }
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let sql = match backend {
            // Schema-qualified: wipe can only ever drop inside
            // the Basecamp schema, even if search_path were
            // wrong.
            Backend::Postgres => format!(
                "DROP TABLE IF EXISTS \"{}\".{quoted} CASCADE",
                target.effective_schema()
            ),
            Backend::Sqlite => format!("DROP TABLE IF EXISTS {quoted}"),
        };
        sqlx::query(&sql).execute(&mut *conn).await?;
    }
    if backend == Backend::Sqlite {
        sqlx::query("PRAGMA foreign_keys=ON").execute(&mut *conn).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct TableCount {
    pub table: String,
    pub rows: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MigrationReport {
    pub counts: Vec<TableCount>,
    pub target_display: String,
}

enum Value {
    Int(Option<i64>),
    Text(Option<String>),
    Real(Option<f64>),
}

/// Read the whole source into memory (household scale).
///
/// This MUST run before the target is connected to, inspected,
/// wiped or schema-migrated: if the source read fails — or the
/// target turns out to alias the source despite the guard — the
/// only copy of the data is still intact on disk and in memory,
/// never destroyed by a wipe that preceded the read.
async fn read_source(source: &Pool) -> Result<Vec<(&'static TableSpec, Vec<Vec<Value>>)>, TargetError> {
    let mut copied: Vec<(&TableSpec, Vec<Vec<Value>>)> = Vec::new();
    for spec in TABLES {
        // Column names are quoted: ledger has a `ref` column,
        // which flirts with being a Postgres keyword. Quoting is
        // accepted by both engines and costs nothing.
        let cols: Vec<String> =
            spec.columns.iter().map(|(c, _)| format!("\"{c}\"")).collect();
        let order_by: Vec<String> = spec
            .order_by
            .split(", ")
            .map(|c| format!("\"{c}\""))
            .collect();
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {}",
            cols.join(", "),
            spec.name,
            order_by.join(", ")
        );
        let rows = sqlx::query(&sql)
            .fetch_all(source)
            .await
            .map_err(|e| {
                TargetError::msg(format!("reading source table {} failed: {e}", spec.name))
            })?;
        let mut values = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut vals = Vec::with_capacity(spec.columns.len());
            for (i, (_, kind)) in spec.columns.iter().enumerate() {
                // `try_get` by index: the Any driver returns each
                // column in its native type; our portable schema
                // guarantees INTEGER/BIGINT, REAL/DOUBLE
                // PRECISION or TEXT.
                let value = match kind {
                    Int => Value::Int(
                        row.try_get::<Option<i64>, _>(i)
                            .map_err(|e| TargetError::msg(e.to_string()))?,
                    ),
                    Text => Value::Text(
                        row.try_get::<Option<String>, _>(i)
                            .map_err(|e| TargetError::msg(e.to_string()))?,
                    ),
                    Real => Value::Real(
                        row.try_get::<Option<f64>, _>(i)
                            .map_err(|e| TargetError::msg(e.to_string()))?,
                    ),
                };
                vals.push(value);
            }
            values.push(vals);
        }
        copied.push((spec, values));
    }
    Ok(copied)
}

/// Run the migration: schema on target, copy, verify counts.
/// The caller owns maintenance mode (HTTP). Source is only read.
pub async fn migrate(
    source: &Pool,
    current: &Target,
    target: &Target,
    wipe: bool,
) -> Result<MigrationReport, TargetError> {
    if same_database(current, target) {
        return Err(TargetError::msg("target is the current database"));
    }
    // Read the ENTIRE source into memory before connecting to,
    // inspecting, wiping or schema-migrating the target. A
    // source-read failure (or a same-database alias the guard
    // could not see) must never find the target already wiped:
    // until this returns, nothing destructive has happened.
    let copied = read_source(source).await?;
    let pool = connect_target(target, true).await?;

    // Refuse / wipe before touching schema.
    match non_empty_reason(&pool, target).await {
        Ok(Some(reason)) if !wipe => {
            pool.close().await;
            return Err(TargetError::msg(format!(
                "{reason}. Refusing to migrate into a non-empty target; \
                 confirm the wipe option if that data should be destroyed."
            )));
        }
        Ok(Some(_)) => {
            if let Err(e) = wipe_target(&pool, target).await {
                pool.close().await;
                let err = TargetError {
                    message: "could not wipe the target database".to_string(),
                    detail: scrub(&format!("{e:#}"), target),
                };
                log_target_failure("target wipe", target, &err);
                return Err(err);
            }
        }
        Ok(None) => {}
        Err(e) => {
            pool.close().await;
            let err = TargetError {
                message: "could not inspect the target database".to_string(),
                detail: scrub(&format!("{e:#}"), target),
            };
            log_target_failure("target inspect", target, &err);
            return Err(err);
        }
    }

    // Schema: same embedded migrations as normal startup, via a
    // fresh connect with migrations enabled.
    pool.close().await;
    let pool = match crate::db::connect_url(
        &target.url,
        target.backend,
        true,
        Duration::from_secs(5),
        &target.schema,
    )
    .await
    {
        Ok(pool) => pool,
        Err(e) => {
            let err = TargetError {
                message: "schema migration on the target failed".to_string(),
                detail: scrub(&format!("{e:#}"), target),
            };
            log_target_failure("target schema migration", target, &err);
            return Err(err);
        }
    };

    // Insert + verify inside one transaction on the target:
    // either the whole copy lands or none of it does.
    let outcome = async {
        let mut tx = pool.begin().await.context("begin target transaction")?;
        let mut counts = Vec::new();
        for (spec, rows) in &copied {
            let cols: Vec<String> =
                spec.columns.iter().map(|(c, _)| format!("\"{c}\"")).collect();
            let placeholders: Vec<String> =
                (1..=spec.columns.len()).map(|i| format!("${i}")).collect();
            let sql = format!(
                "INSERT INTO {} ({}) VALUES ({})",
                spec.name,
                cols.join(", "),
                placeholders.join(", ")
            );
            for vals in rows {
                let mut q = sqlx::query(&sql);
                for v in vals {
                    q = match v {
                        Value::Int(n) => q.bind(*n),
                        Value::Text(s) => q.bind(s.clone()),
                        Value::Real(f) => q.bind(*f),
                    };
                }
                q.execute(&mut *tx)
                    .await
                    .with_context(|| format!("inserting into target table {}", spec.name))?;
            }
            counts.push(TableCount { table: spec.name.to_string(), rows: rows.len() as i64 });
        }
        // Explicit ids were inserted; Postgres identity sequences
        // must be advanced past them or the next INSERT collides.
        // (SQLite INTEGER PRIMARY KEY derives from MAX(rowid), so
        // there is nothing to reset.)
        if target.backend == Backend::Postgres {
            for spec in TABLES.iter().filter(|s| s.has_identity) {
                let qualified = format!("\"{}\".\"{}\"", target.effective_schema(), spec.name);
                // setval returns bigint — decode it explicitly
                // rather than execute()-discarding the row, so
                // the value passes through the Any driver's
                // supported-type mapping like everything else.
                let sql = format!(
                    "SELECT setval(pg_get_serial_sequence('{0}', 'id'), \
                     COALESCE((SELECT MAX(id) FROM {0}), 1), \
                     EXISTS (SELECT 1 FROM {0}))::bigint",
                    qualified
                );
                let _: i64 = sqlx::query_scalar(&sql).fetch_one(&mut *tx).await?;
            }
        }
        // Verify: target counts must equal source counts, per
        // table, before we call this a success.
        for count in &counts {
            let actual: i64 =
                sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {}", count.table))
                    .fetch_one(&mut *tx)
                    .await?;
            anyhow::ensure!(
                actual == count.rows,
                "row count mismatch on {}: source {} target {}",
                count.table,
                count.rows,
                actual
            );
        }
        tx.commit().await.context("commit target transaction")?;
        Ok::<Vec<TableCount>, anyhow::Error>(counts)
    }
    .await;

    pool.close().await;
    match outcome {
        Ok(counts) => Ok(MigrationReport { counts, target_display: target.display.clone() }),
        Err(e) => {
            let err = TargetError {
                message: "migration failed (target left uncommitted)".to_string(),
                detail: scrub(&format!("{e:#}"), target),
            };
            log_target_failure("migration copy", target, &err);
            Err(err)
        }
    }
}

// ---------- HTTP: Settings wizard + maintenance mode ----------

/// Wizard state: the live pool + configured backend (for the
/// "current" display and target-is-current check), the
/// maintenance flag, and recent attempt timestamps for rate
/// limiting the test-connect network probe.
#[derive(Clone)]
pub struct BackendState {
    pub pool: Pool,
    pub config: Arc<DbConfig>,
    /// Maintenance mode during a backend migration: writes pause
    /// (503) so nothing writes to the source database mid-copy.
    /// In-process only — the CLI twin warns the operator to stop
    /// the server first instead.
    pub maintenance: Arc<std::sync::atomic::AtomicBool>,
    /// Recent wizard attempts (sub, ip, unix time). In memory:
    /// restarting Basecamp resets it, acceptable for an
    /// admin-only endpoint.
    attempts: Arc<std::sync::Mutex<Vec<(String, String, i64)>>>,
}

impl BackendState {
    pub fn new(pool: Pool, config: DbConfig) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            maintenance: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            attempts: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

pub fn backend_routes() -> Router<BackendState> {
    Router::new()
        .route("/api/settings/backend", get(backend_status))
        .route("/api/settings/backend/test", post(backend_test))
        .route("/api/settings/backend/migrate", post(backend_migrate))
}

/// During a backend migration, writes pause (503) so nothing
/// writes to the source database mid-copy; login flows pause too
/// (the callback writes a session). Reads continue — the source
/// is unchanged until the operator restarts on the new backend —
/// and the status poll stays open so the wizard can show the
/// maintenance state. (Static frontend files come from nginx, so
/// the Settings page itself still loads.)
pub fn maintenance_blocks(method: &Method, path: &str) -> bool {
    if method == Method::GET && path == "/api/settings/backend" {
        return false;
    }
    let write = !matches!(*method, Method::GET | Method::HEAD);
    write || path.starts_with("/auth/")
}

pub async fn maintenance_guard(
    State(flag): State<Arc<std::sync::atomic::AtomicBool>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if flag.load(std::sync::atomic::Ordering::SeqCst)
        && maintenance_blocks(req.method(), req.uri().path())
    {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Basecamp is in maintenance mode (backend migration in progress); try again shortly",
        );
    }
    next.run(req).await
}

/// RAII: maintenance lifts on drop, including early returns and
/// panics. (Rust lesson: destructors are how you make cleanup
/// un-forgettable — same idea as a file handle closing itself.)
struct MaintenanceGuard(Arc<std::sync::atomic::AtomicBool>);
impl Drop for MaintenanceGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

fn err(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

#[derive(Deserialize)]
struct TargetForm {
    kind: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    database: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    sqlite_path: String,
    /// Postgres schema inside the database (shared-database
    /// deployments). Empty = public.
    #[serde(default)]
    schema: String,
}

impl TargetForm {
    fn target(&self) -> Result<Target, String> {
        target_from_form(
            &self.kind,
            &self.host,
            self.port,
            &self.database,
            &self.username,
            &self.password,
            &self.sqlite_path,
            &self.schema,
        )
        .map_err(|e| e.to_string())
    }
}

#[derive(Deserialize)]
struct BackendTestBody {
    target: TargetForm,
}

#[derive(Deserialize)]
struct BackendMigrateBody {
    target: TargetForm,
    #[serde(default)]
    wipe: bool,
    #[serde(default)]
    confirm: String,
}

/// Rate-limit wizard attempts per admin+IP (10 / 15 min). The
/// test-connect button is a network probe; even behind the admin
/// role it should not be a free port scanner for a hijacked
/// session.
fn attempt_allowed(state: &BackendState, sub: &str, ip: &str) -> bool {
    let mut attempts = state.attempts.lock().unwrap();
    let cutoff = crate::auth::now() - 900;
    attempts.retain(|(_, _, at)| *at > cutoff);
    let count = attempts
        .iter()
        .filter(|(u, i, _)| u == sub && i == ip)
        .count();
    if count >= 10 {
        return false;
    }
    attempts.push((sub.to_string(), ip.to_string(), crate::auth::now()));
    true
}

/// Peer IP for rate limiting; headers are not trusted here (the
/// wizard is admin-only and same-origin behind nginx, whose
/// X-Forwarded-For would make every admin one bucket — the peer
/// is the conservative choice). Tests (oneshot) have no peer.
fn peer_ip(peer: &Option<axum::Extension<ConnectInfo<SocketAddr>>>) -> String {
    peer.as_ref()
        .map(|axum::Extension(ConnectInfo(addr))| addr.ip().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// The wizard's own gate (see module header): site_admin role,
/// never a PIN session. Checked in every handler rather than
/// trusted to the middleware's prefix table, which has no
/// `/api/settings/` rule yet.
fn require_site_admin(user: &CurrentUser) -> Result<(), Response> {
    if user.is_pin() || !user.has(crate::auth::ROLE_SITE) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "the database backend wizard needs the site_admin role",
        ));
    }
    Ok(())
}

async fn backend_status(
    State(state): State<BackendState>,
    axum::Extension(user): axum::Extension<CurrentUser>,
) -> Response {
    if let Err(resp) = require_site_admin(&user) {
        return resp;
    }
    let current =
        target_from_url_schema(&state.config.database_url, &state.config.db_schema);
    Json(serde_json::json!({
        "current": {
            "backend": state.config.backend().as_str(),
            "display": current.map(|t| t.display).unwrap_or_else(|_| "unknown".into()),
        },
        "maintenance": state.maintenance.load(std::sync::atomic::Ordering::SeqCst),
    }))
    .into_response()
}

async fn backend_test(
    State(state): State<BackendState>,
    axum::Extension(user): axum::Extension<CurrentUser>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(body): Json<BackendTestBody>,
) -> Response {
    if let Err(resp) = require_site_admin(&user) {
        return resp;
    }
    let target = match body.target.target() {
        Ok(t) => t,
        Err(msg) => return err(StatusCode::BAD_REQUEST, &msg),
    };
    if !attempt_allowed(&state, &user.sub, &peer_ip(&peer)) {
        return err(
            StatusCode::TOO_MANY_REQUESTS,
            "too many backend attempts; wait a few minutes and try again",
        );
    }
    match test_connect(&target).await {
        Ok(probe) => Json(serde_json::json!({
            "ok": true,
            "target": probe.target_display,
            "backend": probe.backend,
            "schema": probe.schema,
            "tables": probe.tables,
            "non_empty_reason": probe.non_empty_reason,
            "warnings": probe.warnings,
        }))
        .into_response(),
        // The categorized message goes to the admin; the
        // sanitized detail went to the server log (above).
        Err(e) => err(StatusCode::BAD_REQUEST, &e.message),
    }
}

async fn backend_migrate(
    State(state): State<BackendState>,
    axum::Extension(user): axum::Extension<CurrentUser>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(body): Json<BackendMigrateBody>,
) -> Response {
    if let Err(resp) = require_site_admin(&user) {
        return resp;
    }
    let target = match body.target.target() {
        Ok(t) => t,
        Err(msg) => return err(StatusCode::BAD_REQUEST, &msg),
    };
    if !attempt_allowed(&state, &user.sub, &peer_ip(&peer)) {
        return err(
            StatusCode::TOO_MANY_REQUESTS,
            "too many backend attempts; wait a few minutes and try again",
        );
    }
    // Wipe needs a typed confirmation: destroying a database
    // should require spelling it.
    if body.wipe && body.confirm.trim() != "WIPE" {
        return err(
            StatusCode::BAD_REQUEST,
            "wipe confirmation required: type WIPE to confirm destroying the target's data",
        );
    }
    if state.maintenance.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return err(StatusCode::CONFLICT, "a backend migration is already in progress");
    }
    let _guard = MaintenanceGuard(state.maintenance.clone());
    let current = match target_from_url_schema(&state.config.database_url, &state.config.db_schema)
    {
        Ok(t) => t,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    eprintln!(
        "basecamp backend: migration {} -> {} started by {} (wipe={})",
        current.display, target.display, user.sub, body.wipe
    );
    let result = migrate(&state.pool, &current, &target, body.wipe).await;
    drop(_guard);
    match result {
        Ok(report) => Json(serde_json::json!({
            "ok": true,
            "counts": report.counts,
            "target": report.target_display,
            "env_assignment": target.env_assignment(),
            "env_assignment_masked": target.env_assignment_masked,
            "warnings": [
                "Basecamp does not write .env: update your environment (or Helm secret) yourself — DATABASE_URL, plus BASECAMP_DB_SCHEMA if shown — then restart Basecamp.",
                "Keep the data volume: seed CSVs and *-user.csv overlays live there, not in the database. Reload seed data keeps working after the switch.",
                "Sessions were not migrated: everyone logs in again. Student PINs did migrate (they live on profiles), so PIN login works as before.",
                "The old database was not modified and remains your fallback until you delete it.",
            ],
        }))
        .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_covers_durable_tables_and_excludes_ephemeral() {
        let names: Vec<&str> = TABLES.iter().map(|t| t.name).collect();
        // Ephemeral auth state never migrates: sessions are a
        // credential store, auth_flows are half-finished logins.
        assert!(!names.contains(&"sessions"));
        assert!(!names.contains(&"auth_flows"));
        for expected in [
            "app_users", "profiles", "parent_links", "teacher_links", "school_boards", "schools", "teacher_schools", "board_admin_boards", "school_admin_schools", "closures", "school_years", "classrooms", "classroom_students", "invites",
            "skills", "subjects", "strands", "curriculum_entries", "skill_curriculum", "words", "attempts", "mastery", "sets_completed",
            "badges", "goals", "goal_subjects", "recommendations", "rewards", "redemptions",
            "ledger", "module_best", "plan_days", "arena_runs", "set_jars", "backpack_sessions", "hike_streak_milestones", "notifications", "settings",
            "forum_boards", "forum_threads", "forum_posts", "forum_flags",
        ] {
            assert!(names.contains(&expected), "spec missing {expected}");
        }
        assert_eq!(names.len(), 42);
        // FK order: profiles before the link tables that reference
        // it; rewards before redemptions that point at them.
        let pos = |n: &str| names.iter().position(|t| *t == n).unwrap();
        assert!(pos("profiles") < pos("parent_links"));
        assert!(pos("profiles") < pos("teacher_links"));
        assert!(pos("rewards") < pos("redemptions"));
        for name in &names {
            assert!(BASECAMP_TABLES.contains(name), "{name} not in BASECAMP_TABLES");
        }
        let uncopied: Vec<&&str> = BASECAMP_TABLES
            .iter()
            .filter(|t| !names.contains(t))
            .collect();
        assert_eq!(uncopied, [&"sessions", &"auth_flows", &"_sqlx_migrations"]);
    }

    /// Parse `CREATE TABLE name (col TYPE, ...)` blocks out of a
    /// migration file: table -> column names, in order. Deliberately
    /// dumb (our migrations are one column per line); it exists so
    /// the two dialect files and the TableSpec list cannot drift
    /// apart silently when a future migration adds a column.
    fn migration_shape(sql: &str) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        let mut current: Option<(String, Vec<String>)> = None;
        for line in sql.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("CREATE TABLE ") {
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                current = Some((name, Vec::new()));
            } else if let Some(rest) = line.strip_prefix("ALTER TABLE ") {
                // ALTER TABLE t ADD COLUMN c TYPE ...;
                let mut parts = rest.split_whitespace();
                let table = parts.next().unwrap_or("");
                let col = parts.nth(2).unwrap_or("");
                if let Some((_, cols)) = out.iter_mut().find(|(n, _)| n == table) {
                    cols.push(col.to_string());
                }
            } else if line == ");" {
                if let Some(done) = current.take() {
                    out.push(done);
                }
            } else if let Some((_, cols)) = &mut current {
                if line.is_empty() || line.starts_with("--") || line.starts_with("PRIMARY KEY") {
                    continue;
                }
                let col = line.split_whitespace().next().unwrap_or("");
                cols.push(col.trim_matches('"').to_string());
            }
        }
        out
    }

    #[test]
    fn migrations_and_spec_agree_on_shape() {
        let sqlite = migration_shape(concat!(
            include_str!("../migrations/sqlite/001_init.sql"),
            include_str!("../migrations/sqlite/002_classrooms_invites.sql"),
            include_str!("../migrations/sqlite/003_classroom_fields.sql"),
            include_str!("../migrations/sqlite/004_ledger.sql"),
            include_str!("../migrations/sqlite/005_school_years.sql"),
            include_str!("../migrations/sqlite/006_classroom_status.sql"),
            include_str!("../migrations/sqlite/007_school_boards.sql"),
            include_str!("../migrations/sqlite/008_closures.sql"),
            include_str!("../migrations/sqlite/009_teacher_hire_invites.sql"),
            include_str!("../migrations/sqlite/010_board_school_fields.sql"),
            include_str!("../migrations/sqlite/011_template_version.sql"),
            include_str!("../migrations/sqlite/012_subjects.sql"),
            include_str!("../migrations/sqlite/013_curriculum.sql"),
            include_str!("../migrations/sqlite/014_typing_metrics.sql"),
            include_str!("../migrations/sqlite/015_forum.sql"),
            include_str!("../migrations/sqlite/016_arena.sql"),
            include_str!("../migrations/sqlite/017_backpack.sql"),
            include_str!("../migrations/sqlite/018_hike_history.sql"),
            include_str!("../migrations/sqlite/019_hike_milestones.sql")));
        let postgres = migration_shape(concat!(
            include_str!("../migrations/postgres/001_init.sql"),
            include_str!("../migrations/postgres/002_classrooms_invites.sql"),
            include_str!("../migrations/postgres/003_classroom_fields.sql"),
            include_str!("../migrations/postgres/004_ledger.sql"),
            include_str!("../migrations/postgres/005_school_years.sql"),
            include_str!("../migrations/postgres/006_classroom_status.sql"),
            include_str!("../migrations/postgres/007_school_boards.sql"),
            include_str!("../migrations/postgres/008_closures.sql"),
            include_str!("../migrations/postgres/009_teacher_hire_invites.sql"),
            include_str!("../migrations/postgres/010_board_school_fields.sql"),
            include_str!("../migrations/postgres/011_template_version.sql"),
            include_str!("../migrations/postgres/012_subjects.sql"),
            include_str!("../migrations/postgres/013_curriculum.sql"),
            include_str!("../migrations/postgres/014_typing_metrics.sql"),
            include_str!("../migrations/postgres/015_forum.sql"),
            include_str!("../migrations/postgres/016_arena.sql"),
            include_str!("../migrations/postgres/017_backpack.sql"),
            include_str!("../migrations/postgres/018_hike_history.sql"),
            include_str!("../migrations/postgres/019_hike_milestones.sql")));
        assert_eq!(sqlite, postgres, "dialect migrations must stay in lockstep");
        // Every copied table's spec columns are exactly the
        // migration columns, in order.
        for spec in TABLES {
            let (_, cols) = sqlite
                .iter()
                .find(|(name, _)| name == spec.name)
                .unwrap_or_else(|| panic!("{} not in migrations", spec.name));
            let spec_cols: Vec<&str> = spec.columns.iter().map(|(c, _)| *c).collect();
            assert_eq!(&spec_cols, cols, "spec columns drifted for {}", spec.name);
        }
        // And every migration table is either copied or a named
        // exclusion — a new table cannot slip in unconsidered.
        for (name, _) in &sqlite {
            assert!(
                BASECAMP_TABLES.contains(&name.as_str()),
                "migration table {name} missing from BASECAMP_TABLES"
            );
        }
    }

    #[test]
    fn target_forms_mask_password_and_parse_urls() {
        let t = target_from_form(
            "postgres", "host.docker.internal", 5432, "app_dev",
            "basecamp", "s3cret pass", "", "basecamp",
        )
        .unwrap();
        assert!(!t.display.contains("s3cret"));
        assert!(!t.env_assignment_masked.contains("s3cret"));
        assert!(t.env_assignment_masked.contains("BASECAMP_DB_SCHEMA=basecamp"));
        assert!(t.env_assignment().contains("s3cret%20pass"));
        assert_eq!(t.effective_schema(), "basecamp");
        // Scrub removes raw + encoded password and the full URL.
        let scrubbed = scrub(&format!("boom {} s3cret pass", t.url), &t);
        assert!(!scrubbed.contains("s3cret"), "{scrubbed}");
        // Host smuggling and bad schema names are refused.
        assert!(target_from_form("postgres", "evil@host", 5432, "db", "u", "p", "", "").is_err());
        assert!(target_from_form("postgres", "host", 5432, "db", "u", "p", "", "pg_x").is_err());
        assert!(target_from_form("postgres", "host", 0, "db", "u", "p", "", "").is_err());
        // Blank schema = public, pinned; never a split brain.
        let blank = target_from_form("postgres", "host", 5432, "db", "u", "p", "", "").unwrap();
        assert_eq!(blank.effective_schema(), "public");
        assert!(!blank.env_assignment().contains("BASECAMP_DB_SCHEMA"));
        // URL form (CLI): default port, masked display, schema kept.
        let u = target_from_url_schema(
            "postgres://basecamp:s3cret@host.docker.internal/app_dev", "basecamp",
        )
        .unwrap();
        assert_eq!(u.port, 5432);
        assert_eq!(u.host, "host.docker.internal");
        assert!(!u.display.contains("s3cret"));
        assert!(!u.env_assignment_masked.contains("s3cret"));
        assert!(u.env_assignment().contains("BASECAMP_DB_SCHEMA=basecamp"));
        // SQLite form.
        let lite = target_from_form("sqlite", "", 0, "", "", "", "/app/db/basecamp.db", "").unwrap();
        assert_eq!(lite.backend, Backend::Sqlite);
        assert!(lite.env_assignment().contains("sqlite:///app/db/basecamp.db"));
    }

    #[test]
    fn wizard_gate_is_site_admin_and_never_pin() {
        let user = |roles: &[&str], method: &str| CurrentUser {
            sub: "u".into(),
            display_name: "U".into(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            profile_id: None, username: None, avatar: None,
            auth_method: method.into(),
        };
        // Janus site_admin and standalone demo site-admin both
        // arrive as role site_admin, non-PIN: allowed.
        assert!(require_site_admin(&user(&["site_admin"], "oidc")).is_ok());
        assert!(require_site_admin(&user(&["site_admin"], "demo")).is_ok());
        // A PIN session is refused even if the profile somehow
        // holds site_admin (assurance boundary, not role check).
        assert!(require_site_admin(&user(&["site_admin", "student"], "pin")).is_err());
        for role in ["student", "parent", "teacher", "content_admin"] {
            assert!(require_site_admin(&user(&[role], "oidc")).is_err(), "{role}");
        }
    }

    #[test]
    fn maintenance_blocks_writes_and_auth_not_reads() {
        assert!(maintenance_blocks(&Method::POST, "/api/set/complete"));
        assert!(maintenance_blocks(&Method::POST, "/api/login/pin"));
        assert!(maintenance_blocks(&Method::PUT, "/api/content/skills/x"));
        assert!(maintenance_blocks(&Method::POST, "/api/settings/backend/migrate"));
        assert!(maintenance_blocks(&Method::GET, "/auth/login"));
        assert!(maintenance_blocks(&Method::GET, "/auth/callback"));
        assert!(!maintenance_blocks(&Method::GET, "/api/student/home"));
        assert!(!maintenance_blocks(&Method::GET, "/api/settings/backend"));
        assert!(!maintenance_blocks(&Method::HEAD, "/api/health"));
    }

    fn temp_sqlite(name: &str) -> (String, Target) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "basecamp-backend-test-{}-{name}-{n}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let target = target_from_url(&url).unwrap();
        (url, target)
    }

    async fn seeded_source() -> (Pool, Target) {
        let (url, current) = temp_sqlite("source");
        let pool = crate::db::connect_url(
            &url,
            Backend::Sqlite,
            true,
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        // One row (or a few) in every durable table + ephemeral
        // rows that must NOT travel.
        for sql in [
            "INSERT INTO app_users (sub, username, display_name, roles_json, first_seen_at, last_login_at) VALUES ('parent-1', 'travis', 'Travis', '[\"parent\"]', 1, 2)",
            "INSERT INTO profiles (janus_sub, display_name, kind, pin_hash, created_at) VALUES ('student-1', 'Kid', 'student', 'argon2-hash', 1)",
            "INSERT INTO parent_links (parent_sub, student_id) VALUES ('parent-1', 1)",
            "INSERT INTO teacher_links (teacher_sub, student_id, class_name) VALUES ('teacher-1', 1, 'Demo Class')",
            "INSERT INTO skills (slug, name, subject, strand, grade, expectation, template) VALUES ('number-bonds-20', 'Number bonds', 'mathematics', 'Number', 2, 'B2.1', 'choice')",
            "INSERT INTO words (word, level, kind) VALUES ('because', 3, 'sight')",
            "INSERT INTO attempts (student_id, skill, template, first_try_correct, final_correct, ms, created_at) VALUES (1, 'number-bonds-20', 'choice', 1, 1, 4200, 10)",
            "INSERT INTO mastery (student_id, skill, state, attempts, first_correct, best_accuracy, last_at) VALUES (1, 'number-bonds-20', 'practising', 10, 8, 0.8, 10)",
            "INSERT INTO sets_completed (student_id, skill, subject, items, accuracy, avg_ms, coins, credit_minutes, created_at, day) VALUES (1, 'number-bonds-20', 'mathematics', 10, 0.8, 4200, 16, 12.5, 10, '2026-12-24')",
            "INSERT INTO badges (student_id, skill, awarded_at) VALUES (1, 'counting-20', 9)",
            "INSERT INTO goals (student_id, minutes_math, minutes_language, days_per_week) VALUES (1, 15, 15, 5)",
            "INSERT INTO recommendations (student_id, skill, by_sub, note, created_at) VALUES (1, 'number-bonds-20', 'parent-1', 'warm up', 10)",
            "INSERT INTO rewards (parent_sub, student_id, name, price, created_at) VALUES ('parent-1', 1, 'Pick Friday movie', 100, 10)",
            "INSERT INTO redemptions (reward_id, student_id, name, price, status, created_at) VALUES (1, 1, 'Pick Friday movie', 100, 'pending', 11)",
            "INSERT INTO ledger (student_id, delta, reason, ref, created_at) VALUES (1, 16, 'Set: Number bonds', 'number-bonds-20', 10)",
            "INSERT INTO ledger (student_id, delta, reason, ref, created_at) VALUES (1, -100, 'Store: Pick Friday movie', '1', 11)",
            "INSERT INTO module_best (student_id, skill, best_accuracy, best_avg_ms, coins_paid) VALUES (1, 'number-bonds-20', 0.8, 4200, 16)",
            "INSERT INTO plan_days (student_id, day, completed) VALUES (1, '2026-12-24', 1)",
            "INSERT INTO notifications (sub, text, created_at) VALUES ('parent-1', 'time to pay up', 11)",
            "INSERT INTO settings (key, value) VALUES ('item_secret', 'shh')",
            "INSERT INTO sessions (token_hash, sub, profile_id, auth_method, roles_json, csrf_hash, created_at, expires_at, last_seen_at) VALUES ('h', 'student-1', 1, 'pin', '[\"student\"]', 'c', 1, 9999999999, 1)",
            "INSERT INTO auth_flows (state_hash, nonce, code_verifier, created_at, expires_at) VALUES ('s', 'n', 'v', 1, 9999999999)",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        (pool, current)
    }

    #[tokio::test]
    async fn migrate_sqlite_to_sqlite_copies_durable_excludes_ephemeral() {
        let (source, current) = seeded_source().await;
        let (_url, target) = temp_sqlite("target");
        let probe = test_connect(&target).await.unwrap();
        assert!(probe.non_empty_reason.is_none());
        let report = migrate(&source, &current, &target, false).await.unwrap();
        assert_eq!(report.counts.len(), TABLES.len());
        let count = |name: &str| {
            report.counts.iter().find(|c| c.table == name).unwrap().rows
        };
        assert_eq!(count("profiles"), 1);
        assert_eq!(count("ledger"), 2);
        assert_eq!(count("settings"), 1);

        let pool = crate::db::connect_url(
            &target.url,
            Backend::Sqlite,
            false,
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        // Ephemeral state stayed behind.
        for table in ["sessions", "auth_flows"] {
            let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "{table} must not migrate");
        }
        // Values survive exactly: REALs, the quoted `ref` column,
        // and the PIN hash (PIN login keeps working after a move).
        let (accuracy, credit): (f64, f64) = sqlx::query_as(
            "SELECT accuracy, credit_minutes FROM sets_completed WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((accuracy, credit), (0.8, 12.5));
        let pin_hash: Option<String> =
            sqlx::query_scalar("SELECT pin_hash FROM profiles WHERE id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(pin_hash.as_deref(), Some("argon2-hash"));
        let balance: i64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(delta), 0) AS BIGINT) FROM ledger WHERE student_id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(balance, -84);
        // Ids preserved: next insert continues past them.
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO profiles (janus_sub, display_name, kind, created_at) \
             VALUES ('student-2', 'Kid Two', 'student', 2) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(id, 2);
        pool.close().await;

        // Probe now reports the non-empty target before Migrate.
        let probe = test_connect(&target).await.unwrap();
        assert!(probe.non_empty_reason.is_some(), "{probe:?}");
        // Migrating into it is refused without wipe, and allowed
        // (destructively) with it.
        let refused = migrate(&source, &current, &target, false).await;
        assert!(refused.is_err());
        assert!(refused.unwrap_err().message.contains("non-empty"));
        let wiped = migrate(&source, &current, &target, true).await.unwrap();
        assert_eq!(
            wiped.counts.iter().find(|c| c.table == "ledger").unwrap().rows,
            2
        );
        // Target == current is refused outright.
        assert!(migrate(&source, &current, &current, true).await.is_err());
    }

    #[tokio::test]
    async fn migrate_refuses_unknown_tables_without_wipe() {
        let (source, current) = seeded_source().await;
        let (_url, target) = temp_sqlite("foreign");
        let pool = crate::db::connect_url(
            &target.url,
            Backend::Sqlite,
            false,
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        sqlx::query("CREATE TABLE somebody_elses (id INTEGER)")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        let err = migrate(&source, &current, &target, false).await.unwrap_err();
        assert!(err.message.contains("does not own"), "{}", err.message);
    }

    #[test]
    fn same_database_normalizes_aliases() {
        // Omitted :5432, host case, localhost spellings (including
        // host.docker.internal, the host from the container's
        // seat) and blank schema vs explicit public are all the
        // same database.
        let current =
            target_from_url_schema("postgres://basecamp@LOCALHOST/app_dev", "").unwrap();
        for host in ["127.0.0.1", "localhost", "host.docker.internal"] {
            let target = target_from_form(
                "postgres", host, 5432, "app_dev", "someone_else", "p", "", "public",
            )
            .unwrap_or_else(|e| panic!("{host}: {e}"));
            assert!(same_database(&current, &target), "{host} must alias localhost");
        }
        // ::1 arrives via URL (the form's host field rejects
        // colons), and still aliases localhost.
        let v6 = target_from_url_schema("postgres://basecamp@[::1]/app_dev", "").unwrap();
        assert!(same_database(&current, &v6));
        // A different schema, database, port or host is different.
        let other_schema = target_from_form(
            "postgres", "localhost", 5432, "app_dev", "basecamp", "p", "", "basecamp",
        )
        .unwrap();
        assert!(!same_database(&current, &other_schema));
        let other_db = target_from_form(
            "postgres", "localhost", 5432, "other_db", "basecamp", "p", "", "",
        )
        .unwrap();
        assert!(!same_database(&current, &other_db));
        let other_port = target_from_form(
            "postgres", "host.docker.internal", 5433, "app_dev", "basecamp", "p", "", "",
        )
        .unwrap();
        assert!(!same_database(&current, &other_port));
        // SQLite: the same file spelled through `./` is the same.
        let (_url, sqlite_current) = temp_sqlite("alias");
        let path = std::path::Path::new(&sqlite_current.database);
        let alias = format!(
            "{}/./{}",
            path.parent().unwrap().display(),
            path.file_name().unwrap().to_string_lossy()
        );
        let sqlite_target =
            target_from_form("sqlite", "", 0, "", "", "", &alias, "").unwrap();
        assert!(same_database(&sqlite_current, &sqlite_target));
        let (_url2, sqlite_other) = temp_sqlite("alias-other");
        assert!(!same_database(&sqlite_current, &sqlite_other));
    }

    #[tokio::test]
    async fn source_read_failure_never_wipes_target() {
        // Regression shape from the siblings: migrate() must read
        // the source fully before wiping/refusing the target, so
        // a source-read failure after a confirmed wipe cannot
        // destroy the target for nothing — and, if the target
        // aliased the source, the only copy.
        let (empty_url, empty_current) = temp_sqlite("broken-source");
        let empty = crate::db::connect_url(
            &empty_url,
            Backend::Sqlite,
            false, // no migrations: every source table is missing
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        let (_turl, target) = temp_sqlite("wipe-victim");
        let pool = crate::db::connect_url(
            &target.url,
            Backend::Sqlite,
            true,
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO skills (slug, name, subject, strand, grade, expectation, template) VALUES ('keep', 'Keep me', 'mathematics', 'Number', 1, 'B1', 'choice')").execute(&pool).await.unwrap();
        pool.close().await;

        let err = migrate(&empty, &empty_current, &target, true).await.unwrap_err();
        assert!(err.message.contains("reading source"), "{}", err.message);

        // The wipe never happened: sentinel row still there.
        let pool = crate::db::connect_url(
            &target.url,
            Backend::Sqlite,
            false,
            Duration::from_secs(5),
            "",
        )
        .await
        .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skills WHERE slug = 'keep'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1, "target must survive a source-read failure");
        pool.close().await;
    }
}
