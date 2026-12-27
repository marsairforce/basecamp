//! Classrooms, parent/student associations, and invites.
//!
//! Two workflows (Travis, 2026-12-24):
//! A) Teacher: creates classrooms, roster students, links parents
//!    so a parent logging in sees their child.
//! B) Parent: creates/invites their own children, outside any
//!    teacher supervision.
//!
//! Adding a person has three paths everywhere: pick a known
//! Janus user, name a Janus username, or invite by email. An
//! invite is a pending association (role + student/classroom
//! intent) claimed on first Janus login by verified-email match,
//! username match, or the unguessable token in the invite link.
//! Janus today has no self-signup and no provisioning/grant API
//! (Phase 2 design only), so Basecamp cannot create the Janus
//! account or grant the role: claiming applies the local
//! association, and an admin grants the role in Janus. Basecamp
//! sends no email (no SMTP path); the inviter copies the link.

use crate::auth::{self, CurrentUser};
use crate::{db_err, err, hash_pin, ApiResult, AppState};
use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;

pub const INVITE_TTL_SECS: i64 = 14 * 24 * 3600;

fn is_site(u: &CurrentUser) -> bool { u.has(auth::ROLE_SITE) }
fn is_teacher(u: &CurrentUser) -> bool { u.has(auth::ROLE_TEACHER) || is_site(u) || u.has(auth::ROLE_BOARD) || u.has(auth::ROLE_SCHOOL) }
fn is_parent(u: &CurrentUser) -> bool { u.has(auth::ROLE_PARENT) || is_site(u) }

async fn linked(pool: &crate::db::Pool, table: &str, col: &str, sub: &str, student_id: i64) -> bool {
    sqlx::query_scalar::<_, i64>(&format!(
        "SELECT COUNT(*) FROM {table} WHERE {col} = $1 AND student_id = $2"))
        .bind(sub).bind(student_id).fetch_one(pool).await.unwrap_or(0) > 0
}

/// May this user manage associations for this student?
/// Site admin: all. Parent: own linked children. Teacher: roster
/// (teacher_links) or a student in one of their classrooms.
async fn can_manage_student(st: &AppState, u: &CurrentUser, student_id: i64) -> bool {
    if is_site(u) { return true; }
    if u.has(auth::ROLE_PARENT)
        && linked(&st.pool, "parent_links", "parent_sub", &u.sub, student_id).await {
        return true;
    }
    if is_taxonomy_admin(u) {
        let schools = school_scope(&st.pool, u).await;
        if !schools.is_empty() {
            let rows: Vec<i64> = sqlx::query_scalar(
                "SELECT c.school_id FROM classroom_students cs \
                 JOIN classrooms c ON c.id = cs.classroom_id \
                 WHERE cs.student_id = $1")
                .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
            if rows.iter().any(|id| schools.contains(id)) { return true; }
        }
    }
    if u.has(auth::ROLE_TEACHER) {
        if linked(&st.pool, "teacher_links", "teacher_sub", &u.sub, student_id).await {
            return true;
        }
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM classroom_students cs \
             JOIN classrooms c ON c.id = cs.classroom_id \
             WHERE c.teacher_sub = $1 AND cs.student_id = $2")
            .bind(&u.sub).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
        if n > 0 { return true; }
    }
    false
}

pub struct ClassroomRow {
    name: String,
    teacher_sub: String,
    description: String,
    google_classroom_url: String,
    floor: String,
    room_number: String,
    school_year_id: i64,
    school_year_label: String,
    status: String,
    school_id: i64,
    school_name: String,
    board_id: i64,
    board_name: String,
}

async fn own_classroom(st: &AppState, u: &CurrentUser, id: i64) -> Option<ClassroomRow> {
    let row: Option<(String, String, String, String, String, String, i64, String, String, i64, String, i64, String)> =
        sqlx::query_as(
        "SELECT c.name, c.teacher_sub, c.description, c.google_classroom_url, \
         c.floor, c.room_number, c.school_year_id, COALESCE(y.label, ''), c.status, \
         c.school_id, COALESCE(s.name, ''), COALESCE(s.board_id, 0), COALESCE(b.name, '') \
         FROM classrooms c LEFT JOIN school_years y ON y.id = c.school_year_id \
         LEFT JOIN schools s ON s.id = c.school_id \
         LEFT JOIN school_boards b ON b.id = s.board_id \
         WHERE c.id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let (name, teacher_sub, description, google_classroom_url, floor,
         room_number, school_year_id, school_year_label, status,
         school_id, school_name, board_id, board_name) = row?;
    // Own classroom, site admin, or taxonomy admin whose scope
    // covers the classroom's school (board via its schools).
    if is_site(u) || teacher_sub == u.sub
        || (school_id > 0 && can_admin_school(st, u, school_id).await) {
        Some(ClassroomRow { name, teacher_sub, description,
            google_classroom_url, floor, room_number,
            school_year_id, school_year_label, status,
            school_id, school_name, board_id, board_name })
    } else { None }
}

fn check_open(room: &ClassroomRow) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if room.status == "closed" {
        Err(err(StatusCode::CONFLICT,
            "this classroom is closed (complete) — reopen it to make changes"))
    } else { Ok(()) }
}

/// A classroom link is rendered as an <a href> in the teacher
/// view, so only http(s) URLs with a host are stored — no
/// javascript:/data: surprises from a pasted field.
fn valid_classroom_url(url: &str) -> bool {
    if url.is_empty() { return true; }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) { return false; }
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(r) => !r.is_empty() && !r.starts_with('/') && r.contains('.'),
        None => false,
    }
}


// ---------- school boards, schools, scoped admins ----------
//
// Taxonomy: school board -> school -> classroom (school year +
// teacher + school; board derived via the school, never stored
// on the classroom). Roles board_admin / school_admin are Janus
// grants; scope side tables keyed by sub say which board/school
// the grant covers. Site admin assigns scope. A scope row may
// name a not-yet-seen Janus username as `pending-username:<name>`
// (invite-style: set it up before first login); the OIDC
// callback rebinds it to the real sub.

fn is_board_admin(u: &CurrentUser) -> bool { u.has(auth::ROLE_BOARD) }
fn is_school_admin(u: &CurrentUser) -> bool { u.has(auth::ROLE_SCHOOL) }
fn is_taxonomy_admin(u: &CurrentUser) -> bool {
    is_site(u) || is_board_admin(u) || is_school_admin(u)
}

async fn board_scope(pool: &crate::db::Pool, u: &CurrentUser) -> Vec<i64> {
    if is_site(u) {
        return sqlx::query_scalar("SELECT id FROM school_boards")
            .fetch_all(pool).await.unwrap_or_default();
    }
    if !is_board_admin(u) { return Vec::new(); }
    sqlx::query_scalar("SELECT board_id FROM board_admin_boards WHERE sub = $1")
        .bind(&u.sub).fetch_all(pool).await.unwrap_or_default()
}

/// Schools the caller administers: site = all, board admin =
/// schools in their boards, school admin = their scope rows.
async fn school_scope(pool: &crate::db::Pool, u: &CurrentUser) -> Vec<i64> {
    if is_site(u) {
        return sqlx::query_scalar("SELECT id FROM schools")
            .fetch_all(pool).await.unwrap_or_default();
    }
    let mut out: Vec<i64> = Vec::new();
    if is_school_admin(u) {
        out.extend(sqlx::query_scalar::<_, i64>(
            "SELECT school_id FROM school_admin_schools WHERE sub = $1")
            .bind(&u.sub).fetch_all(pool).await.unwrap_or_default());
    }
    if is_board_admin(u) {
        out.extend(sqlx::query_scalar::<_, i64>(
            "SELECT s.id FROM schools s JOIN board_admin_boards b \
             ON b.board_id = s.board_id WHERE b.sub = $1")
            .bind(&u.sub).fetch_all(pool).await.unwrap_or_default());
    }
    out.sort_unstable();
    out.dedup();
    out
}

async fn can_admin_board(st: &AppState, u: &CurrentUser, board_id: i64) -> bool {
    is_site(u) || board_scope(&st.pool, u).await.contains(&board_id)
}
async fn can_admin_school(st: &AppState, u: &CurrentUser, school_id: i64) -> bool {
    is_site(u) || school_scope(&st.pool, u).await.contains(&school_id)
}

async fn teacher_school_ids(pool: &crate::db::Pool, sub: &str) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT school_id FROM teacher_schools WHERE teacher_sub = $1 \
         ORDER BY is_primary DESC, school_id")
        .bind(sub).fetch_all(pool).await.unwrap_or_default()
}

/// Resolve a person reference: explicit sub wins, else username
/// via app_users, else a pending-username placeholder claimed
/// at that user's first Janus login.
async fn resolve_person(pool: &crate::db::Pool, sub: &str, username: &str)
    -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    let sub = sub.trim();
    if !sub.is_empty() { return Ok(sub.to_string()); }
    let username = username.trim();
    if username.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST,
            "pick a known user or give a Janus username"));
    }
    let found: Option<String> = sqlx::query_scalar(
        "SELECT sub FROM app_users WHERE lower(username) = lower($1)")
        .bind(username).fetch_optional(pool).await.ok().flatten();
    Ok(found.unwrap_or_else(|| format!("pending-username:{}", username.to_lowercase())))
}

/// Rebind pending-username scope/membership rows to the real
/// sub at first Janus login. Called from the OIDC callback.
pub async fn claim_pending_scopes(pool: &crate::db::Pool, sub: &str, username: &str) {
    if username.trim().is_empty() { return; }
    let pending = format!("pending-username:{}", username.trim().to_lowercase());
    for (table, col, key) in [
        ("teacher_schools", "teacher_sub", "school_id"),
        ("board_admin_boards", "sub", "board_id"),
        ("school_admin_schools", "sub", "school_id"),
    ] {
        let rows: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT {key} FROM {table} WHERE {col} = $1"))
            .bind(&pending).fetch_all(pool).await.unwrap_or_default();
        for id in rows {
            // Move, tolerating an existing row for the real sub.
            let _ = sqlx::query(&format!(
                "DELETE FROM {table} WHERE {col} = $1 AND {key} = $2"))
                .bind(&pending).bind(id).execute(pool).await;
            let extra = if table == "teacher_schools" { ", is_primary" } else { "" };
            let extra_val = if table == "teacher_schools" { ", 0" } else { "" };
            let _ = sqlx::query(&format!(
                "INSERT INTO {table} ({col}, {key}{extra}) VALUES ($1, $2{extra_val}) \
                 ON CONFLICT({col}, {key}) DO NOTHING"))
                .bind(sub).bind(id).execute(pool).await;
        }
    }
}


/// Tombstone fields shared by boards and schools (2026-12-26):
/// name + slug, description, city/address, phone, email,
/// website. Slug: lowercase-hyphen, unique (boards globally,
/// schools within their board), auto-derived from the name
/// when left blank; an explicitly typed slug that collides is
/// a 409, a derived one gets -2, -3, ... until free.
fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').chars().take(64).collect::<String>();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "unnamed".to_string() } else { out }
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty() && slug.len() <= 64
        && !slug.starts_with('-') && !slug.ends_with('-')
        && !slug.contains("--")
        && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_email(email: &str) -> bool {
    if email.is_empty() { return true; }
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) { return false; }
    match email.split_once('@') {
        Some((local, domain)) => !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.') && !domain.ends_with('.'),
        None => false,
    }
}

/// Website: blank, http(s) URL, or a bare domain (stored with
/// https:// prepended so links render correctly).
fn normalize_website(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() { return Some(String::new()); }
    if valid_classroom_url(url) { return Some(url.to_string()); }
    let bare = format!("https://{url}");
    if valid_classroom_url(&bare) { Some(bare) } else { None }
}

fn valid_phone(phone: &str) -> bool {
    phone.len() <= 32 && phone.chars().all(|c|
        c.is_ascii_digit() || matches!(c, '+' | '(' | ')' | '-' | '.' | ' ' | 'x' | 'X'))
}

#[derive(Deserialize, Default)]
pub struct Tombstone {
    #[serde(default)] slug: String,
    #[serde(default)] description: String,
    #[serde(default)] city: String,
    #[serde(default)] address: String,
    #[serde(default)] phone: String,
    #[serde(default)] email: String,
    #[serde(default)] website: String,
}

