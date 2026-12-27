//! Pheme forum (junkpile absorbed): solid vBulletin-style class
//! discussion boards, not PHP. Persisted — the deliberate
//! opposite of ephemeral practice chat. One board per classroom,
//! teacher-created and teacher-moderated (pin/lock/delete,
//! flags). Students post in own class only; parents read (and
//! reply in) their own child's class board; nobody else sees it.
//! All scoping is server-side from classroom membership links.

use crate::{err, AppState};
use crate::auth::{self, CurrentUser};
use axum::{extract::{Extension, Path, State}, http::StatusCode, Json};
use serde::Deserialize;

type ApiResult = crate::ApiResult;

async fn board_classroom(st: &AppState, board_id: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT classroom_id FROM forum_boards WHERE id = $1")
        .bind(board_id).fetch_optional(&st.pool).await.ok().flatten()
}

/// Can user see this classroom's board? Teacher owner, enrolled
/// student (PIN profile or own sub), parent of enrolled child,
/// site admin.
async fn can_see_classroom(st: &AppState, user: &CurrentUser, classroom_id: i64) -> bool {
    if user.has(auth::ROLE_SITE) && !user.is_pin() { return true; }
    let teacher: Option<String> = sqlx::query_scalar(
        "SELECT teacher_sub FROM classrooms WHERE id = $1",
    ).bind(classroom_id).fetch_optional(&st.pool).await.ok().flatten();
    if teacher.as_deref() == Some(user.sub.as_str()) && !user.is_pin() { return true; }
    if let Some(pid) = user.profile_id {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM classroom_students WHERE classroom_id = $1 AND student_id = $2",
        ).bind(classroom_id).bind(pid).fetch_one(&st.pool).await.unwrap_or(0);
        if n > 0 { return true; }
    }
    if user.has(auth::ROLE_PARENT) && !user.is_pin() {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM classroom_students cs \
             JOIN parent_links pl ON pl.student_id = cs.student_id \
             WHERE cs.classroom_id = $1 AND pl.parent_sub = $2",
        ).bind(classroom_id).bind(&user.sub).fetch_one(&st.pool).await.unwrap_or(0);
        if n > 0 { return true; }
    }
    false
}

async fn is_moderator(st: &AppState, user: &CurrentUser, classroom_id: i64) -> bool {
    if user.is_pin() { return false; }
    if user.has(auth::ROLE_SITE) { return true; }
    let teacher: Option<String> = sqlx::query_scalar(
        "SELECT teacher_sub FROM classrooms WHERE id = $1",
    ).bind(classroom_id).fetch_optional(&st.pool).await.ok().flatten();
    teacher.as_deref() == Some(user.sub.as_str())
}

async fn require_board(st: &AppState, user: &CurrentUser, board_id: i64)
    -> Result<i64, (StatusCode, Json<serde_json::Value>)>
{
    let cid = board_classroom(st, board_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "board not found"))?;
    if !can_see_classroom(st, user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "that class board is not yours to see"));
    }
    Ok(cid)
}

pub async fn list_boards(State(st): State<AppState>, Extension(user): Extension<CurrentUser>)
    -> ApiResult
{
    let rows: Vec<(i64, i64, String, String, String)> = sqlx::query_as(
        "SELECT b.id, b.classroom_id, b.title, b.description, c.name \
         FROM forum_boards b JOIN classrooms c ON c.id = b.classroom_id ORDER BY b.title",
    ).fetch_all(&st.pool).await.unwrap_or_default();
    let mut out = Vec::new();
    for r in rows {
        if can_see_classroom(&st, &user, r.1).await {
            out.push(serde_json::json!({"id": r.0, "classroom_id": r.1,
                "title": r.2, "description": r.3, "classroom_name": r.4,
                "moderator": is_moderator(&st, &user, r.1).await}));
        }
    }
    Ok(Json(serde_json::json!({ "boards": out })))
}

#[derive(Deserialize)]
pub struct BoardReq { classroom_id: i64, title: String, description: Option<String> }

pub async fn create_board(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                          Json(req): Json<BoardReq>) -> ApiResult {
    if !is_moderator(&st, &user, req.classroom_id).await {
        return Err(err(StatusCode::FORBIDDEN, "only the classroom's teacher creates its board"));
    }
    let title = req.title.trim();
    if title.is_empty() || title.len() > 120 {
        return Err(err(StatusCode::BAD_REQUEST, "board title required (max 120 chars)"));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO forum_boards (classroom_id, title, description, created_by, created_at) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT(classroom_id) DO UPDATE SET title = excluded.title, \
         description = excluded.description RETURNING id",
    ).bind(req.classroom_id).bind(title)
     .bind(req.description.unwrap_or_default()).bind(&user.sub).bind(auth::now())
     .fetch_one(&st.pool).await.map_err(crate::db_err)?;
    Ok(Json(serde_json::json!({ "id": id })))
}

