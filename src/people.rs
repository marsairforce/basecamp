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
fn is_teacher(u: &CurrentUser) -> bool { u.has(auth::ROLE_TEACHER) || is_site(u) }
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
}

async fn own_classroom(st: &AppState, u: &CurrentUser, id: i64) -> Option<ClassroomRow> {
    let row: Option<(String, String, String, String, String, String, i64, String, String)> =
        sqlx::query_as(
        "SELECT c.name, c.teacher_sub, c.description, c.google_classroom_url, \
         c.floor, c.room_number, c.school_year_id, COALESCE(y.label, ''), c.status \
         FROM classrooms c LEFT JOIN school_years y ON y.id = c.school_year_id \
         WHERE c.id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    match row {
        Some((name, teacher_sub, description, google_classroom_url, floor,
              room_number, school_year_id, school_year_label, status))
            if is_site(u) || teacher_sub == u.sub =>
            Some(ClassroomRow { name, teacher_sub, description,
                google_classroom_url, floor, room_number,
                school_year_id, school_year_label, status }),
        _ => None,
    }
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
    Json(b): Json<SchoolYearBody>) -> ApiResult {
    check_year_body(&b)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO school_years (label, starts_on, ends_on, created_at) \
         VALUES ($1, $2, $3, $4) RETURNING id")
        .bind(b.label.trim()).bind(b.starts_on.trim()).bind(b.ends_on.trim())
        .bind(auth::now()).fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

pub async fn update_school_year(State(st): State<AppState>, Path(id): Path<i64>,
    Json(b): Json<SchoolYearBody>) -> ApiResult {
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

pub async fn delete_school_year(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult {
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
    type Row = (i64, String, i64, String, String, String, String, i64, String, String);
    let rows: Vec<Row> = if is_site(&u) {
        sqlx::query_as("SELECT c.id, c.name, COUNT(cs.student_id), c.description, \
            c.google_classroom_url, c.floor, c.room_number, c.school_year_id, \
            COALESCE(y.label, ''), c.status FROM classrooms c \
            LEFT JOIN classroom_students cs ON cs.classroom_id = c.id \
            LEFT JOIN school_years y ON y.id = c.school_year_id \
            GROUP BY c.id, c.name, c.description, c.google_classroom_url, c.floor, \
            c.room_number, c.school_year_id, y.label, c.status \
            ORDER BY y.label DESC, c.name")
            .fetch_all(&st.pool).await.unwrap_or_default()
    } else {
        sqlx::query_as("SELECT c.id, c.name, COUNT(cs.student_id), c.description, \
            c.google_classroom_url, c.floor, c.room_number, c.school_year_id, \
            COALESCE(y.label, ''), c.status FROM classrooms c \
            LEFT JOIN classroom_students cs ON cs.classroom_id = c.id \
            LEFT JOIN school_years y ON y.id = c.school_year_id \
            WHERE c.teacher_sub = $1 \
            GROUP BY c.id, c.name, c.description, c.google_classroom_url, c.floor, \
            c.room_number, c.school_year_id, y.label, c.status \
            ORDER BY y.label DESC, c.name")
            .bind(&u.sub).fetch_all(&st.pool).await.unwrap_or_default()
    };
    Ok(Json(serde_json::json!({ "classrooms": rows.iter().map(|r| serde_json::json!({
        "id": r.0, "name": r.1, "student_count": r.2, "description": r.3,
        "google_classroom_url": r.4, "floor": r.5, "room_number": r.6,
        "school_year_id": r.7, "school_year_label": r.8, "status": r.9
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
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO classrooms (name, teacher_sub, created_at, description, \
         google_classroom_url, floor, room_number, school_year_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id")
        .bind(b.name.trim()).bind(&u.sub).bind(auth::now())
        .bind(b.description.trim()).bind(b.google_classroom_url.trim())
        .bind(b.floor.trim()).bind(b.room_number.trim()).bind(b.school_year_id)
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
    sqlx::query("UPDATE classrooms SET name = $1, description = $2, \
                 google_classroom_url = $3, floor = $4, room_number = $5, \
                 school_year_id = $6 WHERE id = $7")
        .bind(b.name.trim()).bind(b.description.trim())
        .bind(b.google_classroom_url.trim()).bind(b.floor.trim())
        .bind(b.room_number.trim()).bind(b.school_year_id).bind(id)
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
    if !is_site(&u)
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
    pin: Option<String>,
}

fn invite_json(r: &(i64, String, String, String, String, Option<i64>, Option<i64>,
                     String, i64, i64, String), now: i64) -> serde_json::Value {
    let status = if r.7 == "pending" && r.8 <= now { "expired" } else { &r.7 };
    serde_json::json!({
        "id": r.0, "role": r.1, "email": r.2, "username": r.3,
        "display_name": r.4, "student_id": r.5, "classroom_id": r.6,
        "status": status, "expires_at": r.8, "created_at": r.9,
        "claimed_sub": r.10,
    })
}

const INVITE_COLS: &str = "id, role_intent, email, username, display_name, \
    student_id, classroom_id, status, expires_at, created_at, claimed_sub";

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
    let mut student_id = b.student_id;
    match role.as_str() {
        "teacher" => {
            if !is_teacher(&u) {
                return Err(err(StatusCode::FORBIDDEN, "only teachers invite teachers"));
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
         student_id, classroom_id, inviter_sub, expires_at, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id")
        .bind(auth::hash_token(&token)).bind(&role).bind(&email).bind(&username)
        .bind(b.display_name.clone().unwrap_or_default().trim())
        .bind(student_id).bind(b.classroom_id).bind(&u.sub)
        .bind(now + INVITE_TTL_SECS).bind(now)
        .fetch_one(&st.pool).await.map_err(db_err)?;
    let base = st.auth.config.public_url.trim_end_matches('/');
    let invite_url = format!("{base}/?invite={token}");
    Ok(Json(serde_json::json!({ "ok": true, "invite": {
        "id": id, "role": role, "email": email, "username": username,
        "display_name": b.display_name.unwrap_or_default(),
        "student_id": student_id, "classroom_id": b.classroom_id,
        "status": "pending", "expires_at": now + INVITE_TTL_SECS,
        "invite_url": invite_url,
    }})))
}

pub async fn list_invites(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>) -> ApiResult {
    let rows: Vec<(i64, String, String, String, String, Option<i64>, Option<i64>,
                   String, i64, i64, String)> = if is_site(&u) {
        sqlx::query_as(&format!("SELECT {INVITE_COLS} FROM invites ORDER BY id DESC LIMIT 100"))
            .fetch_all(&st.pool).await.unwrap_or_default()
    } else {
        sqlx::query_as(&format!(
            "SELECT {INVITE_COLS} FROM invites WHERE inviter_sub = $1 ORDER BY id DESC LIMIT 100"))
            .bind(&u.sub).fetch_all(&st.pool).await.unwrap_or_default()
    };
    let now = auth::now();
    Ok(Json(serde_json::json!({
        "invites": rows.iter().map(|r| invite_json(r, now)).collect::<Vec<_>>() })))
}

pub async fn revoke_invite(State(st): State<AppState>,
    Extension(u): Extension<CurrentUser>, Path(id): Path<i64>) -> ApiResult {
    let inviter: Option<String> = sqlx::query_scalar(
        "SELECT inviter_sub FROM invites WHERE id = $1")
        .bind(id).fetch_optional(&st.pool).await.ok().flatten();
    match inviter {
        Some(owner) if is_site(&u) || owner == u.sub => {}
        _ => return Err(err(StatusCode::NOT_FOUND, "invite not found")),
    }
    sqlx::query("UPDATE invites SET status = 'revoked' WHERE id = $1 AND status = 'pending'")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Apply one invite's association for the claiming sub. Returns
/// Err(reason) without consuming the invite on a hard conflict.
async fn apply_invite(pool: &crate::db::Pool, role: &str,
    student_id: Option<i64>, classroom_id: Option<i64>, sub: &str)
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
        _ => {} // teacher: association is the Janus grant itself
    }
    Ok(())
}

type InviteRow = (i64, String, Option<i64>, Option<i64>, String, i64);

async fn claim_row(pool: &crate::db::Pool, row: &InviteRow, sub: &str)
    -> Result<serde_json::Value, String> {
    let (id, role, student_id, classroom_id, status, expires_at) = row;
    if status != "pending" {
        return Err(format!("invite already {status}"));
    }
    if *expires_at <= auth::now() {
        return Err("invite has expired — ask for a fresh one".into());
    }
    apply_invite(pool, role, *student_id, *classroom_id, sub).await?;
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
        "SELECT id, role_intent, student_id, classroom_id, status, expires_at \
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
        "SELECT id, role_intent, student_id, classroom_id, status, expires_at \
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

}