/// Validate + trim contact fields; returns normalized website.
fn check_tombstone(t: &Tombstone) -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    if !valid_email(t.email.trim()) {
        return Err(err(StatusCode::BAD_REQUEST, "email does not look like an email address"));
    }
    if !valid_phone(t.phone.trim()) {
        return Err(err(StatusCode::BAD_REQUEST, "phone has characters a phone number should not"));
    }
    normalize_website(&t.website)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "website must be a domain or http(s) URL"))
}

/// Resolve the slug to store. `taken` checks a candidate
/// against other rows (excluding self on update).
async fn resolve_slug<F, Fut>(name: &str, requested: &str, taken: F)
    -> Result<String, (StatusCode, Json<serde_json::Value>)>
where F: Fn(String) -> Fut, Fut: std::future::Future<Output = bool> {
    let requested = requested.trim().to_lowercase();
    if !requested.is_empty() {
        if !valid_slug(&requested) {
            return Err(err(StatusCode::BAD_REQUEST,
                "slug must be lowercase letters, digits and single hyphens"));
        }
        if taken(requested.clone()).await {
            return Err(err(StatusCode::CONFLICT, "that slug is already in use"));
        }
        return Ok(requested);
    }
    let base = slugify(name);
    if !taken(base.clone()).await { return Ok(base); }
    for n in 2..1000 {
        let cand = format!("{}-{}", &base[..base.len().min(60)], n);
        if !taken(cand.clone()).await { return Ok(cand); }
    }
    Err(err(StatusCode::CONFLICT, "could not derive a free slug from that name"))
}

async fn board_slug_taken(pool: &crate::db::Pool, slug: String, exclude: i64) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM school_boards WHERE slug = $1 AND id <> $2")
        .bind(slug).bind(exclude).fetch_one(pool).await.unwrap_or(0) > 0
}
async fn school_slug_taken(pool: &crate::db::Pool, board_id: i64, slug: String, exclude: i64) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM schools WHERE board_id = $1 AND slug = $2 AND id <> $3")
        .bind(board_id).bind(slug).bind(exclude).fetch_one(pool).await.unwrap_or(0) > 0
}

/// Backfill slugs for rows created before migration 010
/// (OCDSB, Default School Board/School) — derived from name,
/// deduped in id order. Idempotent: only blank slugs touched.
async fn backfill_slugs(pool: &crate::db::Pool) {
    let boards: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM school_boards WHERE slug = '' ORDER BY id")
        .fetch_all(pool).await.unwrap_or_default();
    for (id, name) in boards {
        if let Ok(slug) = resolve_slug(&name, "", |c| board_slug_taken(pool, c, id)).await {
            let _ = sqlx::query("UPDATE school_boards SET slug = $1 WHERE id = $2")
                .bind(slug).bind(id).execute(pool).await;
        }
    }
    let schools: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, board_id, name FROM schools WHERE slug = '' ORDER BY id")
        .fetch_all(pool).await.unwrap_or_default();
    for (id, board_id, name) in schools {
        if let Ok(slug) = resolve_slug(&name, "",
            |c| school_slug_taken(pool, board_id, c, id)).await {
            let _ = sqlx::query("UPDATE schools SET slug = $1 WHERE id = $2")
                .bind(slug).bind(id).execute(pool).await;
        }
    }
}

/// Idempotent default board/school so existing classrooms (R4A)
/// adopt a home and the standalone demo teacher has a school.
/// Seeded at startup like the school year, not in migration,
/// so a wizard target schema stays empty.
pub async fn ensure_default_taxonomy(pool: &crate::db::Pool, standalone: bool) {
    backfill_slugs(pool).await;
    let board_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM school_boards ORDER BY id LIMIT 1")
        .fetch_optional(pool).await.ok().flatten();
    let board_id = match board_id {
        Some(id) => id,
        None => match sqlx::query_scalar::<_, i64>(
            "INSERT INTO school_boards (name, slug, created_at) VALUES ('Default School Board', 'default-school-board', $1) \
             RETURNING id").bind(auth::now()).fetch_one(pool).await {
            Ok(id) => id,
            Err(_) => return,
        },
    };
    let school_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM schools ORDER BY id LIMIT 1")
        .fetch_optional(pool).await.ok().flatten();
    let school_id = match school_id {
        Some(id) => id,
        None => match sqlx::query_scalar::<_, i64>(
            "INSERT INTO schools (board_id, name, slug, created_at) \
             VALUES ($1, 'Default School', 'default-school', $2) RETURNING id")
            .bind(board_id).bind(auth::now()).fetch_one(pool).await {
            Ok(id) => id,
            Err(_) => return,
        },
    };
    let _ = sqlx::query(
        "UPDATE classrooms SET school_id = $1 WHERE school_id = 0")
        .bind(school_id).execute(pool).await;
    if standalone {
        // Demo taxonomy admins + teacher membership, so every
        // role can be explored without Janus.
        for (sub, name, kind) in [
            ("demo-board", "Demo Board Admin", "board_admin"),
            ("demo-school", "Demo School Admin", "school_admin"),
        ] {
            let _ = sqlx::query(
                "INSERT INTO profiles (janus_sub, display_name, kind, created_at) \
                 SELECT $1, $2, $3, $4 WHERE NOT EXISTS \
                 (SELECT 1 FROM profiles WHERE janus_sub = $1)")
                .bind(sub).bind(name).bind(kind).bind(auth::now())
                .execute(pool).await;
        }
        let _ = sqlx::query(
            "INSERT INTO board_admin_boards (sub, board_id) VALUES ('demo-board', $1) \
             ON CONFLICT(sub, board_id) DO NOTHING")
            .bind(board_id).execute(pool).await;
        let _ = sqlx::query(
            "INSERT INTO school_admin_schools (sub, school_id) VALUES ('demo-school', $1) \
             ON CONFLICT(sub, school_id) DO NOTHING")
            .bind(school_id).execute(pool).await;
        let _ = sqlx::query(
            "INSERT INTO teacher_schools (teacher_sub, school_id, is_primary) \
             VALUES ('demo-teacher', $1, 1) \
             ON CONFLICT(teacher_sub, school_id) DO NOTHING")
            .bind(school_id).execute(pool).await;
    }
}

#[derive(Deserialize)]
pub struct BoardBody {
    name: String,
    #[serde(flatten)] tomb: Tombstone,
}

pub async fn list_boards(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    let scope = board_scope(&st.pool, &u).await;
    // School admins / teachers see the boards their schools sit
    // in (read-only context), never other boards.
    let mut visible = scope.clone();
    if !is_site(&u) {
        let mine = school_scope(&st.pool, &u).await;
        let mut member = teacher_school_ids(&st.pool, &u.sub).await;
        member.extend(mine);
        if !member.is_empty() {
            let marks = member.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let _ = marks; // portable SQL below avoids IN lists
            let rows: Vec<i64> = sqlx::query_scalar(
                "SELECT DISTINCT s.board_id FROM schools s \
                 LEFT JOIN teacher_schools ts ON ts.school_id = s.id AND ts.teacher_sub = $1 \
                 LEFT JOIN school_admin_schools sa ON sa.school_id = s.id AND sa.sub = $1 \
                 WHERE ts.teacher_sub IS NOT NULL OR sa.sub IS NOT NULL")
                .bind(&u.sub).fetch_all(&st.pool).await.unwrap_or_default();
            visible.extend(rows);
        }
    }
    visible.sort_unstable();
    visible.dedup();
    let rows: Vec<(i64, String, String, String, String, String, String, String, String, i64)> =
        sqlx::query_as(
        "SELECT b.id, b.name, b.slug, b.description, b.city, b.address, \
         b.phone, b.email, b.website, CAST(COUNT(s.id) AS BIGINT) \
         FROM school_boards b LEFT JOIN schools s ON s.board_id = b.id \
         GROUP BY b.id, b.name, b.slug, b.description, b.city, b.address, \
         b.phone, b.email, b.website ORDER BY b.name")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "boards": rows.into_iter()
        .filter(|r| visible.contains(&r.0))
        .map(|r| serde_json::json!({ "id": r.0, "name": r.1, "slug": r.2,
            "description": r.3, "city": r.4, "address": r.5, "phone": r.6,
            "email": r.7, "website": r.8,
            "school_count": r.9, "can_admin": is_site(&u) || scope.contains(&r.0) }))
        .collect::<Vec<_>>() })))
}

pub async fn create_board(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<BoardBody>) -> ApiResult {
    if !is_site(&u) {
        return Err(err(StatusCode::FORBIDDEN, "only site admin creates school boards"));
    }
    if b.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "board name is required"));
    }
    let website = check_tombstone(&b.tomb)?;
    let slug = resolve_slug(b.name.trim(), &b.tomb.slug,
        |c| board_slug_taken(&st.pool, c, 0)).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO school_boards (name, slug, description, city, address, \
         phone, email, website, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id")
        .bind(b.name.trim()).bind(slug).bind(b.tomb.description.trim())
        .bind(b.tomb.city.trim()).bind(b.tomb.address.trim())
        .bind(b.tomb.phone.trim()).bind(b.tomb.email.trim()).bind(website)
        .bind(auth::now())
        .fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_board(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<BoardBody>) -> ApiResult {
    if !can_admin_board(&st, &u, id).await {
        return Err(err(StatusCode::NOT_FOUND, "school board not found"));
    }
    if b.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "board name is required"));
    }
    let website = check_tombstone(&b.tomb)?;
    let slug = resolve_slug(b.name.trim(), &b.tomb.slug,
        |c| board_slug_taken(&st.pool, c, id)).await?;
    sqlx::query("UPDATE school_boards SET name = $1, slug = $2, description = $3, \
                 city = $4, address = $5, phone = $6, email = $7, website = $8 \
                 WHERE id = $9")
        .bind(b.name.trim()).bind(slug).bind(b.tomb.description.trim())
        .bind(b.tomb.city.trim()).bind(b.tomb.address.trim())
        .bind(b.tomb.phone.trim()).bind(b.tomb.email.trim()).bind(website)
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_board(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    if !is_site(&u) {
        return Err(err(StatusCode::FORBIDDEN, "only site admin deletes school boards"));
    }
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM schools WHERE board_id = $1")
        .bind(id).fetch_one(&st.pool).await.unwrap_or(0);
    if used > 0 {
        return Err(err(StatusCode::CONFLICT,
            "schools sit in this board — move or delete them first"));
    }
    let _ = sqlx::query("DELETE FROM board_admin_boards WHERE board_id = $1")
        .bind(id).execute(&st.pool).await;
    sqlx::query("DELETE FROM school_boards WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SchoolBody {
    board_id: i64,
    name: String,
    #[serde(flatten)] tomb: Tombstone,
}

pub async fn list_schools(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    let admin = school_scope(&st.pool, &u).await;
    let member = teacher_school_ids(&st.pool, &u.sub).await;
    let rows: Vec<(i64, i64, String, String, String, String, String, String,
                    String, String, i64, i64, String)> = sqlx::query_as(
        "SELECT s.id, s.board_id, s.name, s.city, s.address, b.name, \
         s.slug, s.description, s.phone, s.email, \
         CAST((SELECT COUNT(*) FROM classrooms c WHERE c.school_id = s.id) AS BIGINT), \
         CAST((SELECT COUNT(*) FROM teacher_schools ts WHERE ts.school_id = s.id) AS BIGINT), \
         s.website \
         FROM schools s JOIN school_boards b ON b.id = s.board_id ORDER BY b.name, s.name")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "schools": rows.into_iter()
        .filter(|r| is_site(&u) || admin.contains(&r.0) || member.contains(&r.0))
        .map(|r| serde_json::json!({ "id": r.0, "board_id": r.1, "name": r.2,
            "city": r.3, "address": r.4, "board_name": r.5,
            "slug": r.6, "description": r.7, "phone": r.8, "email": r.9,
            "website": r.12,
            "classroom_count": r.10, "teacher_count": r.11,
            "can_admin": is_site(&u) || admin.contains(&r.0),
            "is_member": member.contains(&r.0) }))
        .collect::<Vec<_>>() })))
}