pub async fn list_threads(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                          Path(board_id): Path<i64>) -> ApiResult {
    require_board(&st, &user, board_id).await?;
    let rows: Vec<(i64, String, String, i64, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT t.id, t.title, t.author_name, t.pinned, t.locked, t.created_at, t.last_post_at, \
         (SELECT COUNT(*) FROM forum_posts p WHERE p.thread_id = t.id AND p.deleted = 0) \
         FROM forum_threads t WHERE t.board_id = $1 AND t.deleted = 0 \
         ORDER BY t.pinned DESC, t.last_post_at DESC",
    ).bind(board_id).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "threads": rows.iter().map(|r| serde_json::json!({
        "id": r.0, "title": r.1, "author_name": r.2, "pinned": r.3 == 1,
        "locked": r.4 == 1, "created_at": r.5, "last_post_at": r.6, "posts": r.7,
    })).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct ThreadReq { title: String, body: String }

fn clean_body(body: &str) -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    let b = body.trim();
    if b.is_empty() || b.len() > 5000 {
        return Err(err(StatusCode::BAD_REQUEST, "post required (max 5000 chars)"));
    }
    Ok(b.to_string())
}

pub async fn create_thread(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                           Path(board_id): Path<i64>, Json(req): Json<ThreadReq>) -> ApiResult {
    require_board(&st, &user, board_id).await?;
    let title = req.title.trim();
    if title.is_empty() || title.len() > 160 {
        return Err(err(StatusCode::BAD_REQUEST, "thread title required (max 160 chars)"));
    }
    let body = clean_body(&req.body)?;
    let now = auth::now();
    let tid: i64 = sqlx::query_scalar(
        "INSERT INTO forum_threads (board_id, title, author_sub, author_name, \
         author_profile_id, created_at, last_post_at) VALUES ($1,$2,$3,$4,$5,$6,$6) RETURNING id",
    ).bind(board_id).bind(title).bind(&user.sub).bind(&user.display_name)
     .bind(user.profile_id.unwrap_or(0)).bind(now)
     .fetch_one(&st.pool).await.map_err(crate::db_err)?;
    insert_post(&st, &user, tid, &body).await?;
    Ok(Json(serde_json::json!({ "id": tid })))
}

async fn insert_post(st: &AppState, user: &CurrentUser, thread_id: i64, body: &str)
    -> Result<i64, (StatusCode, Json<serde_json::Value>)>
{
    let now = auth::now();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO forum_posts (thread_id, body, author_sub, author_name, \
         author_profile_id, created_at) VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
    ).bind(thread_id).bind(body).bind(&user.sub).bind(&user.display_name)
     .bind(user.profile_id.unwrap_or(0)).bind(now)
     .fetch_one(&st.pool).await.map_err(crate::db_err)?;
    let _ = sqlx::query("UPDATE forum_threads SET last_post_at = $1 WHERE id = $2")
        .bind(now).bind(thread_id).execute(&st.pool).await;
    Ok(id)
}

async fn thread_board(st: &AppState, thread_id: i64) -> Option<(i64, i64, i64)> {
    // (board_id, locked, deleted)
    sqlx::query_as("SELECT board_id, locked, deleted FROM forum_threads WHERE id = $1")
        .bind(thread_id).fetch_optional(&st.pool).await.ok().flatten()
}

pub async fn get_thread(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                        Path(thread_id): Path<i64>) -> ApiResult {
    let (board_id, locked, deleted) = thread_board(&st, thread_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "thread not found"))?;
    if deleted == 1 { return Err(err(StatusCode::NOT_FOUND, "thread not found")); }
    let cid = require_board(&st, &user, board_id).await?;
    let title: String = sqlx::query_scalar("SELECT title FROM forum_threads WHERE id = $1")
        .bind(thread_id).fetch_one(&st.pool).await.unwrap_or_default();
    let rows: Vec<(i64, String, String, String, i64, i64)> = sqlx::query_as(
        "SELECT id, body, author_name, author_sub, author_profile_id, created_at \
         FROM forum_posts WHERE thread_id = $1 AND deleted = 0 ORDER BY created_at, id",
    ).bind(thread_id).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "id": thread_id, "board_id": board_id, "title": title, "locked": locked == 1,
        "moderator": is_moderator(&st, &user, cid).await,
        "posts": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "body": r.1, "author_name": r.2, "created_at": r.5,
            "mine": r.3 == user.sub && (!user.is_pin() || r.4 == user.profile_id.unwrap_or(0)),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct PostReq { body: String }

pub async fn create_post(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                         Path(thread_id): Path<i64>, Json(req): Json<PostReq>) -> ApiResult {
    let (board_id, locked, deleted) = thread_board(&st, thread_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "thread not found"))?;
    if deleted == 1 { return Err(err(StatusCode::NOT_FOUND, "thread not found")); }
    let cid = require_board(&st, &user, board_id).await?;
    if locked == 1 && !is_moderator(&st, &user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "this thread is locked by the teacher"));
    }
    let id = insert_post(&st, &user, thread_id, &clean_body(&req.body)?).await?;
    Ok(Json(serde_json::json!({ "id": id })))
}