fn check_school_body(b: &SchoolBody) -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    if b.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "school name is required"));
    }
    check_tombstone(&b.tomb)
}

pub async fn create_school(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<SchoolBody>) -> ApiResult {
    let website = check_school_body(&b)?;
    if !can_admin_board(&st, &u, b.board_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that school board"));
    }
    let slug = resolve_slug(b.name.trim(), &b.tomb.slug,
        |c| school_slug_taken(&st.pool, b.board_id, c, 0)).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO schools (board_id, name, city, address, slug, description, \
         phone, email, website, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id")
        .bind(b.board_id).bind(b.name.trim()).bind(b.tomb.city.trim())
        .bind(b.tomb.address.trim()).bind(slug).bind(b.tomb.description.trim())
        .bind(b.tomb.phone.trim()).bind(b.tomb.email.trim()).bind(website)
        .bind(auth::now())
        .fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_school(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<SchoolBody>) -> ApiResult {
    let website = check_school_body(&b)?;
    if !can_admin_school(&st, &u, id).await {
        return Err(err(StatusCode::NOT_FOUND, "school not found"));
    }
    // Moving a school to another board needs rights on both
    // sides (site, or board admin of source and destination).
    let current_board: Option<i64> = sqlx::query_scalar(
        "SELECT board_id FROM schools WHERE id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    if current_board != Some(b.board_id)
        && !(can_admin_board(&st, &u, current_board.unwrap_or(0)).await
             && can_admin_board(&st, &u, b.board_id).await) {
        return Err(err(StatusCode::FORBIDDEN,
            "moving a school between boards needs admin rights on both boards"));
    }
    let slug = resolve_slug(b.name.trim(), &b.tomb.slug,
        |c| school_slug_taken(&st.pool, b.board_id, c, id)).await?;
    sqlx::query("UPDATE schools SET board_id = $1, name = $2, city = $3, address = $4, \
                 slug = $5, description = $6, phone = $7, email = $8, website = $9 \
                 WHERE id = $10")
        .bind(b.board_id).bind(b.name.trim()).bind(b.tomb.city.trim())
        .bind(b.tomb.address.trim()).bind(slug).bind(b.tomb.description.trim())
        .bind(b.tomb.phone.trim()).bind(b.tomb.email.trim()).bind(website)
        .bind(id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_school(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    if !can_admin_school(&st, &u, id).await {
        return Err(err(StatusCode::NOT_FOUND, "school not found"));
    }
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM classrooms WHERE school_id = $1")
        .bind(id).fetch_one(&st.pool).await.unwrap_or(0);
    if used > 0 {
        return Err(err(StatusCode::CONFLICT,
            "classrooms sit in this school — move or delete them first"));
    }
    let _ = sqlx::query("DELETE FROM teacher_schools WHERE school_id = $1")
        .bind(id).execute(&st.pool).await;
    let _ = sqlx::query("DELETE FROM school_admin_schools WHERE school_id = $1")
        .bind(id).execute(&st.pool).await;
    sqlx::query("DELETE FROM schools WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Known users (for pickers) + current scope/membership rows
/// visible to the caller. Site admin sees all scope rows;
/// board/school admins see rows inside their scope.
pub async fn taxonomy_people(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    if !is_taxonomy_admin(&u) {
        return Err(err(StatusCode::FORBIDDEN, "admins only"));
    }
    let users: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT sub, username, display_name, roles_json FROM app_users \
         ORDER BY display_name, username")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let people: Vec<_> = users.into_iter().map(|r| serde_json::json!({
        "sub": r.0, "username": r.1, "display_name": r.2,
        "roles": auth::normalize_roles(
            &serde_json::from_str::<Vec<String>>(&r.3).unwrap_or_default()),
    })).collect();
    let boards = board_scope(&st.pool, &u).await;
    let schools = school_scope(&st.pool, &u).await;
    let memberships: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT teacher_sub, school_id, is_primary FROM teacher_schools \
         ORDER BY teacher_sub, school_id")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let board_scopes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT sub, board_id FROM board_admin_boards ORDER BY sub, board_id")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let school_scopes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT sub, school_id FROM school_admin_schools ORDER BY sub, school_id")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "people": people,
        "teacher_schools": memberships.into_iter()
            .filter(|r| is_site(&u) || schools.contains(&r.1))
            .map(|r| serde_json::json!({ "teacher_sub": r.0,
                "school_id": r.1, "is_primary": r.2 == 1 }))
            .collect::<Vec<_>>(),
        "board_admins": board_scopes.into_iter()
            .filter(|r| is_site(&u) || boards.contains(&r.1))
            .map(|r| serde_json::json!({ "sub": r.0, "board_id": r.1 }))
            .collect::<Vec<_>>(),
        "school_admins": school_scopes.into_iter()
            .filter(|r| is_site(&u) || schools.contains(&r.1))
            .map(|r| serde_json::json!({ "sub": r.0, "school_id": r.1 }))
            .collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct TeacherSchoolBody {
    #[serde(default)] teacher_sub: String,
    #[serde(default)] username: String,
    school_id: i64,
    #[serde(default)] is_primary: bool,
}

pub async fn add_teacher_school(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<TeacherSchoolBody>) -> ApiResult {
    if !can_admin_school(&st, &u, b.school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that school"));
    }
    let sub = resolve_person(&st.pool, &b.teacher_sub, &b.username).await?;
    if b.is_primary {
        let _ = sqlx::query(
            "UPDATE teacher_schools SET is_primary = 0 WHERE teacher_sub = $1")
            .bind(&sub).execute(&st.pool).await;
    }
    sqlx::query(
        "INSERT INTO teacher_schools (teacher_sub, school_id, is_primary) \
         VALUES ($1, $2, $3) ON CONFLICT(teacher_sub, school_id) \
         DO UPDATE SET is_primary = excluded.is_primary")
        .bind(&sub).bind(b.school_id).bind(b.is_primary as i64)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "teacher_sub": sub })))
}

pub async fn remove_teacher_school(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<TeacherSchoolBody>) -> ApiResult {
    if !can_admin_school(&st, &u, b.school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that school"));
    }
    sqlx::query("DELETE FROM teacher_schools WHERE teacher_sub = $1 AND school_id = $2")
        .bind(b.teacher_sub.trim()).bind(b.school_id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct AdminScopeBody {
    role: String, // board_admin | school_admin
    #[serde(default)] sub: String,
    #[serde(default)] username: String,
    #[serde(default)] board_id: i64,
    #[serde(default)] school_id: i64,
}

/// Who may assign/revoke a scope row? Site admin any scope;
/// a board admin may appoint/remove school admins for schools
/// in their own board (hiring a principal), but never board
/// admins and never outside their board. School admins cannot
/// widen anyone's reach. The Janus role grant itself stays a
/// Janus admin step; this row is the local scope.
async fn can_assign_admin_scope(st: &AppState, u: &CurrentUser,
    role: &str, school_id: i64) -> bool {
    if is_site(u) { return true; }
    role == "school_admin" && school_id > 0 && is_board_admin(u)
        && can_admin_school(st, u, school_id).await
}

pub async fn set_admin_scope(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<AdminScopeBody>) -> ApiResult {
    if !can_assign_admin_scope(&st, &u, &b.role, b.school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "only site admin assigns board admin scope; board admins assign school admins inside their board"));
    }
    let sub = resolve_person(&st.pool, &b.sub, &b.username).await?;
    match b.role.as_str() {
        "board_admin" if b.board_id > 0 => {
            sqlx::query("INSERT INTO board_admin_boards (sub, board_id) VALUES ($1, $2) \
                         ON CONFLICT(sub, board_id) DO NOTHING")
                .bind(&sub).bind(b.board_id).execute(&st.pool).await.map_err(db_err)?;
        }
        "school_admin" if b.school_id > 0 => {
            sqlx::query("INSERT INTO school_admin_schools (sub, school_id) VALUES ($1, $2) \
                         ON CONFLICT(sub, school_id) DO NOTHING")
                .bind(&sub).bind(b.school_id).execute(&st.pool).await.map_err(db_err)?;
        }
        _ => return Err(err(StatusCode::BAD_REQUEST,
            "role must be board_admin with board_id, or school_admin with school_id")),
    }
    Ok(Json(serde_json::json!({ "ok": true, "sub": sub })))
}

pub async fn remove_admin_scope(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<AdminScopeBody>) -> ApiResult {
    if !can_assign_admin_scope(&st, &u, &b.role, b.school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "only site admin assigns board admin scope; board admins assign school admins inside their board"));
    }
    match b.role.as_str() {
        "board_admin" => {
            sqlx::query("DELETE FROM board_admin_boards WHERE sub = $1 AND board_id = $2")
                .bind(b.sub.trim()).bind(b.board_id)
                .execute(&st.pool).await.map_err(db_err)?;
        }
        "school_admin" => {
            sqlx::query("DELETE FROM school_admin_schools WHERE sub = $1 AND school_id = $2")
                .bind(b.sub.trim()).bind(b.school_id)
                .execute(&st.pool).await.map_err(db_err)?;
        }
        _ => return Err(err(StatusCode::BAD_REQUEST, "unknown admin role")),
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Teacher's own schools (profile + classroom school picker).
pub async fn my_schools(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    let admin = school_scope(&st.pool, &u).await;
    let member = teacher_school_ids(&st.pool, &u.sub).await;
    let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT s.id, s.name, b.name, \
         CAST(COALESCE(ts.is_primary, 0) AS BIGINT) FROM schools s \
         JOIN school_boards b ON b.id = s.board_id \
         LEFT JOIN teacher_schools ts ON ts.school_id = s.id AND ts.teacher_sub = $1 \
         ORDER BY ts.is_primary DESC, s.name")
        .bind(&u.sub).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "schools": rows.into_iter()
        .filter(|r| is_site(&u) || admin.contains(&r.0) || member.contains(&r.0))
        .map(|r| serde_json::json!({ "id": r.0, "name": r.1, "board_name": r.2,
            "is_primary": r.3 == 1, "can_admin": is_site(&u) || admin.contains(&r.0) }))
        .collect::<Vec<_>>() })))
}


// ---------- school years (site admin sets up, teacher picks) ----------

/// Label is YYYY-YYYY with consecutive years; dates ISO and
/// start before end. Pure, so the rules are unit-tested.
fn valid_school_year(label: &str, starts_on: &str, ends_on: &str) -> bool {
    let parts: Vec<&str> = label.split('-').collect();
    if parts.len() != 2 { return false; }
    let (Ok(a), Ok(b)) = (parts[0].parse::<i64>(), parts[1].parse::<i64>())
        else { return false };
    if parts[0].len() != 4 || parts[1].len() != 4 || b != a + 1 { return false; }
    let date_ok = |d: &str| d.len() == 10
        && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-'
        && d.chars().filter(|c| *c != '-').all(|c| c.is_ascii_digit());
    date_ok(starts_on) && date_ok(ends_on) && starts_on < ends_on
}

#[derive(Deserialize)]
pub struct SchoolYearBody {
    label: String,
    starts_on: String,
    ends_on: String,
}

pub async fn list_school_years(State(st): State<AppState>) -> ApiResult {
    let rows: Vec<(i64, String, String, String, i64)> = sqlx::query_as(
        "SELECT y.id, y.label, y.starts_on, y.ends_on, CAST(COUNT(c.id) AS BIGINT) \
         FROM school_years y LEFT JOIN classrooms c ON c.school_year_id = y.id \
         GROUP BY y.id, y.label, y.starts_on, y.ends_on ORDER BY y.label DESC",
    ).fetch_all(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "school_years": rows.iter().map(|r| serde_json::json!({
        "id": r.0, "label": r.1, "starts_on": r.2, "ends_on": r.3,
        "classroom_count": r.4 })).collect::<Vec<_>>() })))
}

fn check_year_body(b: &SchoolYearBody) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if valid_school_year(b.label.trim(), b.starts_on.trim(), b.ends_on.trim()) {
        Ok(())
    } else {
        Err(err(StatusCode::BAD_REQUEST,
            "school year needs a label like 2026-2027 and start/end dates (start first)"))
    }
}

pub async fn create_school_year(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<SchoolYearBody>) -> ApiResult {
    if !is_site(&u) { return Err(err(StatusCode::FORBIDDEN, "only site admin sets up school years")); }
    check_year_body(&b)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO school_years (label, starts_on, ends_on, created_at) \
         VALUES ($1, $2, $3, $4) RETURNING id")
        .bind(b.label.trim()).bind(b.starts_on.trim()).bind(b.ends_on.trim())
        .bind(auth::now()).fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_school_year(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<SchoolYearBody>) -> ApiResult {
    if !is_site(&u) { return Err(err(StatusCode::FORBIDDEN, "only site admin sets up school years")); }
    check_year_body(&b)?;
    let done = sqlx::query(
        "UPDATE school_years SET label = $1, starts_on = $2, ends_on = $3 WHERE id = $4")
        .bind(b.label.trim()).bind(b.starts_on.trim()).bind(b.ends_on.trim()).bind(id)
        .execute(&st.pool).await.map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "school year not found"));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_school_year(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    if !is_site(&u) { return Err(err(StatusCode::FORBIDDEN, "only site admin sets up school years")); }
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM classrooms WHERE school_year_id = $1")
        .bind(id).fetch_one(&st.pool).await.unwrap_or(0);
    if used > 0 {
        return Err(err(StatusCode::CONFLICT,
            "classrooms use this school year — move them first"));
    }
    sqlx::query("DELETE FROM school_years WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------- classrooms ----------

pub async fn list_classrooms(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    // Visible: own classrooms, plus classrooms in schools the
    // caller administers (board admin via their boards' schools,
    // school admin via scope rows), site admin all.
    let admin_schools = school_scope(&st.pool, &u).await;
    type Row = (i64, String, i64, String, String, String, String, i64, String, String,
                i64, String, i64, String, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.name, COUNT(cs.student_id), c.description, \
         c.google_classroom_url, c.floor, c.room_number, c.school_year_id, \
         COALESCE(y.label, ''), c.status, c.school_id, COALESCE(s.name, ''), \
         COALESCE(s.board_id, 0), COALESCE(b.name, ''), c.teacher_sub \
         FROM classrooms c \
         LEFT JOIN classroom_students cs ON cs.classroom_id = c.id \
         LEFT JOIN school_years y ON y.id = c.school_year_id \
         LEFT JOIN schools s ON s.id = c.school_id \
         LEFT JOIN school_boards b ON b.id = s.board_id \
         GROUP BY c.id, c.name, c.description, c.google_classroom_url, c.floor, \
         c.room_number, c.school_year_id, y.label, c.status, c.school_id, \
         s.name, s.board_id, b.name, c.teacher_sub \
         ORDER BY y.label DESC, b.name, s.name, c.name")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "classrooms": rows.into_iter()
        .filter(|r| is_site(&u) || r.14 == u.sub || admin_schools.contains(&r.10))
        .map(|r| serde_json::json!({
            "id": r.0, "name": r.1, "student_count": r.2, "description": r.3,
            "google_classroom_url": r.4, "floor": r.5, "room_number": r.6,
            "school_year_id": r.7, "school_year_label": r.8, "status": r.9,
            "school_id": r.10, "school_name": r.11, "board_id": r.12,
            "board_name": r.13, "teacher_sub": r.14,
        })).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct ClassroomBody {
    name: String,
    #[serde(default)] description: String,
    #[serde(default)] google_classroom_url: String,
    #[serde(default)] floor: String,
    #[serde(default)] room_number: String,
    #[serde(default)] school_year_id: i64,
    #[serde(default)] school_id: i64,
    /// Taxonomy admins creating a classroom for a teacher in
    /// their school; empty = the caller is the teacher.
    #[serde(default)] teacher_sub: String,
}

/// Resolve + authorize the classroom's school: explicit picker
/// wins; otherwise the teacher's primary school; otherwise the
/// seeded default. A teacher may only pick a school they belong
/// to (site/taxonomy admins: schools in their scope).
async fn resolve_classroom_school(st: &AppState, u: &CurrentUser,
    b: &ClassroomBody, teacher_sub: &str) -> Result<i64, (StatusCode, Json<serde_json::Value>)> {
    if b.school_id > 0 {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM schools WHERE id = $1")
            .bind(b.school_id).fetch_one(&st.pool).await.unwrap_or(0);
        if exists == 0 {
            return Err(err(StatusCode::BAD_REQUEST, "pick a school for this classroom"));
        }
        let member = teacher_school_ids(&st.pool, teacher_sub).await.contains(&b.school_id);
        if is_site(u) || can_admin_school(st, u, b.school_id).await || member {
            return Ok(b.school_id);
        }
        return Err(err(StatusCode::FORBIDDEN,
            "that school is not one of yours — ask an admin to add you to it"));
    }
    let mine = teacher_school_ids(&st.pool, teacher_sub).await;
    if let Some(first) = mine.first() { return Ok(*first); }
    let fallback: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM schools ORDER BY id LIMIT 1")
        .fetch_optional(&st.pool).await.ok().flatten();
    fallback.ok_or_else(|| err(StatusCode::BAD_REQUEST,
        "no school exists yet — a site admin sets up boards and schools first"))
}

async fn check_classroom_body(st: &AppState, b: &ClassroomBody)
    -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if b.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "classroom name is required"));
    }
    // Every classroom belongs to a school year (picker in UI).
    let year_ok: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM school_years WHERE id = $1")
        .bind(b.school_year_id).fetch_one(&st.pool).await.unwrap_or(0);
    if year_ok == 0 {
        return Err(err(StatusCode::BAD_REQUEST,
            "pick a school year for this classroom"));
    }
    if !valid_classroom_url(b.google_classroom_url.trim()) {
        return Err(err(StatusCode::BAD_REQUEST,
            "Google Classroom link must be an http(s) URL"));
    }
    Ok(())
}

pub async fn create_classroom(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<ClassroomBody>) -> ApiResult {
    check_classroom_body(&st, &b).await?;
    // Teacher creates their own; taxonomy admin may create for
    // a teacher in a school they administer.
    let teacher_sub = if b.teacher_sub.trim().is_empty() || b.teacher_sub.trim() == u.sub {
        u.sub.clone()
    } else if is_taxonomy_admin(&u) {
        b.teacher_sub.trim().to_string()
    } else {
        return Err(err(StatusCode::FORBIDDEN,
            "only an admin creates a classroom for another teacher"));
    };
    let school_id = resolve_classroom_school(&st, &u, &b, &teacher_sub).await?;
    if teacher_sub != u.sub && !can_admin_school(&st, &u, school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that school"));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO classrooms (name, teacher_sub, created_at, description, \
         google_classroom_url, floor, room_number, school_year_id, school_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id")
        .bind(b.name.trim()).bind(&teacher_sub).bind(auth::now())
        .bind(b.description.trim()).bind(b.google_classroom_url.trim())
        .bind(b.floor.trim()).bind(b.room_number.trim()).bind(b.school_year_id)
        .bind(school_id)
        .fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_classroom(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<ClassroomBody>) -> ApiResult {
    let Some(room) = own_classroom(&st, &u, id).await else {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    };
    check_open(&room)?;
    check_classroom_body(&st, &b).await?;
    let school_id = if b.school_id > 0 {
        resolve_classroom_school(&st, &u, &b, &room.teacher_sub).await?
    } else { room.school_id };
    sqlx::query("UPDATE classrooms SET name = $1, description = $2, \
                 google_classroom_url = $3, floor = $4, room_number = $5, \
                 school_year_id = $6, school_id = $7 WHERE id = $8")
        .bind(b.name.trim()).bind(b.description.trim())
        .bind(b.google_classroom_url.trim()).bind(b.floor.trim())
        .bind(b.room_number.trim()).bind(b.school_year_id).bind(school_id).bind(id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ClassroomStatusBody { status: String }

/// Close (complete) or reopen a classroom. Closed = read-only:
/// no roster changes, edits, invites, or new assignments;
/// history and student ledgers stay intact.
pub async fn set_classroom_status(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<ClassroomStatusBody>) -> ApiResult {
    if own_classroom(&st, &u, id).await.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    }
    let (status, closed_at) = match b.status.as_str() {
        "closed" => ("closed", auth::now()),
        "active" => ("active", 0),
        _ => return Err(err(StatusCode::BAD_REQUEST, "status must be active or closed")),
    };
    sqlx::query("UPDATE classrooms SET status = $1, closed_at = $2 WHERE id = $3")
        .bind(status).bind(closed_at).bind(id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "status": status })))
}

pub async fn delete_classroom(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    if own_classroom(&st, &u, id).await.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    }
    // The ledger belongs to the student, not the classroom:
// deleting a classroom/roster row never deletes attempts,
// sets, or assignments — they follow the student.
    let _ = sqlx::query("DELETE FROM classroom_students WHERE classroom_id = $1")
        .bind(id).execute(&st.pool).await;
    let _ = sqlx::query("UPDATE invites SET classroom_id = NULL WHERE classroom_id = $1")
        .bind(id).execute(&st.pool).await;
    sqlx::query("DELETE FROM classrooms WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn classroom_detail(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    let Some(room) = own_classroom(&st, &u, id).await else {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    };
    let kids: Vec<(i64, String, String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT p.id, p.display_name, p.avatar, p.janus_sub, p.pin_hash, p.created_at \
         FROM classroom_students cs \
         JOIN profiles p ON p.id = cs.student_id \
         WHERE cs.classroom_id = $1 ORDER BY p.display_name")
        .bind(id).fetch_all(&st.pool).await.unwrap_or_default();
    let mut students = Vec::new();
    for (sid, display_name, avatar, janus_sub, pin_hash, created_at) in kids {
        let parents: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT pl.parent_sub, COALESCE(u.username, ''), COALESCE(u.display_name, '') \
             FROM parent_links pl LEFT JOIN app_users u ON u.sub = pl.parent_sub \
             WHERE pl.student_id = $1 ORDER BY u.display_name")
            .bind(sid).fetch_all(&st.pool).await.unwrap_or_default();
        students.push(serde_json::json!({
            "id": sid, "display_name": display_name, "avatar": avatar,
            "janus_linked": !auth::is_placeholder_sub(&janus_sub),
            // Status only — the PIN value/hash never leaves the server.
            "pin_set": pin_hash.is_some(),
            "created_at": created_at,
            "parents": parents.iter().map(|p| serde_json::json!({
                "sub": p.0, "username": p.1, "display_name": p.2 })).collect::<Vec<_>>(),
        }));
    }
    Ok(Json(serde_json::json!({ "id": id, "name": room.name,
        "description": room.description,
        "google_classroom_url": room.google_classroom_url,
        "floor": room.floor, "room_number": room.room_number,
        "school_year_id": room.school_year_id,
        "school_year_label": room.school_year_label, "status": room.status,
        "school_id": room.school_id, "school_name": room.school_name,
        "board_id": room.board_id, "board_name": room.board_name,
        "teacher_sub": room.teacher_sub,
        "students": students })))
}

#[derive(Deserialize)]
pub struct RosterBody { student_id: i64 }

pub async fn roster_add(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<RosterBody>) -> ApiResult {
    let Some(room) = own_classroom(&st, &u, id).await else {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    };
    check_open(&room)?;
    // Teacher adds only students already on their roster (or any,
    // for site admin): no fishing other families' children into
    // a classroom by guessing ids.
    if !is_site(&u) && !is_taxonomy_admin(&u)
        && !linked(&st.pool, "teacher_links", "teacher_sub", &u.sub, b.student_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "that student is not on your roster yet — create or invite them first"));
    }
    sqlx::query("INSERT INTO classroom_students (classroom_id, student_id) VALUES ($1, $2) \
                 ON CONFLICT(classroom_id, student_id) DO NOTHING")
        .bind(id).bind(b.student_id).execute(&st.pool).await.map_err(db_err)?;
    let _ = sqlx::query("INSERT INTO teacher_links (teacher_sub, student_id) VALUES ($1, $2) \
                 ON CONFLICT(teacher_sub, student_id) DO NOTHING")
        .bind(&room.teacher_sub).bind(b.student_id).execute(&st.pool).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn roster_remove(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path((id, student_id)): Path<(i64, i64)>) -> ApiResult {
    let Some(room) = own_classroom(&st, &u, id).await else {
        return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
    };
    check_open(&room)?;
    sqlx::query("DELETE FROM classroom_students WHERE classroom_id = $1 AND student_id = $2")
        .bind(id).bind(student_id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------- student profile edit (teacher levels UI) ----------

#[derive(Deserialize)]
pub struct StudentProfileBody {
    display_name: String,
    #[serde(default)] avatar: String,
}

/// Teacher edits a roster/classroom student's display name and
/// avatar. PIN changes stay on the reset-pin endpoint; the
/// Janus link itself is never editable here.
pub async fn update_student_profile(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<StudentProfileBody>) -> ApiResult {
    if !is_teacher(&u) || !can_manage_student(&st, &u, id).await {
        return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
    }
    if b.display_name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "display name is required"));
    }
    let avatar = if b.avatar.trim().is_empty() { "🦊" } else { b.avatar.trim() };
    let done = sqlx::query(
        "UPDATE profiles SET display_name = $1, avatar = $2 \
         WHERE id = $3 AND kind = 'student'")
        .bind(b.display_name.trim()).bind(avatar).bind(id)
        .execute(&st.pool).await.map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "student not found"));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------- parent linking ----------