#[derive(Deserialize)]
pub struct ModerateReq { action: String }

pub async fn moderate_thread(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                             Path(thread_id): Path<i64>, Json(req): Json<ModerateReq>) -> ApiResult {
    let (board_id, _, _) = thread_board(&st, thread_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "thread not found"))?;
    let cid = board_classroom(&st, board_id).await.unwrap_or(0);
    if !is_moderator(&st, &user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "teacher moderation only"));
    }
    let sql = match req.action.as_str() {
        "pin" => "UPDATE forum_threads SET pinned = 1 WHERE id = $1",
        "unpin" => "UPDATE forum_threads SET pinned = 0 WHERE id = $1",
        "lock" => "UPDATE forum_threads SET locked = 1 WHERE id = $1",
        "unlock" => "UPDATE forum_threads SET locked = 0 WHERE id = $1",
        "delete" => "UPDATE forum_threads SET deleted = 1 WHERE id = $1",
        _ => return Err(err(StatusCode::BAD_REQUEST, "unknown moderation action")),
    };
    sqlx::query(sql).bind(thread_id).execute(&st.pool).await.map_err(crate::db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn post_thread(st: &AppState, post_id: i64) -> Option<(i64, String, i64)> {
    sqlx::query_as("SELECT thread_id, author_sub, author_profile_id FROM forum_posts WHERE id = $1")
        .bind(post_id).fetch_optional(&st.pool).await.ok().flatten()
}

pub async fn delete_post(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                         Path(post_id): Path<i64>) -> ApiResult {
    let (thread_id, author_sub, author_pid) = post_thread(&st, post_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "post not found"))?;
    let (board_id, _, _) = thread_board(&st, thread_id).await.unwrap_or((0, 0, 0));
    let cid = board_classroom(&st, board_id).await.unwrap_or(0);
    let mine = author_sub == user.sub
        && (!user.is_pin() || author_pid == user.profile_id.unwrap_or(0));
    if !mine && !is_moderator(&st, &user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "only the author or teacher can delete this post"));
    }
    sqlx::query("UPDATE forum_posts SET deleted = 1 WHERE id = $1")
        .bind(post_id).execute(&st.pool).await.map_err(crate::db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct FlagReq { reason: Option<String> }

pub async fn flag_post(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                       Path(post_id): Path<i64>, Json(req): Json<FlagReq>) -> ApiResult {
    let (thread_id, _, _) = post_thread(&st, post_id).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "post not found"))?;
    let (board_id, _, _) = thread_board(&st, thread_id).await.unwrap_or((0, 0, 0));
    require_board(&st, &user, board_id).await?;
    sqlx::query(
        "INSERT INTO forum_flags (post_id, flagged_by, reason, created_at) VALUES ($1,$2,$3,$4)",
    ).bind(post_id).bind(&user.sub)
     .bind(req.reason.unwrap_or_default().chars().take(300).collect::<String>())
     .bind(auth::now()).execute(&st.pool).await.map_err(crate::db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "note": "flagged for the teacher" })))
}

pub async fn list_flags(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                        Path(board_id): Path<i64>) -> ApiResult {
    let cid = require_board(&st, &user, board_id).await?;
    if !is_moderator(&st, &user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "teacher moderation only"));
    }
    let rows: Vec<(i64, i64, String, String, i64, String, String)> = sqlx::query_as(
        "SELECT f.id, f.post_id, f.flagged_by, f.reason, f.created_at, p.body, p.author_name \
         FROM forum_flags f JOIN forum_posts p ON p.id = f.post_id \
         JOIN forum_threads t ON t.id = p.thread_id \
         WHERE t.board_id = $1 AND f.resolved = 0 ORDER BY f.created_at",
    ).bind(board_id).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({ "flags": rows.iter().map(|r| serde_json::json!({
        "id": r.0, "post_id": r.1, "flagged_by": r.2, "reason": r.3,
        "created_at": r.4, "body": r.5, "author_name": r.6,
    })).collect::<Vec<_>>() })))
}

pub async fn resolve_flag(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                          Path(flag_id): Path<i64>) -> ApiResult {
    let board_id: Option<i64> = sqlx::query_scalar(
        "SELECT t.board_id FROM forum_flags f JOIN forum_posts p ON p.id = f.post_id \
         JOIN forum_threads t ON t.id = p.thread_id WHERE f.id = $1",
    ).bind(flag_id).fetch_optional(&st.pool).await.ok().flatten();
    let cid = board_classroom(&st, board_id.unwrap_or(0)).await.unwrap_or(0);
    if !is_moderator(&st, &user, cid).await {
        return Err(err(StatusCode::FORBIDDEN, "teacher moderation only"));
    }
    sqlx::query("UPDATE forum_flags SET resolved = 1 WHERE id = $1")
        .bind(flag_id).execute(&st.pool).await.map_err(crate::db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