pub async fn known_parents(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    if !is_teacher(&u) {
        return Err(err(StatusCode::FORBIDDEN, "teachers only"));
    }
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT sub, username, display_name, roles_json FROM app_users \
         ORDER BY display_name, username")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let parents: Vec<_> = rows.into_iter().filter(|r| {
        auth::normalize_roles(&serde_json::from_str::<Vec<String>>(&r.3).unwrap_or_default())
            .iter().any(|x| x == auth::ROLE_PARENT)
    }).map(|r| serde_json::json!({
        "sub": r.0, "username": r.1, "display_name": r.2 })).collect();
    Ok(Json(serde_json::json!({ "parents": parents })))
}

#[derive(Deserialize)]
pub struct LinkParentBody { student_id: i64, parent_sub: String }

pub async fn link_parent(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<LinkParentBody>) -> ApiResult {
    if !can_manage_student(&st, &u, b.student_id).await {
        return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
    }
    if b.parent_sub.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "parent_sub is required"));
    }
    sqlx::query("INSERT INTO parent_links (parent_sub, student_id) VALUES ($1, $2) \
                 ON CONFLICT(parent_sub, student_id) DO NOTHING")
        .bind(b.parent_sub.trim()).bind(b.student_id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn unlink_parent(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<LinkParentBody>) -> ApiResult {
    if !can_manage_student(&st, &u, b.student_id).await {
        return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
    }
    sqlx::query("DELETE FROM parent_links WHERE parent_sub = $1 AND student_id = $2")
        .bind(b.parent_sub.trim()).bind(b.student_id)
        .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Bind a placeholder student profile to a real Janus sub.
/// Shared by invite claim and the manual "link later" endpoint.
/// Refuses when the profile is already bound elsewhere; an
/// auto-created profile for the target sub (first Janus login,
/// no PIN) is folded away, but one carrying a PIN is a real
/// second profile and refuses rather than silently merging.
pub async fn bind_student_sub(pool: &crate::db::Pool, student_id: i64, sub: &str)
    -> Result<(), String> {
    let current: Option<String> = sqlx::query_scalar(
        "SELECT janus_sub FROM profiles WHERE id = $1 AND kind = 'student'")
        .bind(student_id).fetch_optional(pool).await.ok().flatten();
    match current.as_deref() {
        Some(c) if c == sub => Ok(()),
        Some(c) if auth::is_placeholder_sub(c) => {
            let other: Option<(i64, Option<String>)> = sqlx::query_as(
                "SELECT id, pin_hash FROM profiles WHERE janus_sub = $1")
                .bind(sub).fetch_optional(pool).await.ok().flatten();
            if let Some((other_id, pin_hash)) = other {
                if other_id != student_id {
                    if pin_hash.is_some() {
                        return Err("that Janus account already has its own \
                                    student profile with a PIN".into());
                    }
                    let _ = sqlx::query(
                        "UPDATE sessions SET profile_id = $1 WHERE profile_id = $2")
                        .bind(student_id).bind(other_id).execute(pool).await;
                    sqlx::query("DELETE FROM profiles WHERE id = $1")
                        .bind(other_id).execute(pool).await
                        .map_err(|e| format!("{e}"))?;
                }
            }
            sqlx::query("UPDATE profiles SET janus_sub = $1 WHERE id = $2")
                .bind(sub).bind(student_id).execute(pool).await
                .map_err(|e| format!("{e}"))?;
            Ok(())
        }
        Some(_) => Err("that student profile is already bound to another Janus account".into()),
        None => Err("student profile no longer exists".into()),
    }
}

#[derive(Deserialize)]
pub struct LinkStudentBody { student_id: i64, janus_sub: String }

/// "Link later": bind a created-first student profile to the
/// Janus account once it exists (student role granted there).
/// Scoped like parent linking: teacher roster / own child /
/// site admin. If we have a local record for the sub it must
/// already hold the student role, same as create-student.
pub async fn link_student(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<LinkStudentBody>) -> ApiResult {
    if !can_manage_student(&st, &u, b.student_id).await {
        return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
    }
    let sub = b.janus_sub.trim().to_string();
    if sub.is_empty() || auth::is_placeholder_sub(&sub) {
        return Err(err(StatusCode::BAD_REQUEST,
            "pick a waiting Janus student or paste their Janus account id"));
    }
    if st.auth.is_janus() {
        let roles_json: Option<String> = sqlx::query_scalar(
            "SELECT roles_json FROM app_users WHERE sub = $1")
            .bind(&sub).fetch_optional(&st.pool).await.ok().flatten();
        if let Some(rj) = roles_json {
            let granted = auth::normalize_roles(
                &serde_json::from_str::<Vec<String>>(&rj).unwrap_or_default())
                .iter().any(|r| r == auth::ROLE_STUDENT);
            if !granted {
                return Err(err(StatusCode::FORBIDDEN,
                    "that Janus user does not have the student role yet"));
            }
        }
    }
    bind_student_sub(&st.pool, b.student_id, &sub).await
        .map_err(|e| err(StatusCode::CONFLICT, &e))?;
    Ok(Json(serde_json::json!({ "ok": true, "linked": true })))
}

// ---------- invites ----------

#[derive(Deserialize)]
pub struct InviteBody {
    role: String,
    email: Option<String>,
    username: Option<String>,
    display_name: Option<String>,
    avatar: Option<String>,
    student_id: Option<i64>,
    classroom_id: Option<i64>,
    /// Teacher hire intent: school the claiming teacher joins.
    #[serde(default)] school_id: Option<i64>,
    pin: Option<String>,
}

fn invite_json(r: &(i64, String, String, String, String, Option<i64>, Option<i64>,
                     String, i64, i64, String, Option<i64>), now: i64) -> serde_json::Value {
    let status = if r.7 == "pending" && r.8 <= now { "expired" } else { &r.7 };
    serde_json::json!({
        "id": r.0, "role": r.1, "email": r.2, "username": r.3,
        "display_name": r.4, "student_id": r.5, "classroom_id": r.6,
        "status": status, "expires_at": r.8, "created_at": r.9,
        "claimed_sub": r.10, "school_id": r.11,
    })
}

const INVITE_COLS: &str = "id, role_intent, email, username, display_name, \
    student_id, classroom_id, status, expires_at, created_at, claimed_sub, school_id";

pub async fn create_invite(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<InviteBody>) -> ApiResult {
    let role = b.role.trim().to_string();
    if !["parent", "student", "teacher"].contains(&role.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "role must be parent, student or teacher"));
    }
    let email = b.email.clone().unwrap_or_default().trim().to_lowercase();
    let username = b.username.clone().unwrap_or_default().trim().to_string();
    if email.is_empty() && username.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST,
            "give an email address or a Janus username to invite"));
    }
    if !email.is_empty() && !email.contains('@') {
        return Err(err(StatusCode::BAD_REQUEST, "that does not look like an email address"));
    }
    // Scope: teachers/site invite anyone within their roster;
    // parents invite their own child (student) or a co-parent
    // for a child already linked to them.
    if role != "teacher" && b.school_id.is_some() {
        return Err(err(StatusCode::BAD_REQUEST,
            "school_id is only for teacher hire invites"));
    }
    let mut student_id = b.student_id;
    match role.as_str() {
        "teacher" => {
            if !is_teacher(&u) {
                return Err(err(StatusCode::FORBIDDEN, "only teachers and school/board admins invite teachers"));
            }
            // A hire invite names the school joined on claim;
            // the inviter must administer that school. A scoped
            // admin without a school has no hire to make.
            match b.school_id {
                Some(school_id) if school_id > 0 => {
                    if !can_admin_school(&st, &u, school_id).await {
                        return Err(err(StatusCode::FORBIDDEN,
                            "you do not administer that school"));
                    }
                }
                Some(_) => return Err(err(StatusCode::BAD_REQUEST,
                    "pick a school for this teacher invite")),
                None if is_taxonomy_admin(&u) && !is_site(&u)
                    && !u.has(auth::ROLE_TEACHER) => {
                    return Err(err(StatusCode::BAD_REQUEST,
                        "pick a school for this teacher invite"));
                }
                None => {}
            }
        }
        "parent" => {
            let Some(sid) = student_id else {
                return Err(err(StatusCode::BAD_REQUEST,
                    "a parent invite needs the student they belong to"));
            };
            if !can_manage_student(&st, &u, sid).await {
                return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
            }
        }
        "student" => {
            if !is_teacher(&u) && !is_parent(&u) {
                return Err(err(StatusCode::FORBIDDEN, "parents and teachers only"));
            }
            if let Some(cid) = b.classroom_id {
                let Some(room) = own_classroom(&st, &u, cid).await else {
                    return Err(err(StatusCode::NOT_FOUND, "classroom not found"));
                };
                check_open(&room)?;
            }
            // Create the placeholder student profile now (PIN set
            // by inviter) so practice can start before the Janus
            // account exists; claim rebinds it to the real sub.
            // PIN login fail-closes in Janus mode until claimed,
            // because no app_users row carries the student role.
            if student_id.is_none() {
                let pin = b.pin.clone().unwrap_or_default();
                if pin.len() < 4 || !pin.chars().all(|c| c.is_ascii_digit()) {
                    return Err(err(StatusCode::BAD_REQUEST,
                        "a student invite needs a PIN of at least 4 digits"));
                }
                let name = b.display_name.clone().unwrap_or_default();
                if name.trim().is_empty() {
                    return Err(err(StatusCode::BAD_REQUEST,
                        "a student invite needs the student's name"));
                }
                let placeholder = format!("invite-{}", &auth::random_token()[..16]);
                let pin_hash = hash_pin(&pin)
                    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")))?;
                let avatar = b.avatar.clone().unwrap_or_default();
                let avatar = if avatar.trim().is_empty() { "🦊" } else { avatar.trim() };
                let sid: i64 = sqlx::query_scalar(
                    "INSERT INTO profiles (janus_sub, display_name, avatar, kind, pin_hash, created_at) \
                     VALUES ($1, $2, $3, 'student', $4, $5) RETURNING id")
                    .bind(&placeholder).bind(name.trim()).bind(avatar)
                    .bind(&pin_hash).bind(auth::now())
                    .fetch_one(&st.pool).await.map_err(db_err)?;
                let _ = sqlx::query("INSERT INTO goals (student_id) VALUES ($1) \
                    ON CONFLICT(student_id) DO NOTHING").bind(sid).execute(&st.pool).await;
                if u.has(auth::ROLE_PARENT) && !u.has(auth::ROLE_TEACHER) {
                    let _ = sqlx::query("INSERT INTO parent_links (parent_sub, student_id) \
                        VALUES ($1, $2) ON CONFLICT(parent_sub, student_id) DO NOTHING")
                        .bind(&u.sub).bind(sid).execute(&st.pool).await;
                }
                if u.has(auth::ROLE_TEACHER) || is_site(&u) {
                    let _ = sqlx::query("INSERT INTO teacher_links (teacher_sub, student_id) \
                        VALUES ($1, $2) ON CONFLICT(teacher_sub, student_id) DO NOTHING")
                        .bind(&u.sub).bind(sid).execute(&st.pool).await;
                }
                if let Some(cid) = b.classroom_id {
                    let _ = sqlx::query("INSERT INTO classroom_students \
                        (classroom_id, student_id) VALUES ($1, $2) \
                        ON CONFLICT(classroom_id, student_id) DO NOTHING")
                        .bind(cid).bind(sid).execute(&st.pool).await;
                }
                student_id = Some(sid);
            } else if !can_manage_student(&st, &u, student_id.unwrap()).await {
                return Err(err(StatusCode::FORBIDDEN, "not your student to manage"));
            }
        }
        _ => unreachable!(),
    }
    let token = auth::random_token();
    let now = auth::now();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO invites (token_hash, role_intent, email, username, display_name, \
         student_id, classroom_id, inviter_sub, expires_at, created_at, school_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id")
        .bind(auth::hash_token(&token)).bind(&role).bind(&email).bind(&username)
        .bind(b.display_name.clone().unwrap_or_default().trim())
        .bind(student_id).bind(b.classroom_id).bind(&u.sub)
        .bind(now + INVITE_TTL_SECS).bind(now).bind(b.school_id)
        .fetch_one(&st.pool).await.map_err(db_err)?;
    let base = st.auth.config.public_url.trim_end_matches('/');
    let invite_url = format!("{base}/?invite={token}");
    Ok(Json(serde_json::json!({ "ok": true, "invite": {
        "id": id, "role": role, "email": email, "username": username,
        "display_name": b.display_name.unwrap_or_default(),
        "student_id": student_id, "classroom_id": b.classroom_id,
        "school_id": b.school_id,
        "status": "pending", "expires_at": now + INVITE_TTL_SECS,
        "invite_url": invite_url,
    }})))
}

pub async fn list_invites(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    // Own invites; site all; scoped admins also see teacher
    // hire invites for schools they administer (whoever sent
    // them), never another school's.
    let rows: Vec<(i64, String, String, String, String, Option<i64>, Option<i64>,
                   String, i64, i64, String, Option<i64>, String)> =
        sqlx::query_as(&format!(
            "SELECT {INVITE_COLS}, inviter_sub FROM invites ORDER BY id DESC LIMIT 500"))
            .fetch_all(&st.pool).await.unwrap_or_default();
    let admin_schools = school_scope(&st.pool, &u).await;
    let now = auth::now();
    Ok(Json(serde_json::json!({ "invites": rows.iter()
        .filter(|r| is_site(&u) || r.12 == u.sub
            || r.11.is_some_and(|sid| admin_schools.contains(&sid)))
        .take(100)
        .map(|r| invite_json(&(r.0, r.1.clone(), r.2.clone(), r.3.clone(),
            r.4.clone(), r.5, r.6, r.7.clone(), r.8, r.9, r.10.clone(), r.11), now))
        .collect::<Vec<_>>() })))
}

pub async fn revoke_invite(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    let row: Option<(String, Option<i64>)> = sqlx::query_as(
        "SELECT inviter_sub, school_id FROM invites WHERE id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let allowed = match &row {
        Some((owner, _)) if is_site(&u) || owner == &u.sub => true,
        Some((_, Some(school_id))) => can_admin_school(&st, &u, *school_id).await,
        _ => false,
    };
    if !allowed {
        return Err(err(StatusCode::NOT_FOUND, "invite not found"));
    }
    sqlx::query("UPDATE invites SET status = 'revoked' WHERE id = $1 AND status = 'pending'")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Apply one invite's association for the claiming sub. Returns
/// Err(reason) without consuming the invite on a hard conflict.
async fn apply_invite(pool: &crate::db::Pool, role: &str,
    student_id: Option<i64>, classroom_id: Option<i64>,
    school_id: Option<i64>, sub: &str)
    -> Result<(), String> {
    match role {
        "parent" => {
            if let Some(sid) = student_id {
                sqlx::query("INSERT INTO parent_links (parent_sub, student_id) \
                             VALUES ($1, $2) ON CONFLICT(parent_sub, student_id) DO NOTHING")
                    .bind(sub).bind(sid).execute(pool).await
                    .map_err(|e| format!("{e}"))?;
            }
        }
        "student" => {
            if let Some(sid) = student_id {
                bind_student_sub(pool, sid, sub).await?;
                if let Some(cid) = classroom_id {
                    let _ = sqlx::query("INSERT INTO classroom_students \
                        (classroom_id, student_id) VALUES ($1, $2) \
                        ON CONFLICT(classroom_id, student_id) DO NOTHING")
                        .bind(cid).bind(sid).execute(pool).await;
                }
            }
        }
        "teacher" => {
            // Hire invite: claiming joins the named school.
            // The teacher Janus grant itself remains an admin
            // step there; membership waits ready for it.
            if let Some(school_id) = school_id {
                sqlx::query("INSERT INTO teacher_schools (teacher_sub, school_id, is_primary) \
                             VALUES ($1, $2, 0) ON CONFLICT(teacher_sub, school_id) DO NOTHING")
                    .bind(sub).bind(school_id).execute(pool).await
                    .map_err(|e| format!("{e}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

type InviteRow = (i64, String, Option<i64>, Option<i64>, String, i64, Option<i64>);

async fn claim_row(pool: &crate::db::Pool, row: &InviteRow, sub: &str)
    -> Result<serde_json::Value, String> {
    let (id, role, student_id, classroom_id, status, expires_at, school_id) = row;
    if status != "pending" {
        return Err(format!("invite already {status}"));
    }
    if *expires_at <= auth::now() {
        return Err("invite has expired — ask for a fresh one".into());
    }
    apply_invite(pool, role, *student_id, *classroom_id, *school_id, sub).await?;
    // Single-use: only the first claim wins the status flip.
    let flipped = sqlx::query(
        "UPDATE invites SET status = 'claimed', claimed_sub = $1, claimed_at = $2 \
         WHERE id = $3 AND status = 'pending'")
        .bind(sub).bind(auth::now()).bind(id).execute(pool).await
        .map_err(|e| format!("{e}"))?;
    if flipped.rows_affected() == 0 {
        return Err("invite was just claimed by someone else".into());
    }
    // Role-grant plug-in point: when Janus grows a scoped
    // grant-role API (see README "Janus gap"), this is where the
    // claim fulfils the role intent server-to-server. Today it
    // is a deliberate no-op: the association is applied, the
    // Janus grant remains an admin step, and the response says
    // so instead of pretending.
    let grant = grant_role_via_janus(role, sub).await;
    Ok(serde_json::json!({ "ok": true, "role": role, "student_id": student_id,
        "janus_grant": grant }))
}

/// Seam for the future Janus scoped grant-role permission.
/// Design (for Travis to approve Janus-side): an app API key
/// scoped `grant:own-roles` may grant only its own application's
/// non-admin roles, seat-cap respected, audited, ideally only
/// fulfilling a pending invite. Janus API keys today are user
/// credentials for introspection only — no write API accepts
/// them — so this returns "manual" until that exists.
async fn grant_role_via_janus(_role: &str, _sub: &str) -> &'static str {
    "manual"
}

#[derive(Deserialize)]
pub struct ClaimBody { token: String }

pub async fn claim_invite(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<ClaimBody>) -> ApiResult {
    // Token possession is the proof: it also covers the case
    // where the invitee's verified email differs from the invite.
    let row: Option<InviteRow> = sqlx::query_as(
        "SELECT id, role_intent, student_id, classroom_id, status, expires_at, school_id \
         FROM invites WHERE token_hash = $1")
        .bind(auth::hash_token(b.token.trim()))
        .fetch_optional(&st.pool).await.ok().flatten();
    let Some(row) = row else {
        return Err(err(StatusCode::NOT_FOUND, "invite not found"));
    };
    claim_row(&st.pool, &row, &u.sub).await
        .map(Json)
        .map_err(|m| err(StatusCode::CONFLICT, &m))
}

/// Auto-claim on Janus login: verified-email match or username
/// match. Unverified email never auto-claims (squatting).
pub async fn claim_matching_invites(pool: &crate::db::Pool, sub: &str,
    username: &str, email: &str, email_verified: bool) -> anyhow::Result<usize> {
    let email = email.trim().to_lowercase();
    let rows: Vec<InviteRow> = sqlx::query_as(
        "SELECT id, role_intent, student_id, classroom_id, status, expires_at, school_id \
         FROM invites WHERE status = 'pending' AND expires_at > $1 AND ( \
           ($2 <> '' AND username = $2) OR ($3 <> '' AND email = $3))")
        .bind(auth::now())
        .bind(username)
        .bind(if email_verified { email.as_str() } else { "" })
        .fetch_all(pool).await?;
    let mut claimed = 0;
    for row in &rows {
        if claim_row(pool, row, sub).await.is_ok() { claimed += 1; }
    }
    Ok(claimed)
}


// ---------- school holidays / closures + days left ----------
//
// Junkpile origin: Travis's CLI "school days left". Closures
// are academic-calendar entries by school year. Scope: board 0
// + school 0 = province-wide (seeded Ontario holidays, editable
// records, source='seeded-ontario'); board set = board-wide
// (PA days); school set = school override/addition. Site admin
// edits any scope, board admin their board (+school entries in
// it), school admin their school. Teacher/parent/student read.
//
// Days left: school days remaining in the current school year
// counting today if it is a school day, through year end —
// weekdays minus closure weekdays, overlaps counted once.
// Total = same over the whole year. Weekday from day_number:
// epoch day 0 (1970-01-01) was a Thursday.

fn is_weekday(day: i64) -> bool {
    // 0=Thu 1=Fri 2=Sat 3=Sun 4=Mon 5=Tue 6=Wed (mod 7)
    matches!(day.rem_euclid(7), 0 | 1 | 4 | 5 | 6)
}

/// Count school days in [from, to] inclusive (day numbers):
/// weekdays not covered by any closure range. Pure + tested.
fn count_school_days(from: i64, to: i64, closures: &[(i64, i64)]) -> i64 {
    if to < from { return 0; }
    let mut n = 0;
    let mut d = from;
    while d <= to {
        if is_weekday(d) && !closures.iter().any(|(a, b)| d >= *a && d <= *b) {
            n += 1;
        }
        d += 1;
    }
    n
}

fn valid_closure(b: &ClosureBody) -> bool {
    !b.name.trim().is_empty()
        && ["stat", "pa", "seasonal", "other"].contains(&b.kind.as_str())
        && b.starts_on.len() == 10 && b.ends_on.len() == 10
        && auth::day_number(&b.starts_on) > 0
        && auth::day_number(&b.ends_on) >= auth::day_number(&b.starts_on)
}

#[derive(Deserialize)]
pub struct ClosureBody {
    school_year_id: i64,
    #[serde(default)] board_id: i64,
    #[serde(default)] school_id: i64,
    name: String,
    #[serde(default = "default_closure_kind")] kind: String,
    starts_on: String,
    ends_on: String,
}
fn default_closure_kind() -> String { "other".into() }

/// May the caller edit a closure at this scope?
async fn can_edit_closure(st: &AppState, u: &CurrentUser,
    board_id: i64, school_id: i64) -> bool {
    if is_site(u) { return true; }
    if school_id > 0 {
        // School admin own school; board admin via school_scope.
        return can_admin_school(st, u, school_id).await;
    }
    if board_id > 0 {
        return can_admin_board(st, u, board_id).await;
    }
    false // province-wide entries are site admin's
}

/// Closures visible to a reader: province-wide always; board /
/// school entries for boards/schools the reader belongs to or
/// administers. Site admin sees all. Students (PIN) see
/// province-wide plus their classroom's school/board.
async fn visible_closures(st: &AppState, u: &CurrentUser, year_id: i64)
    -> Vec<(i64, i64, i64, String, String, String, String, String)> {
    let rows: Vec<(i64, i64, i64, String, String, String, String, String)> =
        sqlx::query_as(
            "SELECT id, board_id, school_id, name, kind, starts_on, ends_on, source \
             FROM closures WHERE school_year_id = $1 ORDER BY starts_on, name")
            .bind(year_id).fetch_all(&st.pool).await.unwrap_or_default();
    if is_site(u) { return rows; }
    let mut boards = board_scope(&st.pool, u).await;
    let mut schools = school_scope(&st.pool, u).await;
    schools.extend(teacher_school_ids(&st.pool, &u.sub).await);
    // Student/parent: schools of classrooms the student(s) sit in.
    let student_ids: Vec<i64> = if let Some(pid) = u.profile_id {
        vec![pid]
    } else {
        sqlx::query_scalar(
            "SELECT student_id FROM parent_links WHERE parent_sub = $1")
            .bind(&u.sub).fetch_all(&st.pool).await.unwrap_or_default()
    };
    for sid in student_ids {
        let cs: Vec<i64> = sqlx::query_scalar(
            "SELECT c.school_id FROM classroom_students cs \
             JOIN classrooms c ON c.id = cs.classroom_id WHERE cs.student_id = $1")
            .bind(sid).fetch_all(&st.pool).await.unwrap_or_default();
        schools.extend(cs);
    }
    schools.sort_unstable(); schools.dedup();
    if !schools.is_empty() {
        let all: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, board_id FROM schools")
            .fetch_all(&st.pool).await.unwrap_or_default();
        boards.extend(all.iter().filter(|(id, _)| schools.contains(id)).map(|(_, b)| *b));
    }
    boards.sort_unstable(); boards.dedup();
    rows.into_iter().filter(|r| {
        (r.1 == 0 && r.2 == 0) || schools.contains(&r.2)
            || (r.2 == 0 && boards.contains(&r.1))
    }).collect()
}

fn closure_json(r: &(i64, i64, i64, String, String, String, String, String),
    can_edit: bool) -> serde_json::Value {
    serde_json::json!({ "id": r.0, "board_id": r.1, "school_id": r.2,
        "name": r.3, "kind": r.4, "starts_on": r.5, "ends_on": r.6,
        "source": r.7, "seeded": r.7 == "seeded-ontario",
        "can_edit": can_edit })
}

/// Current school year = the year containing today, else the
/// latest year. Days-left payload shared by all read views.
pub async fn calendar_payload(st: &AppState, u: &CurrentUser) -> serde_json::Value {
    let today = auth::today();
    let years: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, label, starts_on, ends_on FROM school_years ORDER BY label")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let current = years.iter()
        .find(|y| y.2.as_str() <= today.as_str() && today.as_str() <= y.3.as_str())
        .or_else(|| years.last());
    let Some((year_id, label, starts, ends)) = current.cloned() else {
        return serde_json::json!({ "school_years": [], "closures": [],
            "days_left": null, "total_school_days": null });
    };
    let rows = visible_closures(st, u, year_id).await;
    let ranges: Vec<(i64, i64)> = rows.iter()
        .map(|r| (auth::day_number(&r.5), auth::day_number(&r.6))).collect();
    let (y0, y1, t) = (auth::day_number(&starts), auth::day_number(&ends),
                        auth::day_number(&today));
    let mut closures = Vec::new();
    for r in &rows {
        closures.push(closure_json(r, can_edit_closure(st, u, r.1, r.2).await));
    }
    serde_json::json!({
        "school_years": years.iter().map(|y| serde_json::json!({
            "id": y.0, "label": y.1, "starts_on": y.2, "ends_on": y.3 }))
            .collect::<Vec<_>>(),
        "current_year": { "id": year_id, "label": label,
            "starts_on": starts, "ends_on": ends },
        "today": today,
        "days_left": count_school_days(t.max(y0), y1, &ranges),
        "total_school_days": count_school_days(y0, y1, &ranges),
        "closures": closures,
    })
}

pub async fn get_calendar(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    Ok(Json(calendar_payload(&st, &u).await))
}

/// Closures for a specific year (admin screen picker).
pub async fn list_closures(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>)
    -> ApiResult {
    let year_id: i64 = q.get("school_year_id")
        .and_then(|v| v.parse().ok()).unwrap_or(0);
    let rows = visible_closures(&st, &u, year_id).await;
    let mut out = Vec::new();
    for r in &rows {
        out.push(closure_json(r, can_edit_closure(&st, &u, r.1, r.2).await));
    }
    Ok(Json(serde_json::json!({ "closures": out })))
}

async fn check_closure_scope(st: &AppState, u: &CurrentUser, b: &ClosureBody)
    -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if !valid_closure(b) {
        return Err(err(StatusCode::BAD_REQUEST,
            "closure needs a name, a kind (stat/pa/seasonal/other), and a start/end date range"));
    }
    let year_ok: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM school_years WHERE id = $1")
        .bind(b.school_year_id).fetch_one(&st.pool).await.unwrap_or(0);
    if year_ok == 0 {
        return Err(err(StatusCode::BAD_REQUEST, "pick a school year"));
    }
    if b.school_id > 0 {
        // School entry: board derives from the school.
        let board_of: Option<i64> = sqlx::query_scalar(
            "SELECT board_id FROM schools WHERE id = $1")
            .bind(b.school_id).fetch_optional(&st.pool).await.ok().flatten();
        if board_of.is_none() {
            return Err(err(StatusCode::BAD_REQUEST, "pick a school"));
        }
    }
    if !can_edit_closure(st, u, b.board_id, b.school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that board/school scope"));
    }
    Ok(())
}

pub async fn create_closure(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Json(b): Json<ClosureBody>) -> ApiResult {
    check_closure_scope(&st, &u, &b).await?;
    let board_id = if b.school_id > 0 {
        sqlx::query_scalar::<_, i64>("SELECT board_id FROM schools WHERE id = $1")
            .bind(b.school_id).fetch_one(&st.pool).await.unwrap_or(b.board_id)
    } else { b.board_id };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO closures (school_year_id, board_id, school_id, name, kind, \
         starts_on, ends_on, source, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, '', $8) RETURNING id")
        .bind(b.school_year_id).bind(board_id).bind(b.school_id)
        .bind(b.name.trim()).bind(&b.kind).bind(&b.starts_on).bind(&b.ends_on)
        .bind(auth::now()).fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_closure(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(b): Json<ClosureBody>) -> ApiResult {
    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT board_id, school_id FROM closures WHERE id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let Some((old_board, old_school)) = existing else {
        return Err(err(StatusCode::NOT_FOUND, "closure not found"));
    };
    if !can_edit_closure(&st, &u, old_board, old_school).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that board/school scope"));
    }
    check_closure_scope(&st, &u, &b).await?;
    let board_id = if b.school_id > 0 {
        sqlx::query_scalar::<_, i64>("SELECT board_id FROM schools WHERE id = $1")
            .bind(b.school_id).fetch_one(&st.pool).await.unwrap_or(b.board_id)
    } else { b.board_id };
    sqlx::query("UPDATE closures SET school_year_id = $1, board_id = $2, \
                 school_id = $3, name = $4, kind = $5, starts_on = $6, \
                 ends_on = $7 WHERE id = $8")
        .bind(b.school_year_id).bind(board_id).bind(b.school_id)
        .bind(b.name.trim()).bind(&b.kind).bind(&b.starts_on).bind(&b.ends_on)
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_closure(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT board_id, school_id FROM closures WHERE id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let Some((board_id, school_id)) = existing else {
        return Err(err(StatusCode::NOT_FOUND, "closure not found"));
    };
    if !can_edit_closure(&st, &u, board_id, school_id).await {
        return Err(err(StatusCode::FORBIDDEN,
            "you do not administer that board/school scope"));
    }
    sqlx::query("DELETE FROM closures WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Seed Ontario provincial holidays for 2026-2027 once, as
/// editable province-wide records. Dates verified 2026-12-25
/// against Ontario Ministry school-year calendars
/// (ontario.ca/page/school-year-calendars): Labour Day Sep 7,
/// Thanksgiving Oct 12, Christmas break Dec 21–Jan 1, Family
/// Day Feb 15, March break Mar 15–19, Good Friday Mar 26,
/// Easter Monday Mar 29, Victoria Day May 24. PA days are
/// board-specific and deliberately NOT seeded. Boards may run
/// modified calendars — records stay adjustable, and seeding
/// never overwrites admin edits (only fills an empty year).
pub async fn ensure_ontario_closures(pool: &crate::db::Pool) {
    let year_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM school_years WHERE label = '2026-2027'")
        .fetch_optional(pool).await.ok().flatten();
    let Some(year_id) = year_id else { return };
    let existing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM closures WHERE school_year_id = $1 AND source = 'seeded-ontario'")
        .bind(year_id).fetch_one(pool).await.unwrap_or(0);
    if existing > 0 { return; }
    for (name, kind, starts, ends) in [
        ("Labour Day", "stat", "2026-09-07", "2026-09-07"),
        ("Thanksgiving", "stat", "2026-10-12", "2026-10-12"),
        ("Christmas break", "seasonal", "2026-12-21", "2027-01-01"),
        ("Family Day", "stat", "2027-02-15", "2027-02-15"),
        ("March break", "seasonal", "2027-03-15", "2027-03-19"),
        ("Good Friday", "stat", "2027-03-26", "2027-03-26"),
        ("Easter Monday", "stat", "2027-03-29", "2027-03-29"),
        ("Victoria Day", "stat", "2027-05-24", "2027-05-24"),
    ] {
        let _ = sqlx::query(
            "INSERT INTO closures (school_year_id, board_id, school_id, name, kind, \
             starts_on, ends_on, source, created_at) \
             VALUES ($1, 0, 0, $2, $3, $4, $5, 'seeded-ontario', $6)")
            .bind(year_id).bind(name).bind(kind).bind(starts).bind(ends)
            .bind(auth::now()).execute(pool).await;
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    async fn test_pool() -> crate::db::Pool {
        crate::db::test_pool().await
    }

    async fn seed_student(pool: &crate::db::Pool, sub: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO profiles (janus_sub, display_name, kind, created_at) \
             VALUES ($1, 'Kid', 'student', 1) RETURNING id")
            .bind(sub).fetch_one(pool).await.unwrap()
    }

    async fn seed_invite(pool: &crate::db::Pool, role: &str, email: &str,
        username: &str, student_id: Option<i64>, expires_at: i64) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO invites (token_hash, role_intent, email, username, \
             student_id, inviter_sub, expires_at, created_at) \
             VALUES ($1, $2, $3, $4, $5, 'teacher-1', $6, 1) RETURNING id")
            .bind(auth::hash_token(&format!("tok-{email}-{username}-{role}")))
            .bind(role).bind(email).bind(username).bind(student_id).bind(expires_at)
            .fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn verified_email_claim_links_parent() {
        let pool = test_pool().await;
        let sid = seed_student(&pool, "invite-abc").await;
        seed_invite(&pool, "parent", "mom@example.ca", "", Some(sid),
            auth::now() + 3600).await;
        // Unverified email must not claim.
        assert_eq!(claim_matching_invites(&pool, "sub-mom", "mom",
            "mom@example.ca", false).await.unwrap(), 0);
        assert_eq!(claim_matching_invites(&pool, "sub-mom", "mom",
            "Mom@Example.ca", true).await.unwrap(), 1);
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM parent_links WHERE parent_sub = 'sub-mom' AND student_id = $1")
            .bind(sid).fetch_one(&pool).await.unwrap();
        assert_eq!(n, 1);
        // Single-use: second login claims nothing.
        assert_eq!(claim_matching_invites(&pool, "sub-mom", "mom",
            "mom@example.ca", true).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn username_claim_rebinds_student_and_expired_refused() {
        let pool = test_pool().await;
        let sid = seed_student(&pool, "invite-xyz").await;
        seed_invite(&pool, "student", "", "kiddo", Some(sid),
            auth::now() + 3600).await;
        seed_invite(&pool, "parent", "late@example.ca", "", Some(sid),
            auth::now() - 10).await;
        assert_eq!(claim_matching_invites(&pool, "sub-kid", "kiddo", "", false)
            .await.unwrap(), 1);
        let bound: String = sqlx::query_scalar(
            "SELECT janus_sub FROM profiles WHERE id = $1")
            .bind(sid).fetch_one(&pool).await.unwrap();
        assert_eq!(bound, "sub-kid");
        assert_eq!(claim_matching_invites(&pool, "sub-late", "late",
            "late@example.ca", true).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn revoked_invite_never_claims() {
        let pool = test_pool().await;
        let sid = seed_student(&pool, "invite-r").await;
        let id = seed_invite(&pool, "parent", "dad@example.ca", "", Some(sid),
            auth::now() + 3600).await;
        sqlx::query("UPDATE invites SET status = 'revoked' WHERE id = $1")
            .bind(id).execute(&pool).await.unwrap();
        assert_eq!(claim_matching_invites(&pool, "sub-dad", "dad",
            "dad@example.ca", true).await.unwrap(), 0);
    }
    #[tokio::test]
    async fn placeholder_student_binds_later_and_bound_refuses() {
        // Regression: "create profile" in Janus mode mints a
        // local- placeholder (Bowser, 2026-12-25); linking the
        // Janus account afterwards must bind that same profile,
        // and a second bind to a different account must refuse.
        let pool = test_pool().await;
        let sid = seed_student(&pool, "local-student-abc123").await;
        bind_student_sub(&pool, sid, "sub-bowser").await.unwrap();
        let bound: String = sqlx::query_scalar(
            "SELECT janus_sub FROM profiles WHERE id = $1")
            .bind(sid).fetch_one(&pool).await.unwrap();
        assert_eq!(bound, "sub-bowser");
        bind_student_sub(&pool, sid, "sub-bowser").await.unwrap();
        assert!(bind_student_sub(&pool, sid, "sub-other").await.is_err());
        let sid2 = seed_student(&pool, "invite-def").await;
        seed_student(&pool, "sub-auto").await;
        bind_student_sub(&pool, sid2, "sub-auto").await.unwrap();
        let sid3 = seed_student(&pool, "local-student-ghi").await;
        let other = seed_student(&pool, "sub-has-pin").await;
        sqlx::query("UPDATE profiles SET pin_hash = 'h' WHERE id = $1")
            .bind(other).execute(&pool).await.unwrap();
        assert!(bind_student_sub(&pool, sid3, "sub-has-pin").await.is_err());
        assert!(auth::is_placeholder_sub("local-student-abc123"));
        assert!(auth::is_placeholder_sub("invite-def"));
        assert!(!auth::is_placeholder_sub("sub-bowser"));
    }

    #[test]
    fn classroom_url_only_http_with_host() {
        assert!(valid_classroom_url(""));
        assert!(valid_classroom_url("https://classroom.google.com/c/abc"));
        assert!(valid_classroom_url("http://example.ca/room"));
        assert!(!valid_classroom_url("javascript:alert(1)"));
        assert!(!valid_classroom_url("data:text/html,x"));
        assert!(!valid_classroom_url("https://"));
        assert!(!valid_classroom_url("https:///path"));
        assert!(!valid_classroom_url("classroom.google.com"));
        assert!(!valid_classroom_url("https://exa mple.ca"));
    }
    #[test]
    fn valid_school_year_rules() {
        assert!(valid_school_year("2026-2027", "2026-09-01", "2027-06-30"));
        assert!(!valid_school_year("2026-2028", "2026-09-01", "2027-06-30"));
        assert!(!valid_school_year("26-27", "2026-09-01", "2027-06-30"));
        assert!(!valid_school_year("2026-2027", "2027-06-30", "2026-09-01"));
        assert!(!valid_school_year("2026-2027", "Sep 2026", "2027-06-30"));
    }


    #[test]
    fn school_days_left_counts_weekdays_minus_closures() {
        // 2026-09-01 (Tue) .. 2026-09-30: 22 weekdays.
        let (a, b) = (auth::day_number("2026-09-01"), auth::day_number("2026-09-30"));
        assert_eq!(count_school_days(a, b, &[]), 22);
        // Labour Day Mon 2026-09-07 closure removes one.
        let labour = auth::day_number("2026-09-07");
        assert_eq!(count_school_days(a, b, &[(labour, labour)]), 21);
        // Overlapping closures count once; weekend closures free.
        let sat = auth::day_number("2026-09-05");
        assert_eq!(count_school_days(a, b, &[(labour, labour), (labour, labour), (sat, sat)]), 21);
        // Range closure across a weekend: Fri Dec 18? use
        // Christmas break Mon 2026-12-21..Fri 2027-01-01 = 10 weekdays.
        let (c, d) = (auth::day_number("2026-12-21"), auth::day_number("2027-01-01"));
        assert_eq!(count_school_days(c, d, &[]), 10);
        assert_eq!(count_school_days(c, d, &[(c, d)]), 0);
        // Days left from inside the break: next school day Jan 4.
        assert_eq!(count_school_days(auth::day_number("2026-12-25"),
            auth::day_number("2027-01-08"), &[(c, d)]), 5);
        assert_eq!(count_school_days(b, a, &[]), 0);
    }

    fn user(sub: &str, roles: &[&str]) -> CurrentUser {
        CurrentUser { sub: sub.into(), display_name: sub.into(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            profile_id: None, auth_method: "oidc".into(),
            username: None, avatar: None }
    }

    #[tokio::test]
    async fn taxonomy_scope_isolation_and_pending_claim() {
        let pool = test_pool().await;
        let mk = |sql: &'static str| {
            let pool = pool.clone();
            async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap() }
        };
        let board_a = mk("INSERT INTO school_boards (name, created_at) VALUES ('A', 1) RETURNING id").await;
        let board_b = mk("INSERT INTO school_boards (name, created_at) VALUES ('B', 1) RETURNING id").await;
        let school_a: i64 = sqlx::query_scalar(
            "INSERT INTO schools (board_id, name, created_at) VALUES ($1, 'SA', 1) RETURNING id")
            .bind(board_a).fetch_one(&pool).await.unwrap();
        let school_b: i64 = sqlx::query_scalar(
            "INSERT INTO schools (board_id, name, created_at) VALUES ($1, 'SB', 1) RETURNING id")
            .bind(board_b).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO board_admin_boards (sub, board_id) VALUES ('ba', $1)")
            .bind(board_a).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO school_admin_schools (sub, school_id) VALUES ('sa', $1)")
            .bind(school_b).execute(&pool).await.unwrap();
        let ba = user("ba", &["board_admin"]);
        let sa = user("sa", &["school_admin"]);
        let site = user("root", &["site_admin"]);
        // Board admin: own board + its schools, never board B.
        assert_eq!(board_scope(&pool, &ba).await, vec![board_a]);
        assert_eq!(school_scope(&pool, &ba).await, vec![school_a]);
        // School admin: only their school, no board reach.
        assert!(board_scope(&pool, &sa).await.is_empty());
        assert_eq!(school_scope(&pool, &sa).await, vec![school_b]);
        assert_eq!(school_scope(&pool, &site).await.len(), 2);
        // Pending-username scope rebinds at first login.
        sqlx::query("INSERT INTO teacher_schools (teacher_sub, school_id, is_primary)                      VALUES ('pending-username:ms.k', $1, 1)")
            .bind(school_a).execute(&pool).await.unwrap();
        claim_pending_scopes(&pool, "sub-msk", "Ms.K").await;
        assert_eq!(teacher_school_ids(&pool, "sub-msk").await, vec![school_a]);
        // Board admin appoints school admins only in own board;
        // never board admins. School admin appoints nobody.
        let st = AppState { pool: pool.clone(), secret: "test".into(), chat: crate::chat::ChatState::default(),
            auth: auth::AuthState::new(pool.clone(), auth::AuthConfig {
                mode: auth::AuthMode::Standalone, issuer_url: String::new(),
                internal_url: String::new(), client_id: "basecamp".into(),
                client_secret: String::new(), public_url: String::new(),
                cookie_secure: false }, "test".into()) };
        assert!(can_assign_admin_scope(&st, &ba, "school_admin", school_a).await);
        assert!(!can_assign_admin_scope(&st, &ba, "school_admin", school_b).await);
        assert!(!can_assign_admin_scope(&st, &ba, "board_admin", school_a).await);
        assert!(!can_assign_admin_scope(&st, &sa, "school_admin", school_b).await);
        assert!(can_assign_admin_scope(&st, &site, "board_admin", 0).await);
        // Teacher hire invite claim joins the named school.
        apply_invite(&pool, "teacher", None, None, Some(school_b), "sub-new-teacher")
            .await.unwrap();
        assert_eq!(teacher_school_ids(&pool, "sub-new-teacher").await, vec![school_b]);
    }

    #[test]
    fn slug_derivation_and_validation() {
        assert_eq!(slugify("OCDSB"), "ocdsb");
        assert_eq!(slugify("Ottawa-Carleton District School Board"),
            "ottawa-carleton-district-school-board");
        assert_eq!(slugify("  St. Mary's  School!! "), "st-mary-s-school");
        assert_eq!(slugify("!!!"), "unnamed");
        assert!(valid_slug("ocdsb"));
        assert!(valid_slug("st-marys-2"));
        assert!(!valid_slug("OCDSB"));
        assert!(!valid_slug("-ocdsb"));
        assert!(!valid_slug("ocdsb-"));
        assert!(!valid_slug("oc--dsb"));
        assert!(!valid_slug("oc dsb"));
        assert!(!valid_slug(""));
        assert!(valid_email(""));
        assert!(valid_email("office@ocdsb.ca"));
        assert!(!valid_email("office@ocdsb"));
        assert!(!valid_email("office ocdsb.ca"));
        assert_eq!(normalize_website("ocdsb.ca").unwrap(), "https://ocdsb.ca");
        assert_eq!(normalize_website("https://ocdsb.ca/x").unwrap(), "https://ocdsb.ca/x");
        assert!(normalize_website("javascript:alert(1)").is_none());
        assert!(valid_phone("(613) 555-0100 x42"));
        assert!(!valid_phone("call me maybe"));
    }

    #[tokio::test]
    async fn slug_uniqueness_and_backfill() {
        let pool = test_pool().await;
        // Pre-010 style rows: no slug (OCDSB + a same-name twin).
        for name in ["OCDSB", "OCDSB", "Default School Board"] {
            sqlx::query("INSERT INTO school_boards (name, created_at) VALUES ($1, 1)")
                .bind(name).execute(&pool).await.unwrap();
        }
        backfill_slugs(&pool).await;
        let slugs: Vec<String> = sqlx::query_scalar(
            "SELECT slug FROM school_boards ORDER BY id")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(slugs, vec!["ocdsb", "ocdsb-2", "default-school-board"]);
        // Idempotent second run.
        backfill_slugs(&pool).await;
        let again: Vec<String> = sqlx::query_scalar(
            "SELECT slug FROM school_boards ORDER BY id")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(again, slugs);
        // Explicit collision is a conflict; derived dedupes.
        let err = resolve_slug("Other", "ocdsb",
            |c| board_slug_taken(&pool, c, 0)).await.unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert_eq!(resolve_slug("OCDSB", "",
            |c| board_slug_taken(&pool, c, 0)).await.unwrap(), "ocdsb-3");
        // Bad explicit slug refused.
        assert!(resolve_slug("X", "Bad Slug!",
            |c| board_slug_taken(&pool, c, 0)).await.is_err());
        // School slugs unique within board, free across boards.
        let board2: i64 = sqlx::query_scalar(
            "SELECT id FROM school_boards ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool).await.unwrap();
        let board1: i64 = sqlx::query_scalar(
            "SELECT id FROM school_boards ORDER BY id LIMIT 1")
            .fetch_one(&pool).await.unwrap();
        for b in [board1, board2] {
            sqlx::query("INSERT INTO schools (board_id, name, created_at) \
                         VALUES ($1, 'Riverside PS', 1)")
                .bind(b).execute(&pool).await.unwrap();
        }
        backfill_slugs(&pool).await;
        let s: Vec<String> = sqlx::query_scalar(
            "SELECT slug FROM schools ORDER BY board_id")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(s, vec!["riverside-ps", "riverside-ps"]);
    }
}
