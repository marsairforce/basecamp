//! Marsairforce's Basecamp — Ontario curriculum practice, K–12.
//!
//! One Rust binary: axum API + SQLite/Postgres working store,
//! SvelteKit SPA served by nginx in Docker (vite dev proxy
//! locally). Modules: `auth` (Janus OIDC / student PIN / demo),
//! `engine` (activity generation, grading, coin/mastery/streak
//! rules), `seed` (seed CSV + user overlay lifecycle), `db`
//! (backend selection: DATABASE_URL + BASECAMP_DB_SCHEMA), and
//! `backend` (Settings database-backend migration wizard + CLI
//! twin). This file is routes and handlers; business rules that
//! can be pure live in `engine` so they are unit-tested without
//! a database.

mod auth;
mod backpack;
mod chat;
mod backend;
mod db;
mod engine;
mod forum;
mod people;
mod seed;

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use auth::{AuthConfig, AuthState, CurrentUser};
use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use engine::Skill;
use serde::Deserialize;
use db::Pool;
use std::collections::HashMap;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) pool: Pool,
    pub(crate) auth: AuthState,
    pub(crate) chat: chat::ChatState,
    secret: String,
}

pub(crate) type ApiResult = Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)>;

pub(crate) fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(serde_json::json!({ "error": msg })))
}
pub(crate) fn db_err(e: sqlx::Error) -> (StatusCode, Json<serde_json::Value>) {
    err(StatusCode::INTERNAL_SERVER_ERROR, &format!("database error: {e}"))
}

pub(crate) fn hash_pin(pin: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    Ok(Argon2::default()
        .hash_password(pin.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .to_string())
}
fn verify_pin(pin: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pin.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

pub(crate) async fn load_skills(pool: &Pool) -> Result<Vec<Skill>, sqlx::Error> {
    let rows: Vec<(String, String, String, String, i64, String, String, String, String, String)> =
        sqlx::query_as(
            "SELECT slug, name, subject, strand, grade, expectation, template, \
             params_json, prereqs, template_version FROM skills \
             WHERE deleted = 0 ORDER BY subject, grade, slug",
        ).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|r| Skill {
        slug: r.0, name: r.1, subject: r.2, strand: r.3, grade: r.4,
        expectation: r.5, template: r.6,
        params: serde_json::from_str(&r.7).unwrap_or_default(),
        prereqs: r.8.split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect(),
        template_version: r.9,
    }).collect())
}

pub(crate) async fn load_words(pool: &Pool) -> Vec<(String, i64, String, String)> {
    sqlx::query_as("SELECT word, level, kind, hint FROM words WHERE deleted = 0")
        .fetch_all(pool).await.unwrap_or_default()
}

pub(crate) fn skill_json(s: &Skill, for_student: bool) -> serde_json::Value {
    // Students never see nominal grade or expectation codes.
    if for_student {
        serde_json::json!({
            "slug": s.slug, "name": s.name, "subject": s.subject,
            "strand": s.strand, "template": s.template,
        })
    } else {
        serde_json::json!({
            "slug": s.slug, "name": s.name, "subject": s.subject,
            "strand": s.strand, "grade": s.grade, "expectation": s.expectation,
            "template": s.template, "params": s.params, "prereqs": s.prereqs,
        })
    }
}

async fn balance(pool: &Pool, student_id: i64) -> i64 {
    sqlx::query_scalar("SELECT CAST(COALESCE(SUM(delta), 0) AS BIGINT) FROM ledger WHERE student_id = $1")
        .bind(student_id).fetch_one(pool).await.unwrap_or(0)
}

async fn mastery_map(pool: &Pool, student_id: i64) -> HashMap<String, String> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT skill, state FROM mastery WHERE student_id = $1",
    ).bind(student_id).fetch_all(pool).await.unwrap_or_default();
    rows.into_iter().collect()
}

async fn streak_of(pool: &Pool, student_id: i64) -> i64 {
    let days: Vec<String> = sqlx::query_scalar(
        "SELECT day FROM plan_days WHERE student_id = $1 AND completed = 1",
    ).bind(student_id).fetch_all(pool).await.unwrap_or_default();
    let nums: Vec<i64> = days.iter().map(|d| auth::day_number(d)).collect();
    engine::streak(&nums, auth::day_number(&auth::today()))
}


// ---------- public: health, kiosk, answer, picker, logins ----------

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true, "app": "basecamp" }))
}

async fn kiosk_skills(State(st): State<AppState>) -> ApiResult {
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({
        "skills": skills.iter().map(|s| skill_json(s, true)).collect::<Vec<_>>()
    })))
}

#[derive(Deserialize)]
struct StartSet {
    skill: Option<String>,
    subject: Option<String>,
    level: Option<i64>,
    count: Option<usize>,
}

/// Shared set generation. Kiosk and persistent play use the same
/// engine; only the bookkeeping differs (kiosk records nothing).
async fn make_set(st: &AppState, req: &StartSet) -> Result<serde_json::Value, (StatusCode, Json<serde_json::Value>)> {
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let skill = if let Some(slug) = &req.skill {
        skills.iter().find(|s| &s.slug == slug)
    } else {
        // Kiosk topic+level: pick the skill nearest the level in subject.
        let subject = req.subject.as_deref().unwrap_or("mathematics");
        let level = req.level.unwrap_or(2);
        skills.iter().filter(|s| s.subject == subject)
            .min_by_key(|s| (s.grade - level).abs())
    }.ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let count = req.count.unwrap_or(10).clamp(3, 30);
    let words = load_words(&st.pool).await;
    let items = engine::generate(&st.secret, skill, count, &words);
    Ok(serde_json::json!({
        "skill": skill_json(skill, true),
        "items": items,
    }))
}

async fn kiosk_start(State(st): State<AppState>, Json(req): Json<StartSet>) -> ApiResult {
    Ok(Json(make_set(&st, &req).await?))
}

#[derive(Deserialize)]
struct AnswerReq {
    token: String,
    response: String,
}

async fn answer(State(st): State<AppState>, Json(req): Json<AnswerReq>) -> ApiResult {
    match engine::grade(&st.secret, &req.token, &req.response) {
        Some((correct, explanation, misconception)) => Ok(Json(serde_json::json!({
            "correct": correct, "explanation": explanation,
            "misconception": misconception,
        }))),
        None => Err(err(StatusCode::BAD_REQUEST, "invalid item token")),
    }
}

async fn picker(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    // Remembered device: only profile ids carried by a validly
    // signed remember cookie are offered in Janus mode — an
    // unsigned/forged cookie is an empty picker, never a way to
    // enumerate another family's student. Standalone mode keeps
    // its demo behavior: every seeded/created student profile is
    // offered, signed cookie or not (there is no real account
    // boundary to protect in demo mode).
    let rows: Vec<(i64, String, String)> = if st.auth.is_janus() {
        let ids = auth::remembered_ids(&st.auth, &headers);
        if ids.is_empty() {
            vec![]
        } else {
            let placeholders = (1..=ids.len())
                .map(|i| format!("${i}")).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "SELECT id, display_name, avatar FROM profiles \
                 WHERE id IN ({placeholders}) AND kind = 'student' \
                 AND enabled = 1 AND pin_hash IS NOT NULL"
            );
            let mut q = sqlx::query_as::<_, (i64, String, String)>(&sql);
            for id in &ids { q = q.bind(id); }
            let mut rows = q.fetch_all(&st.pool).await.unwrap_or_default();
            // Preserve remembered order (most recent first).
            rows.sort_by_key(|r| ids.iter().position(|i| *i == r.0).unwrap_or(usize::MAX));
            rows
        }
    } else {
        sqlx::query_as("SELECT id, display_name, avatar FROM profiles \
                        WHERE kind = 'student' AND enabled = 1 AND pin_hash IS NOT NULL ORDER BY id")
            .fetch_all(&st.pool).await.unwrap_or_default()
    };
    Ok(Json(serde_json::json!({
        "profiles": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "display_name": r.1, "avatar": r.2,
        })).collect::<Vec<_>>(),
        "mode": if st.auth.is_janus() { "janus" } else { "standalone" },
    })))
}

#[derive(Deserialize)]
struct PinLogin {
    profile_id: i64,
    pin: String,
}

async fn login_pin(State(st): State<AppState>, headers: HeaderMap, Json(req): Json<PinLogin>) -> Response {
    if !st.auth.pin_rate_ok(req.profile_id) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many tries; wait a minute").into_response();
    }
    let row: Option<(String, Option<String>, i64, i64, i64)> = sqlx::query_as(
        "SELECT janus_sub, pin_hash, pin_failures, pin_locked_until, enabled \
         FROM profiles WHERE id = $1 AND kind = 'student'",
    ).bind(req.profile_id).fetch_optional(&st.pool).await.ok().flatten();
    let Some((sub, pin_hash, failures, locked_until, enabled)) = row else {
        return err(StatusCode::UNAUTHORIZED, "profile not found").into_response();
    };
    if enabled == 0 {
        return err(StatusCode::FORBIDDEN, "this profile is turned off").into_response();
    }
    if locked_until > auth::now() {
        return err(StatusCode::TOO_MANY_REQUESTS, "locked after too many wrong PINs; ask a parent").into_response();
    }
    let ok = pin_hash.as_deref().map(|h| verify_pin(&req.pin, h)).unwrap_or(false);
    if !ok {
        let failures = failures + 1;
        let lock = if failures >= 5 { auth::now() + 15 * 60 } else { 0 };
        let _ = sqlx::query("UPDATE profiles SET pin_failures = $1, pin_locked_until = $2 WHERE id = $3")
            .bind(if lock > 0 { 0 } else { failures }).bind(lock).bind(req.profile_id)
            .execute(&st.pool).await;
        return err(StatusCode::UNAUTHORIZED, "wrong PIN").into_response();
    }
    // Janus mode: fail closed. PIN minting requires a local
    // record (app_users, refreshed at the student's own Janus
    // login) showing the student role — no record, or a record
    // without the grant, refuses. Demo/local subs never mint in
    // Janus mode. Honest limits: this checks the locally
    // recorded grant, not Janus live — Janus exposes no
    // grant-status API yet, so revoking the grant in Janus does
    // not reach PIN minting until the profile is disabled (kill
    // switch), the PIN is reset, or the student's own Janus
    // session ends and back-channel logout kills PIN sessions.
    // When a grant-status API exists, revalidate here.
    if st.auth.is_janus() {
        if auth::is_placeholder_sub(&sub) {
            return err(StatusCode::FORBIDDEN,
                "this profile is not linked to a Janus account").into_response();
        }
        let roles_json: Option<String> = sqlx::query_scalar(
            "SELECT roles_json FROM app_users WHERE sub = $1",
        ).bind(&sub).fetch_optional(&st.pool).await.ok().flatten();
        let granted = roles_json.as_deref()
            .map(|rj| auth::normalize_roles(
                &serde_json::from_str::<Vec<String>>(rj).unwrap_or_default())
                .iter().any(|r| r == auth::ROLE_STUDENT))
            .unwrap_or(false);
        if !granted {
            return err(StatusCode::FORBIDDEN,
                "student access has not been granted in Janus").into_response();
        }
    }
    let _ = sqlx::query("UPDATE profiles SET pin_failures = 0, pin_locked_until = 0 WHERE id = $1")
        .bind(req.profile_id).execute(&st.pool).await;
    match auth::mint_session(&st.auth, &sub, Some(req.profile_id), "pin",
        &[auth::ROLE_STUDENT.to_string()], None).await
    {
        Ok((token, csrf)) => {
            let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
            for c in auth::session_cookies(&st.auth, &token, &csrf, true) {
                resp.headers_mut().append(header::SET_COOKIE, c.parse().unwrap());
            }
            resp.headers_mut().append(header::SET_COOKIE,
                auth::remember_cookie(&st.auth, &auth::remembered_ids(&st.auth, &headers), req.profile_id).parse().unwrap());
            resp
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &format!("session failed: {e}")).into_response(),
    }
}

#[derive(Deserialize)]
struct DemoLogin {
    role: String,
}

async fn login_demo(State(st): State<AppState>, Json(req): Json<DemoLogin>) -> Response {
    if st.auth.is_janus() {
        return err(StatusCode::FORBIDDEN, "demo login is disabled in Janus mode").into_response();
    }
    let (sub, roles): (&str, Vec<String>) = match req.role.as_str() {
        "parent" => ("demo-parent", vec![auth::ROLE_PARENT.into()]),
        "teacher" => ("demo-teacher", vec![auth::ROLE_TEACHER.into()]),
        "content_admin" => ("demo-content", vec![auth::ROLE_CONTENT.into()]),
        "site_admin" => ("demo-site", vec![auth::ROLE_SITE.into()]),
        "board_admin" => ("demo-board", vec![auth::ROLE_BOARD.into()]),
        "school_admin" => ("demo-school", vec![auth::ROLE_SCHOOL.into()]),
        _ => return err(StatusCode::BAD_REQUEST, "unknown demo role").into_response(),
    };
    let profile_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM profiles WHERE janus_sub = $1",
    ).bind(sub).fetch_optional(&st.pool).await.ok().flatten();
    match auth::mint_session(&st.auth, sub, profile_id, "demo", &roles, None).await {
        Ok((token, csrf)) => {
            let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
            for c in auth::session_cookies(&st.auth, &token, &csrf, false) {
                resp.headers_mut().append(header::SET_COOKIE, c.parse().unwrap());
            }
            resp
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &format!("session failed: {e}")).into_response(),
    }
}

// ---------- student ----------

async fn student_home(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let mastery = mastery_map(&st.pool, student_id).await;
    let state_of = |s: &Skill| mastery.get(&s.slug).cloned().unwrap_or_else(|| "unseen".into());
    // Frontier: not solid, prerequisites solid (or none).
    let frontier: Vec<&Skill> = skills.iter().filter(|s| {
        state_of(s) != "solid"
            && s.prereqs.iter().all(|p| mastery.get(p).map(|m| m == "solid").unwrap_or(false))
    }).collect();
    // Today's plan: one frontier set per parent-chosen plan
    // subject + a due review. Balancing is per-subject credit
    // targets, so >2 subjects needs no special case.
    let plan_subjects = goal_subjects(&st.pool, student_id).await;
    let subjects = load_subjects(&st.pool).await;
    let subject_name = |slug: &str| subjects.iter()
        .find(|x| x["slug"] == slug)
        .map(|x| format!("{} {}", x["icon"].as_str().unwrap_or(""),
            x["name"].as_str().unwrap_or(slug)))
        .unwrap_or_else(|| slug.to_string());
    // Trail Check levels set the frontier estimate per subject;
    // without a check, frontier median / grade 4 start.
    let arena_level_map = arena_levels(&st.pool, student_id).await;
    let estimate_of = |subject: &str| -> f64 {
        if let Some(l) = arena_level_map.get(subject) { return *l; }
        let mut grades: Vec<i64> = frontier.iter()
            .filter(|s| s.subject == subject).map(|s| s.grade).collect();
        grades.sort_unstable();
        grades.get(grades.len() / 2).map(|g| *g as f64).unwrap_or(4.0)
    };
    let recommended_slugs: Vec<String> = sqlx::query_scalar(
        "SELECT skill FROM recommendations WHERE student_id = $1 AND done = 0",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    // Plan fills from the frontier: up to 3 sets per goal
    // subject (round-robin so subjects balance), nearest the
    // measured level first, never duplicating the Recommended
    // shelf (assigned work stays its own distinct shelf).
    let mut plan: Vec<serde_json::Value> = Vec::new();
    let mut planned: Vec<String> = Vec::new();
    for round in 0..3 {
        for (subject, _) in &plan_subjects {
            let est = estimate_of(subject);
            let mut cands: Vec<&&Skill> = frontier.iter()
                .filter(|s| &s.subject == subject
                    && !planned.contains(&s.slug)
                    && !recommended_slugs.contains(&s.slug))
                .collect();
            cands.sort_by(|a, b| {
                let da = ((a.grade as f64) - est).abs();
                let db = ((b.grade as f64) - est).abs();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.grade.cmp(&b.grade)).then(a.slug.cmp(&b.slug))
            });
            if let Some(s) = cands.first() {
                planned.push(s.slug.clone());
                plan.push(serde_json::json!({
                    "skill": skill_json(s, true),
                    "why": if round == 0 { "next on your path" }
                           else { "keep the trail going" },
                    "state": state_of(s),
                }));
            }
        }
    }
    let due: Vec<String> = sqlx::query_scalar(
        "SELECT skill FROM mastery WHERE student_id = $1 AND state = 'solid' \
         AND review_due > 0 AND review_due <= $2 LIMIT 1",
    ).bind(student_id).bind(auth::now()).fetch_all(&st.pool).await.unwrap_or_default();
    for slug in due {
        if let Some(s) = skills.iter().find(|s| s.slug == slug) {
            plan.push(serde_json::json!({
                "skill": skill_json(s, true), "why": "review to keep it solid",
                "state": "review",
            }));
        }
    }
    // Recommended shelf: assignments from ALL the student's
    // teachers/classes (multi-class enrolment is normal), each
    // labelled by who assigned it and from which classroom /
    // school, so two teachers' work never blurs together.
    let recs: Vec<(i64, String, String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT r.id, r.skill, r.note, r.source, r.by_sub, r.classroom_name, \
         r.school_name, r.board_name FROM recommendations r \
         WHERE r.student_id = $1 AND r.done = 0 ORDER BY r.created_at DESC",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let assigner_names: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT sub, display_name, username FROM app_users")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let profile_names: Vec<(String, String)> = sqlx::query_as(
        "SELECT janus_sub, display_name FROM profiles")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let name_of = |sub: &str| assigner_names.iter().find(|n| n.0 == sub)
        .map(|n| if !n.1.is_empty() { n.1.clone() } else { n.2.clone() })
        .filter(|n| !n.is_empty())
        .or_else(|| profile_names.iter().find(|n| n.0 == sub).map(|n| n.1.clone()))
        .unwrap_or_else(|| sub.to_string());
    let recommended: Vec<serde_json::Value> = recs.iter()
        .filter_map(|(id, slug, note, source, by_sub, classroom_name, school_name, board_name)| {
        skills.iter().find(|s| &s.slug == slug).map(|s| serde_json::json!({
            "id": id, "skill": skill_json(s, true), "note": note, "source": source,
            "assigned_by": name_of(by_sub),
            "classroom_name": classroom_name, "school_name": school_name,
            "board_name": board_name,
        }))
    }).collect();
    let badges: Vec<String> = sqlx::query_scalar(
        "SELECT skill FROM badges WHERE student_id = $1 ORDER BY awarded_at",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let goals: (i64, i64, i64) = sqlx::query_as(
        "SELECT minutes_math, minutes_language, days_per_week FROM goals WHERE student_id = $1",
    ).bind(student_id).fetch_optional(&st.pool).await.ok().flatten()
        .unwrap_or((15, 15, 5));
    let credit: Vec<(String, f64)> = sqlx::query_as(
        "SELECT subject, CAST(COALESCE(SUM(credit_minutes), 0) AS DOUBLE PRECISION) FROM sets_completed \
         WHERE student_id = $1 AND day = $2 GROUP BY subject",
    ).bind(student_id).bind(auth::today()).fetch_all(&st.pool).await.unwrap_or_default();
    let credit_of = |subject: &str| credit.iter()
        .find(|(s, _)| s == subject).map(|(_, v)| *v).unwrap_or(0.0);
    let best_rows: Vec<(String, f64)> = sqlx::query_as(
        "SELECT skill, CAST(best_accuracy AS DOUBLE PRECISION) \
         FROM module_best WHERE student_id = $1",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let plan_done: i64 = sqlx::query_scalar(
        "SELECT completed FROM plan_days WHERE student_id = $1 AND day = $2",
    ).bind(student_id).bind(auth::today()).fetch_optional(&st.pool).await
        .ok().flatten().unwrap_or(0);
    Ok(Json(serde_json::json!({
        "plan": plan,
        "recommended": recommended,
        "pick_anything": skills.iter().map(|s| {
                let mut v = skill_json(s, true);
                let state = state_of(s);
                let unlocked = s.prereqs.iter().all(|p|
                    mastery.get(p).map(|m| m == "solid").unwrap_or(false));
                let est = estimate_of(&s.subject);
                // Frontier-appropriate default: unlocked, near the
                // measured level (Trail Check sets it), or already
                // solid for review. Grade 9 ENG1W does not greet a
                // young student by default; Show more reveals all.
                let appropriate = state == "solid"
                    || (unlocked && (s.grade as f64) <= est + 1.5
                        && (s.grade as f64) >= est - 3.0);
                v["state"] = serde_json::json!(state);
                v["unlocked"] = serde_json::json!(unlocked);
                v["appropriate"] = serde_json::json!(appropriate);
                v["best_accuracy"] = serde_json::json!(
                    best_rows.iter().find(|(slug, _)| slug == &s.slug).map(|(_, b)| *b));
                v
        }).collect::<Vec<_>>(),
        "backpack": backpack::home_payload(&st, student_id, &skills, &plan, &recommended).await,
        "arena_runs": arena_runs(&st.pool, student_id).await,
        "subjects": subjects.iter()
            .filter(|x| x["skill_count"].as_i64().unwrap_or(0) > 0)
            .map(|x| serde_json::json!({
                "slug": x["slug"], "name": x["name"], "icon": x["icon"] }))
            .collect::<Vec<_>>(),
        "badges": badges.iter().filter_map(|slug|
            skills.iter().find(|s| &s.slug == slug)
                .map(|s| serde_json::json!({"slug": slug, "name": s.name})))
            .collect::<Vec<_>>(),
        "balance": balance(&st.pool, student_id).await,
        "streak": streak_of(&st.pool, student_id).await,
        "calendar": people::calendar_payload(&st, &user).await,
        "goals": {
            "minutes_math": goals.0, "minutes_language": goals.1,
            "days_per_week": goals.2,
            "credit_math": credit_of("mathematics"),
            "credit_language": credit_of("language"),
            "subjects": plan_subjects.iter().map(|(slug, minutes)| serde_json::json!({
                "subject": slug, "label": subject_name(slug),
                "minutes": minutes, "credit": credit_of(slug),
            })).collect::<Vec<_>>(),
            "plan_done_today": plan_done == 1,
        },
    })))
}

#[derive(Deserialize)]
pub(crate) struct CompleteSet {
    pub(crate) skill: String,
    pub(crate) results: Vec<ItemResult>,
    /// How the student got here: plan | self | teacher | parent.
    /// Absent (old client) = self, unless a pending assignment for
    /// this skill is fulfilled by the set (see below).
    pub(crate) source: Option<String>,
    pub(crate) recommendation_id: Option<i64>,
}
#[derive(Deserialize)]
pub(crate) struct ItemResult {
    pub(crate) first_try_correct: bool,
    pub(crate) final_correct: bool,
    pub(crate) hints: i64,
    pub(crate) ms: i64,
    pub(crate) misconception: String,
    /// Typing items only: words per minute + keystroke accuracy
    /// (0..1) for this item; absent/0 for everything else.
    #[serde(default)]
    pub(crate) wpm: f64,
    #[serde(default)]
    pub(crate) typing_accuracy: f64,
}

async fn set_complete(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<CompleteSet>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    Ok(Json(complete_set_inner(&st, student_id, body).await?))
}

/// Shared set-completion semantics: a normal set and a filled
/// backpack jar are the same thing (jar of 10), so mastery,
/// coins (improvement-only), credit, badges and ledger linkage
/// all live here exactly once.
pub(crate) async fn complete_set_inner(st: &AppState, student_id: i64,
    body: CompleteSet) -> Result<serde_json::Value, (StatusCode, Json<serde_json::Value>)>
{
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let skill = skills.iter().find(|s| s.slug == body.skill)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let items = body.results.len().max(1);
    let first_correct = body.results.iter().filter(|r| r.first_try_correct).count();
    let accuracy = first_correct as f64 / items as f64;
    let avg_ms = (body.results.iter().map(|r| r.ms.clamp(0, 120_000)).sum::<i64>()
        / items as i64).max(1);
    // Typing set metrics: mean of per-item WPM/accuracy over
    // items that reported them (0 = not a typing set).
    let typing_items: Vec<&ItemResult> = body.results.iter()
        .filter(|r| r.wpm > 0.0 || r.typing_accuracy > 0.0).collect();
    let typing_wpm = if typing_items.is_empty() { 0.0 } else {
        typing_items.iter().map(|r| r.wpm.clamp(0.0, 300.0)).sum::<f64>()
            / typing_items.len() as f64 };
    let typing_accuracy = if typing_items.is_empty() { 0.0 } else {
        typing_items.iter().map(|r| r.typing_accuracy.clamp(0.0, 1.0)).sum::<f64>()
            / typing_items.len() as f64 };
    let t = auth::now();
    // Ledger linkage: an explicit recommendation wins; otherwise a
    // pending assignment for this skill is fulfilled by this set
    // (the pre-ledger behaviour), so it becomes the ledger row's
    // source. No pending assignment = plan/self as the client said.
    let mut source = match body.source.as_deref() {
        Some("plan") => "plan".to_string(),
        _ => "self".to_string(),
    };
    let mut recommendation_id: i64 = 0;
    let rec: Option<(i64, String)> = if let Some(rid) = body.recommendation_id.filter(|id| *id > 0) {
        sqlx::query_as(
            "SELECT id, source FROM recommendations \
             WHERE id = $1 AND student_id = $2 AND skill = $3 AND done = 0",
        ).bind(rid).bind(student_id).bind(&skill.slug)
        .fetch_optional(&st.pool).await.ok().flatten()
    } else {
        // Prefer a pending assignment from the stated source
        // (teacher shelf vs parent shelf), else the oldest.
        sqlx::query_as(
            "SELECT id, source FROM recommendations \
             WHERE student_id = $1 AND skill = $2 AND done = 0 \
             ORDER BY CASE WHEN source = $3 THEN 0 ELSE 1 END, created_at ASC LIMIT 1",
        ).bind(student_id).bind(&skill.slug)
        .bind(body.source.as_deref().unwrap_or(""))
        .fetch_optional(&st.pool).await.ok().flatten()
    };
    if let Some((rid, rec_source)) = rec {
        recommendation_id = rid;
        source = if rec_source.is_empty() { "assigned".into() } else { rec_source };
    }
    for r in &body.results {
        let _ = sqlx::query(
            "INSERT INTO attempts (student_id, skill, template, first_try_correct, \
             final_correct, hints, ms, misconception, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        ).bind(student_id).bind(&skill.slug).bind(&skill.template)
        .bind(r.first_try_correct as i64).bind(r.final_correct as i64)
        .bind(r.hints).bind(r.ms.clamp(0, 120_000)).bind(&r.misconception).bind(t)
        .execute(&st.pool).await;
    }
    let prev: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT state, attempts, first_correct FROM mastery WHERE student_id = $1 AND skill = $2",
    ).bind(student_id).bind(&skill.slug).fetch_optional(&st.pool).await.ok().flatten();
    let (prev_state, prev_attempts, prev_first) = prev
        .unwrap_or_else(|| ("unseen".into(), 0, 0));
    let total_attempts = prev_attempts + items as i64;
    let new_state = engine::mastery_state(&prev_state, accuracy, total_attempts);
    let already_solid = prev_state == "solid";
    let review_due = if new_state == "solid" { t + 7 * 86400 } else { 0 };
    sqlx::query(
        "INSERT INTO mastery (student_id, skill, state, attempts, first_correct, \
         best_accuracy, last_at, solid_at, review_due) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT(student_id, skill) DO UPDATE SET state = excluded.state, \
         attempts = excluded.attempts, first_correct = excluded.first_correct, \
         best_accuracy = CASE WHEN excluded.best_accuracy > mastery.best_accuracy \
                    THEN excluded.best_accuracy ELSE mastery.best_accuracy END, \
         last_at = excluded.last_at, \
         solid_at = CASE WHEN excluded.state = 'solid' AND mastery.solid_at = 0 \
                    THEN excluded.solid_at ELSE mastery.solid_at END, \
         review_due = excluded.review_due",
    ).bind(student_id).bind(&skill.slug).bind(new_state).bind(total_attempts)
    .bind(prev_first + first_correct as i64).bind(accuracy).bind(t)
    .bind(if new_state == "solid" { t } else { 0 }).bind(review_due)
    .execute(&st.pool).await.map_err(db_err)?;

    // Coins: pool paid against best result; only improvement pays.
    let best: (f64, i64, i64, i64) = sqlx::query_as(
        "SELECT best_accuracy, best_avg_ms, coins_paid, speed_bonus_paid \
         FROM module_best WHERE student_id = $1 AND skill = $2",
    ).bind(student_id).bind(&skill.slug).fetch_optional(&st.pool).await
        .ok().flatten().unwrap_or((0.0, 0, 0, 0));
    let (coin_delta, speed_bonus) = engine::coin_delta(
        accuracy, avg_ms, best.0, best.1, best.2, best.3, already_solid);
    sqlx::query(
        "INSERT INTO module_best (student_id, skill, best_accuracy, best_avg_ms, \
         coins_paid, speed_bonus_paid, best_wpm) VALUES ($1, $2, $3, $4, $5, $6, $9) \
         ON CONFLICT(student_id, skill) DO UPDATE SET \
         best_accuracy = CASE WHEN excluded.best_accuracy > module_best.best_accuracy \
             THEN excluded.best_accuracy ELSE module_best.best_accuracy END, \
         best_avg_ms = CASE WHEN excluded.best_avg_ms > 0 AND \
             (module_best.best_avg_ms = 0 OR excluded.best_avg_ms < module_best.best_avg_ms) \
             THEN excluded.best_avg_ms ELSE module_best.best_avg_ms END, \
         coins_paid = module_best.coins_paid + $7, \
         speed_bonus_paid = module_best.speed_bonus_paid + $8, \
         best_wpm = CASE WHEN excluded.best_wpm > module_best.best_wpm \
             THEN excluded.best_wpm ELSE module_best.best_wpm END",
    ).bind(student_id).bind(&skill.slug).bind(accuracy).bind(avg_ms)
    .bind(coin_delta - speed_bonus).bind(speed_bonus)
    .bind(coin_delta - speed_bonus).bind(speed_bonus).bind(typing_wpm)
    .execute(&st.pool).await.map_err(db_err)?;
    let best_wpm: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(best_wpm, 0) AS DOUBLE PRECISION) FROM module_best \
         WHERE student_id = $1 AND skill = $2",
    ).bind(student_id).bind(&skill.slug).fetch_optional(&st.pool).await
        .ok().flatten().unwrap_or(typing_wpm);
    let mut coins_earned = 0i64;
    let mut award = |delta: i64, reason: String, ref_: String| {
        coins_earned += delta;
        (delta, reason, ref_)
    };
    let mut ledger_rows: Vec<(i64, String, String)> = Vec::new();
    if coin_delta > 0 {
        ledger_rows.push(award(coin_delta,
            format!("Set: {}", skill.name), skill.slug.clone()));
    }
    // Badge on first reaching solid.
    let mut new_badge = false;
    if new_state == "solid" && !already_solid {
        let inserted = sqlx::query(
            "INSERT INTO badges (student_id, skill, awarded_at) VALUES ($1, $2, $3) \
             ON CONFLICT(student_id, skill) DO NOTHING",
        ).bind(student_id).bind(&skill.slug).bind(t).execute(&st.pool).await
            .map_err(db_err)?;
        if inserted.rows_affected() > 0 {
            new_badge = true;
            ledger_rows.push(award(15, format!("Trail marker: {}", skill.name), skill.slug.clone()));
        }
    }
    // Weighted credit, capped for solid repeats per subject per day.
    let mut credit = engine::credit_minutes(items, already_solid);
    if already_solid {
        let used: f64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(credit_minutes), 0) AS DOUBLE PRECISION) FROM sets_completed \
             WHERE student_id = $1 AND day = $2 AND subject = $3",
        ).bind(student_id).bind(auth::today()).bind(&skill.subject)
        .fetch_one(&st.pool).await.unwrap_or(0.0);
        credit = credit.min((5.0 - used).max(0.0));
    }
    let set_id: i64 = sqlx::query_scalar(
        "INSERT INTO sets_completed (student_id, skill, subject, items, accuracy, \
         avg_ms, coins, credit_minutes, created_at, day, source, recommendation_id, \
         typing_wpm, typing_accuracy) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id",
    ).bind(student_id).bind(&skill.slug).bind(&skill.subject).bind(items as i64)
    .bind(accuracy).bind(avg_ms).bind(coin_delta).bind(credit).bind(t).bind(auth::today())
    .bind(&source).bind(recommendation_id).bind(typing_wpm).bind(typing_accuracy)
    .fetch_one(&st.pool).await.map_err(db_err)?;
    if recommendation_id > 0 {
        let _ = sqlx::query(
            "UPDATE recommendations SET done = 1, done_at = $1, set_id = $2 WHERE id = $3",
        ).bind(t).bind(set_id).bind(recommendation_id).execute(&st.pool).await;
    }

    // Daily plan completion: credit target met in every
    // parent-chosen plan subject.
    let plan_subjects = goal_subjects(&st.pool, student_id).await;
    let credit_rows: Vec<(String, f64)> = sqlx::query_as(
        "SELECT subject, CAST(COALESCE(SUM(credit_minutes), 0) AS DOUBLE PRECISION) FROM sets_completed \
         WHERE student_id = $1 AND day = $2 GROUP BY subject",
    ).bind(student_id).bind(auth::today()).fetch_all(&st.pool).await.unwrap_or_default();
    let credit_of = |subject: &str| credit_rows.iter()
        .find(|(s, _)| s == subject).map(|(_, v)| *v).unwrap_or(0.0);
    let plan_met = plan_subjects.iter()
        .all(|(subject, minutes)| credit_of(subject) >= *minutes as f64);
    let mut plan_just_done = false;
    if plan_met {
        let inserted = sqlx::query(
            "INSERT INTO plan_days (student_id, day, completed) VALUES ($1, $2, 1) \
             ON CONFLICT(student_id, day) DO NOTHING",
        ).bind(student_id).bind(auth::today()).execute(&st.pool).await.map_err(db_err)?;
        if inserted.rows_affected() > 0 {
            plan_just_done = true;
            ledger_rows.push(award(10, "Today's expedition complete".into(), auth::today()));
            let streak = streak_of(&st.pool, student_id).await;
            if streak == 7 || streak == 30 {
                ledger_rows.push(award(25, format!("{streak}-day streak"), format!("streak-{streak}")));
            }
        }
    }
    for (delta, reason, ref_) in ledger_rows {
        let _ = sqlx::query(
            "INSERT INTO ledger (student_id, delta, reason, \"ref\", created_at) VALUES ($1, $2, $3, $4, $5)",
        ).bind(student_id).bind(delta).bind(reason).bind(ref_).bind(t)
        .execute(&st.pool).await;
    }
    // Backfill: shaky skill -> offer the missing prerequisite.
    let mastery = mastery_map(&st.pool, student_id).await;
    let backfill = if new_state == "shaky" {
        skill.prereqs.iter()
            .find(|p| mastery.get(*p).map(|m| m != "solid").unwrap_or(true))
            .and_then(|p| skills.iter().find(|s| &s.slug == p))
            .map(|s| skill_json(s, true))
    } else { None };
    // A completed set consumes any open jar for the skill:
    // the jar was this set, partially filled.
    let _ = sqlx::query(
        "UPDATE set_jars SET status = 'complete', completed_set_id = $1, updated_at = $2 \
         WHERE student_id = $3 AND skill = $4 AND status = 'open'",
    ).bind(set_id).bind(t).bind(student_id).bind(&skill.slug).execute(&st.pool).await;
    Ok(serde_json::json!({
        "accuracy": accuracy,
        "state": new_state,
        "coins_earned": coins_earned,
        "balance": balance(&st.pool, student_id).await,
        "new_badge": new_badge,
        "plan_done_today": plan_met,
        "plan_just_done": plan_just_done,
        "streak": streak_of(&st.pool, student_id).await,
        "backfill": backfill,
        "credit_minutes": credit,
        "typing_wpm": typing_wpm,
        "typing_accuracy": typing_accuracy,
        "best_wpm": best_wpm,
    }))
}

async fn student_store(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let rewards: Vec<(i64, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, name, price, stock, cooldown_days FROM rewards \
         WHERE student_id = $1 AND active = 1 ORDER BY price",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let ledger: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT delta, reason, created_at FROM ledger \
         WHERE student_id = $1 ORDER BY id DESC LIMIT 30",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let redemptions: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT id, name, price, status FROM redemptions \
         WHERE student_id = $1 ORDER BY id DESC LIMIT 20",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "balance": balance(&st.pool, student_id).await,
        "rewards": rewards.iter().map(|r| serde_json::json!({
            "id": r.0, "name": r.1, "price": r.2, "stock": r.3, "cooldown_days": r.4,
        })).collect::<Vec<_>>(),
        "ledger": ledger.iter().map(|r| serde_json::json!({
            "delta": r.0, "reason": r.1, "created_at": r.2,
        })).collect::<Vec<_>>(),
        "redemptions": redemptions.iter().map(|r| serde_json::json!({
            "id": r.0, "name": r.1, "price": r.2, "status": r.3,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct RedeemReq { reward_id: i64 }

async fn student_redeem(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RedeemReq>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let reward: Option<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT name, price, stock, cooldown_days FROM rewards \
         WHERE id = $1 AND student_id = $2 AND active = 1",
    ).bind(body.reward_id).bind(student_id)
    .fetch_optional(&st.pool).await.ok().flatten();
    let Some((name, price, stock, cooldown)) = reward else {
        return Err(err(StatusCode::NOT_FOUND, "reward not found"));
    };
    if stock == 0 {
        return Err(err(StatusCode::CONFLICT, "out of stock"));
    }
    if cooldown > 0 {
        let last: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(created_at) FROM redemptions WHERE reward_id = $1 AND status != 'refunded'",
        ).bind(body.reward_id).fetch_optional(&st.pool).await.ok().flatten();
        if let Some(last) = last {
            if auth::now() - last < cooldown * 86400 {
                return Err(err(StatusCode::CONFLICT, "that reward is on cooldown"));
            }
        }
    }
    if balance(&st.pool, student_id).await < price {
        return Err(err(StatusCode::CONFLICT, "not enough capers yet"));
    }
    let t = auth::now();
    sqlx::query(
        "INSERT INTO ledger (student_id, delta, reason, \"ref\", created_at) VALUES ($1, $2, $3, $4, $5)",
    ).bind(student_id).bind(-price).bind(format!("Store: {name}"))
    .bind(body.reward_id.to_string()).bind(t).execute(&st.pool).await.map_err(db_err)?;
    sqlx::query(
        "INSERT INTO redemptions (reward_id, student_id, name, price, status, created_at) \
         VALUES ($1, $2, $3, $4, 'pending', $5)",
    ).bind(body.reward_id).bind(student_id).bind(&name).bind(price).bind(t)
    .execute(&st.pool).await.map_err(db_err)?;
    // Notify linked parents: time to pay up.
    let parents: Vec<String> = sqlx::query_scalar(
        "SELECT parent_sub FROM parent_links WHERE student_id = $1",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    for parent in parents {
        let _ = sqlx::query(
            "INSERT INTO notifications (sub, text, created_at) VALUES ($1, $2, $3)",
        ).bind(parent)
        .bind(format!("{} redeemed “{name}” for {price} capers — time to pay up!", user.display_name))
        .bind(t).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({
        "ok": true, "balance": balance(&st.pool, student_id).await,
    })))
}

// ---------- Trail Check (arena diagnostic) ----------
//
// Adaptive check, IXL-arena style, Basecamp name Trail Check:
// random items from skills across grades, staircase up/down by
// right/wrong, level estimate on the curriculum number line,
// stored runs charted over time. No coins (assessment is not
// farmable) and arena answers never write mastery — practice
// does that. Run state travels in a signed token (same HMAC
// shape as item tokens), bound to the student, so the client
// cannot fabricate a level; only completed runs persist.

fn arena_sign(secret: &str, payload: &serde_json::Value) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    let body = URL_SAFE_NO_PAD.encode(payload.to_string());
    let mac = Sha256::digest(format!("{secret}.arena.{body}").as_bytes());
    format!("{body}.{}", URL_SAFE_NO_PAD.encode(mac))
}

fn arena_verify(secret: &str, token: &str) -> Option<serde_json::Value> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    let (body, mac) = token.rsplit_once('.')?;
    let expect = URL_SAFE_NO_PAD.encode(
        Sha256::digest(format!("{secret}.arena.{body}").as_bytes()));
    if expect != mac { return None; }
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()
}

async fn arena_runs(pool: &Pool, student_id: i64) -> Vec<serde_json::Value> {
    let rows: Vec<(i64, String, f64, f64, f64, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, subject, CAST(level AS DOUBLE PRECISION), \
         CAST(band_low AS DOUBLE PRECISION), CAST(band_high AS DOUBLE PRECISION), \
         items, correct, finished_at FROM arena_runs \
         WHERE student_id = $1 ORDER BY finished_at ASC, id ASC",
    ).bind(student_id).fetch_all(pool).await.unwrap_or_default();
    rows.into_iter().map(|r| serde_json::json!({
        "id": r.0, "subject": r.1, "level": r.2, "band_low": r.3,
        "band_high": r.4, "items": r.5, "correct": r.6,
        "finished_at": r.7,
    })).collect()
}

/// Latest Trail Check level per subject — this is what sets the
/// frontier estimate for plan / Pick anything after a check.
async fn arena_levels(pool: &Pool, student_id: i64) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for run in arena_runs(pool, student_id).await {
        if let (Some(s), Some(l)) = (run["subject"].as_str(), run["level"].as_f64()) {
            out.insert(s.to_string(), l);
        }
    }
    out
}

fn arena_pick<'a>(skills: &'a [Skill], subject: &str, grade: i64,
                  used: &[String], asked: usize) -> Option<&'a Skill> {
    let mut cands: Vec<&Skill> = skills.iter()
        .filter(|s| s.subject == subject && s.template != "typing"
            && !used.contains(&s.slug))
        .collect();
    cands.sort_by_key(|s| ((s.grade - grade).abs(), s.slug.clone()));
    if cands.is_empty() { return None; }
    // Rotate among the nearest few so strands vary item to item.
    let window = cands.len().min(5);
    Some(cands[asked % window])
}

async fn arena_next_item(st: &AppState, skills: &[Skill], subject: &str,
                         state: &engine::ArenaState, used: &[String])
    -> Option<(serde_json::Value, String)>
{
    let skill = arena_pick(skills, subject, state.item_grade(), used, state.asked)?;
    let words = load_words(&st.pool).await;
    let items = engine::generate(&st.secret, skill, 1, &words);
    let item = items.into_iter().next()?;
    Some((serde_json::to_value(&item).unwrap_or_default(), skill.slug.clone()))
}

#[derive(Deserialize)]
struct ArenaStart { subject: String }

async fn arena_start(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<ArenaStart>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    if !skills.iter().any(|s| s.subject == body.subject) {
        return Err(err(StatusCode::NOT_FOUND, "no skills in that subject yet"));
    }
    // Start near where we last measured, else the frontier
    // median, else grade 4 (benchmark start, staircase travels).
    let levels = arena_levels(&st.pool, student_id).await;
    let mastery = mastery_map(&st.pool, student_id).await;
    let frontier_grades: Vec<i64> = skills.iter()
        .filter(|s| s.subject == body.subject
            && mastery.get(&s.slug).map(|m| m.as_str()) != Some("solid")
            && s.prereqs.iter().all(|p|
                mastery.get(p).map(|m| m == "solid").unwrap_or(false)))
        .map(|s| s.grade).collect();
    let start = levels.get(&body.subject).copied()
        .or_else(|| frontier_grades.get(frontier_grades.len() / 2).map(|g| *g as f64))
        .unwrap_or(4.0);
    let state = engine::ArenaState::new(start);
    let (item, slug) = arena_next_item(&st, &skills, &body.subject, &state, &[]).await
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no arena items in that subject"))?;
    let token = arena_sign(&st.secret, &serde_json::json!({
        "student_id": student_id, "subject": body.subject,
        "state": state, "started_at": auth::now(),
        "used": [slug], "detail": [],
    }));
    Ok(Json(serde_json::json!({
        "run_token": token, "subject": body.subject, "item": item,
        "asked": 0, "total": engine::ARENA_ITEMS,
    })))
}

#[derive(Deserialize)]
struct ArenaAnswer {
    run_token: String,
    item_token: String,
    response: String,
}

async fn arena_answer(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<ArenaAnswer>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let payload = arena_verify(&st.secret, &body.run_token)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "invalid Trail Check run"))?;
    if payload["student_id"].as_i64() != Some(student_id) {
        return Err(err(StatusCode::FORBIDDEN, "that Trail Check is not yours"));
    }
    let subject = payload["subject"].as_str().unwrap_or("").to_string();
    let mut state: engine::ArenaState = serde_json::from_value(payload["state"].clone())
        .map_err(|_| err(StatusCode::BAD_REQUEST, "invalid Trail Check state"))?;
    if state.done() {
        return Err(err(StatusCode::CONFLICT, "Trail Check already finished"));
    }
    let (correct, explanation, _) = engine::grade(&st.secret, &body.item_token, &body.response)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "invalid item token"))?;
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let used: Vec<String> = serde_json::from_value(payload["used"].clone()).unwrap_or_default();
    let mut detail: Vec<serde_json::Value> =
        serde_json::from_value(payload["detail"].clone()).unwrap_or_default();
    detail.push(serde_json::json!({
        "skill": used.last().cloned().unwrap_or_default(),
        "grade": state.item_grade(), "correct": correct,
    }));
    state.record(correct);
    if !state.done() {
        let (item, slug) = arena_next_item(&st, &skills, &subject, &state, &used).await
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "ran out of arena items"))?;
        let mut used = used;
        used.push(slug);
        let token = arena_sign(&st.secret, &serde_json::json!({
            "student_id": student_id, "subject": subject, "state": state,
            "started_at": payload["started_at"], "used": used, "detail": detail,
        }));
        return Ok(Json(serde_json::json!({
            "correct": correct, "explanation": explanation, "done": false,
            "run_token": token, "item": item,
            "asked": state.asked, "total": engine::ARENA_ITEMS,
        })));
    }
    // Finished: store the run (only now), suggest frontier
    // skills near the measured level. No coins, no mastery.
    let (level, band_low, band_high) = state.estimate();
    let started_at = payload["started_at"].as_i64().unwrap_or_else(auth::now);
    sqlx::query(
        "INSERT INTO arena_runs (student_id, subject, level, band_low, band_high, \
         items, correct, started_at, finished_at, detail_json) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    ).bind(student_id).bind(&subject).bind(level).bind(band_low).bind(band_high)
    .bind(state.asked as i64).bind(state.correct as i64)
    .bind(started_at).bind(auth::now())
    .bind(serde_json::Value::Array(detail).to_string())
    .execute(&st.pool).await.map_err(db_err)?;
    let mastery = mastery_map(&st.pool, student_id).await;
    let mut frontier: Vec<&Skill> = skills.iter()
        .filter(|s| s.subject == subject
            && mastery.get(&s.slug).map(|m| m.as_str()) != Some("solid")
            && (s.grade as f64) >= level - 0.5 && (s.grade as f64) <= level + 1.5
            && s.prereqs.iter().all(|p|
                mastery.get(p).map(|m| m == "solid").unwrap_or(false)))
        .collect();
    frontier.sort_by_key(|s| s.grade);
    Ok(Json(serde_json::json!({
        "correct": correct, "explanation": explanation, "done": true,
        "asked": state.asked, "total": engine::ARENA_ITEMS,
        "result": {
            "subject": subject, "level": level,
            "band_low": band_low, "band_high": band_high,
            "items": state.asked, "correct_count": state.correct,
            "coins_earned": 0,
            "frontier": frontier.iter().take(5)
                .map(|s| skill_json(s, true)).collect::<Vec<_>>(),
        },
        "runs": arena_runs(&st.pool, student_id).await,
    })))
}

async fn arena_history(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    Ok(Json(serde_json::json!({
        "runs": arena_runs(&st.pool, student_id).await,
    })))
}

// ---------- parent / teacher shared ----------

async fn linked_students(st: &AppState, user: &CurrentUser, table: &str, col: &str)
    -> Vec<(i64, String, String)>
{
    if user.has(auth::ROLE_SITE) {
        return sqlx::query_as(
            "SELECT id, display_name, avatar FROM profiles WHERE kind = 'student' ORDER BY display_name",
        ).fetch_all(&st.pool).await.unwrap_or_default();
    }
    sqlx::query_as(&format!(
        "SELECT p.id, p.display_name, p.avatar FROM profiles p \
         JOIN {table} l ON l.student_id = p.id WHERE l.{col} = $1 ORDER BY p.display_name"
    )).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default()
}

async fn check_linked(st: &AppState, user: &CurrentUser, student_id: i64,
    table: &str, col: &str) -> Result<(), (StatusCode, Json<serde_json::Value>)>
{
    if user.has(auth::ROLE_SITE) {
        return Ok(());
    }
    let n: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM {table} WHERE {col} = $1 AND student_id = $2"
    )).bind(&user.sub).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
    if n == 0 {
        return Err(err(StatusCode::FORBIDDEN, "that student is not linked to you"));
    }
    Ok(())
}


// ---------- bank-ledger report card ----------
//
// One chronological ledger per student, derived from recorded
// rows only: assignments (recommendations) and completed sets.
// An assignment fulfilled by a set is ONE row (assigned +
// attempted); a pending assignment is a row before any attempt;
// a set with no assignment is a self/plan row. Pre-ledger rows
// keep unknown source/time/score as null — never fabricated.

#[derive(Clone)]
struct RecRow {
    id: i64, skill: String, by_name: String, source: String,
    note: String, done: bool, created_at: i64, done_at: i64, set_id: i64,
    classroom_name: String,
    school_year_label: String,
    school_name: String,
    board_name: String,
}
#[derive(Clone)]
struct SetRow {
    id: i64, skill: String, items: i64, accuracy: f64,
    avg_ms: i64, created_at: i64, source: String, recommendation_id: i64,
    typing_wpm: f64, typing_accuracy: f64,
}

fn derive_ledger(recs: &[RecRow], sets: &[SetRow],
    skill_name: &dyn Fn(&str) -> (String, String)) -> Vec<serde_json::Value>
{
    // (sort_at, row) — newest first; pending assignments sort by
    // assigned date, attempted rows by attempt date.
    let mut out: Vec<(i64, serde_json::Value)> = Vec::new();
    let set_by_id = |id: i64| sets.iter().find(|x| x.id == id);
    let mut claimed_sets: Vec<i64> = Vec::new();
    for r in recs {
        let (name, subject) = skill_name(&r.skill);
        let set = if r.set_id > 0 { set_by_id(r.set_id) }
            else { sets.iter().find(|x| x.recommendation_id == r.id) };
        if let Some(set) = set { claimed_sets.push(set.id); }
        let attempted_at = set.map(|x| x.created_at)
            .or(if r.done_at > 0 { Some(r.done_at) } else { None });
        let status = if set.is_some() || r.done { "done" } else { "pending" };
        out.push((attempted_at.unwrap_or(r.created_at), serde_json::json!({
            "kind": "assigned",
            "source": if r.source.is_empty() { "assigned" } else { &r.source },
            "skill": r.skill, "skill_name": name, "subject": subject,
            "assigned_by": r.by_name,
            "assigned_at": r.created_at,
            "attempted_at": attempted_at,
            "duration_ms": set.map(|x| x.avg_ms * x.items),
            "score": set.map(|x| x.accuracy),
            "typing_wpm": set.filter(|x| x.typing_wpm > 0.0).map(|x| x.typing_wpm),
            "typing_accuracy": set.filter(|x| x.typing_accuracy > 0.0).map(|x| x.typing_accuracy),
            "items": set.map(|x| x.items),
            "correct": set.map(|x| (x.accuracy * x.items as f64).round() as i64),
            "status": status,
            "note": r.note,
            "classroom_name": r.classroom_name,
            "school_year_label": r.school_year_label,
            "school_name": r.school_name,
            "board_name": r.board_name,
        })));
    }
    for set in sets {
        if claimed_sets.contains(&set.id) { continue; }
        let (name, subject) = skill_name(&set.skill);
        out.push((set.created_at, serde_json::json!({
            "kind": "set",
            "source": if set.source.is_empty() { "unknown" } else { &set.source },
            "skill": set.skill, "skill_name": name, "subject": subject,
            "assigned_by": serde_json::Value::Null,
            "assigned_at": serde_json::Value::Null,
            "attempted_at": set.created_at,
            "duration_ms": set.avg_ms * set.items,
            "score": set.accuracy,
            "typing_wpm": if set.typing_wpm > 0.0 { Some(set.typing_wpm) } else { None },
            "typing_accuracy": if set.typing_accuracy > 0.0 { Some(set.typing_accuracy) } else { None },
            "items": set.items,
            "correct": (set.accuracy * set.items as f64).round() as i64,
            "status": "done",
            "note": "",
            "classroom_name": "",
            "school_year_label": "",
            "school_name": "",
            "board_name": "",
        })));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, v)| v).collect()
}

async fn analytics(st: &AppState, student_id: i64) -> serde_json::Value {
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    let mastery = mastery_map(&st.pool, student_id).await;
    // CASTs are load-bearing: Postgres SUM(BIGINT)/AVG return
    // numeric, which the sqlx Any driver cannot decode; SQLite
    // accepts the same casts (BIGINT/DOUBLE PRECISION affinity).
    let attempts: Vec<(String, i64, i64, f64)> = sqlx::query_as(
        "SELECT skill, COUNT(*), CAST(COALESCE(SUM(first_try_correct), 0) AS BIGINT), \
         CAST(COALESCE(AVG(ms), 0) AS DOUBLE PRECISION) FROM attempts \
         WHERE student_id = $1 GROUP BY skill",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let att_of = |slug: &str| attempts.iter().find(|a| a.0 == slug);
    let rows: Vec<serde_json::Value> = skills.iter().map(|s| {
        let a = att_of(&s.slug);
        serde_json::json!({
            "skill": skill_json(s, false),
            "state": mastery.get(&s.slug).cloned().unwrap_or_else(|| "unseen".into()),
            "attempts": a.map(|x| x.1).unwrap_or(0),
            "first_try_accuracy": a.filter(|x| x.1 > 0)
                .map(|x| x.2 as f64 / x.1 as f64),
            "avg_ms": a.map(|x| x.3),
        })
    }).collect();
    let sets: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sets_completed WHERE student_id = $1",
    ).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
    let minutes: f64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(credit_minutes), 0) AS DOUBLE PRECISION) FROM sets_completed WHERE student_id = $1",
    ).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0.0);
    // Ledger: assignments + completed sets, newest first.
    let rec_rows: Vec<(i64, String, String, String, String, i64, i64, i64, i64, String, String, String, String)> =
        sqlx::query_as(
            "SELECT r.id, r.skill, r.by_sub, r.source, r.note, r.done, \
             r.created_at, r.done_at, r.set_id, r.classroom_name, r.school_year_label, r.school_name, r.board_name FROM recommendations r \
             WHERE r.student_id = $1 ORDER BY r.created_at DESC LIMIT 200",
        ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let names: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT sub, display_name, username FROM app_users",
    ).fetch_all(&st.pool).await.unwrap_or_default();
    let profile_names: Vec<(String, String)> = sqlx::query_as(
        "SELECT janus_sub, display_name FROM profiles")
        .fetch_all(&st.pool).await.unwrap_or_default();
    let name_of = |sub: &str| names.iter().find(|n| n.0 == sub)
        .map(|n| if !n.1.is_empty() { n.1.clone() }
                 else if !n.2.is_empty() { n.2.clone() }
                 else { String::new() })
        .filter(|n| !n.is_empty())
        .or_else(|| profile_names.iter().find(|n| n.0 == sub).map(|n| n.1.clone()))
        .unwrap_or_else(|| sub.to_string());
    let recs: Vec<RecRow> = rec_rows.into_iter().map(|r| RecRow {
        id: r.0, skill: r.1, by_name: name_of(&r.2), source: r.3,
        note: r.4, done: r.5 == 1, created_at: r.6, done_at: r.7, set_id: r.8,
        classroom_name: r.9, school_year_label: r.10, school_name: r.11, board_name: r.12,
    }).collect();
    let set_rows: Vec<(i64, String, i64, f64, i64, i64, String, i64, f64, f64)> =
        sqlx::query_as(
            "SELECT id, skill, items, CAST(accuracy AS DOUBLE PRECISION), \
             avg_ms, created_at, source, recommendation_id, \
             CAST(COALESCE(typing_wpm, 0) AS DOUBLE PRECISION), \
             CAST(COALESCE(typing_accuracy, 0) AS DOUBLE PRECISION) \
             FROM sets_completed \
             WHERE student_id = $1 ORDER BY created_at DESC LIMIT 200",
        ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let ledger_sets: Vec<SetRow> = set_rows.into_iter().map(|r| SetRow {
        id: r.0, skill: r.1, items: r.2, accuracy: r.3, avg_ms: r.4,
        created_at: r.5, source: r.6, recommendation_id: r.7,
        typing_wpm: r.8, typing_accuracy: r.9,
    }).collect();
    // Best WPM per skill for detail/coverage display.
    let best_wpms: Vec<(String, f64)> = sqlx::query_as(
        "SELECT skill, CAST(COALESCE(best_wpm, 0) AS DOUBLE PRECISION) \
         FROM module_best WHERE student_id = $1 AND best_wpm > 0",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let ledger = derive_ledger(&recs, &ledger_sets, &|slug| {
        skills.iter().find(|s| s.slug == slug)
            .map(|s| (s.name.clone(), s.subject.clone()))
            .unwrap_or_else(|| (slug.to_string(), String::new()))
    });
    // Compact coverage by subject: state counts, not the menu.
    let mut coverage_summary: Vec<serde_json::Value> = Vec::new();
    let mut subject_slugs: Vec<String> = Vec::new();
    for s in &skills {
        if !subject_slugs.contains(&s.subject) { subject_slugs.push(s.subject.clone()); }
    }
    for subject in &subject_slugs {
        let in_subject: Vec<&Skill> = skills.iter()
            .filter(|s| &s.subject == subject).collect();
        let count_state = |want: &str| in_subject.iter()
            .filter(|s| mastery.get(&s.slug).map(|m| m.as_str())
                .unwrap_or("unseen") == want).count();
        coverage_summary.push(serde_json::json!({
            "subject": subject,
            "total": in_subject.len(),
            "solid": count_state("solid"),
            "practising": count_state("practising") + count_state("introduced"),
            "shaky": count_state("shaky"),
            "unseen": count_state("unseen"),
        }));
    }
    serde_json::json!({
        "ledger": ledger,
        "coverage_summary": coverage_summary,
        "skills": rows,
        "balance": balance(&st.pool, student_id).await,
        "streak": streak_of(&st.pool, student_id).await,
        "sets_completed": sets,
        "credit_minutes_total": minutes,
        "solid_count": mastery.values().filter(|m| *m == "solid").count(),
        "backpack_jars": backpack::jars_payload(&st, student_id).await,
        "arena_runs": arena_runs(&st.pool, student_id).await,
        "hikes": backpack::history_payload(&st, student_id).await,
        "best_wpm": best_wpms.iter().map(|(skill, wpm)|
            (skill.clone(), serde_json::json!(wpm)))
            .collect::<serde_json::Map<String, serde_json::Value>>(),
    })
}

async fn parent_children(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let kids = linked_students(&st, &user, "parent_links", "parent_sub").await;
    let mut out = Vec::new();
    for (id, name, avatar) in kids {
        out.push(serde_json::json!({
            "id": id, "display_name": name, "avatar": avatar,
            "analytics": analytics(&st, id).await,
        }));
    }
    let pending: Vec<(i64, i64, String, i64)> = sqlx::query_as(
        "SELECT r.id, r.student_id, r.name, r.price FROM redemptions r \
         JOIN parent_links l ON l.student_id = r.student_id \
         WHERE l.parent_sub = $1 AND r.status = 'pending' ORDER BY r.id",
    ).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "children": out,
        "calendar": people::calendar_payload(&st, &user).await,
        "pending_redemptions": pending.iter().map(|r| serde_json::json!({
            "id": r.0, "student_id": r.1, "name": r.2, "price": r.3,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct GoalsReq {
    student_id: i64,
    #[serde(default)] minutes_math: i64,
    #[serde(default)] minutes_language: i64,
    days_per_week: i64,
    /// Parent-chosen plan subjects: slug -> minutes. When
    /// present it replaces the plan subject set (0 = drop).
    #[serde(default)] subjects: Option<HashMap<String, i64>>,
    /// Parent-set backpack hiking time goal (weighted minutes);
    /// student may choose up to this. 0 disables backpack.
    #[serde(default)] backpack_minutes: Option<i64>,
}

async fn parent_goals(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<GoalsReq>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    sqlx::query(
        "INSERT INTO goals (student_id, minutes_math, minutes_language, days_per_week, backpack_minutes) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT(student_id) DO UPDATE SET \
         minutes_math = excluded.minutes_math, \
         minutes_language = excluded.minutes_language, \
         days_per_week = excluded.days_per_week, \
         backpack_minutes = excluded.backpack_minutes",
    ).bind(body.student_id).bind(body.minutes_math.clamp(0, 120))
    .bind(body.minutes_language.clamp(0, 120)).bind(body.days_per_week.clamp(1, 7))
    .bind(body.backpack_minutes.unwrap_or(30).clamp(0, 120))
    .execute(&st.pool).await.map_err(db_err)?;
    if let Some(subjects) = &body.subjects {
        // Plan/backpack subjects are parent-chosen; 0 drops.
        let _ = sqlx::query("DELETE FROM goal_subjects WHERE student_id = $1")
            .bind(body.student_id).execute(&st.pool).await;
        for (subject, minutes) in subjects {
            if *minutes > 0 {
                let _ = sqlx::query(
                    "INSERT INTO goal_subjects (student_id, subject, minutes) VALUES ($1, $2, $3) \
                     ON CONFLICT(student_id, subject) DO UPDATE SET minutes = excluded.minutes",
                ).bind(body.student_id).bind(subject).bind((*minutes).clamp(0, 120))
                .execute(&st.pool).await;
            }
        }
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RecommendReq {
    student_id: i64,
    skill: String,
    note: Option<String>,
    /// Assigning classroom (teacher flow): snapshot id+name on the
    /// ledger row as context. The ledger belongs to the student;
    /// the classroom is history, not ownership.
    classroom_id: Option<i64>,
}

async fn recommend(st: &AppState, user: &CurrentUser, body: &RecommendReq,
    table: &str, col: &str, source: &str) -> ApiResult
{
    check_linked(st, user, body.student_id, table, col).await?;
    // Snapshot the assigning classroom's name from the DB (never
    // trust a client-sent name); parent assigns have none.
    let (classroom_id, classroom_name, school_year_label, school_name, board_name) =
        match body.classroom_id.filter(|id| *id > 0) {
        Some(cid) if source == "teacher" => {
            // Snapshot taxonomy context from the DB (never trust
            // client-sent names): classroom, year, school, board.
            let row: Option<(String, String, String, String, String, String)> = sqlx::query_as(
                "SELECT c.name, COALESCE(y.label, ''), c.status, c.teacher_sub, \
                 COALESCE(s.name, ''), COALESCE(b.name, '') FROM classrooms c \
                 LEFT JOIN school_years y ON y.id = c.school_year_id \
                 LEFT JOIN schools s ON s.id = c.school_id \
                 LEFT JOIN school_boards b ON b.id = s.board_id \
                 WHERE c.id = $1",
            ).bind(cid).fetch_optional(&st.pool).await.ok().flatten();
            match row {
                Some((_, _, st_, _, _, _)) if st_ == "closed" =>
                    return Err(err(StatusCode::CONFLICT,
                        "this classroom is closed (complete) — no new assignments")),
                // Own classroom, or taxonomy admin assigning in
                // a classroom inside their scope (checked via
                // teacher_links link above for the student).
                Some((n, y, _, t, sn, bn)) if t == user.sub
                    || user.has(auth::ROLE_SITE) || user.has(auth::ROLE_BOARD)
                    || user.has(auth::ROLE_SCHOOL) => (cid, n, y, sn, bn),
                _ => (0, String::new(), String::new(), String::new(), String::new()),
            }
        }
        _ => (0, String::new(), String::new(), String::new(), String::new()),
    };
    sqlx::query(
        "INSERT INTO recommendations (student_id, skill, by_sub, note, created_at, source, \
         classroom_id, classroom_name, school_year_label, school_name, board_name) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    ).bind(body.student_id).bind(&body.skill).bind(&user.sub)
    .bind(body.note.clone().unwrap_or_default()).bind(auth::now()).bind(source)
    .bind(classroom_id).bind(classroom_name).bind(school_year_label)
    .bind(school_name).bind(board_name)
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn parent_recommend(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RecommendReq>) -> ApiResult
{
    recommend(&st, &user, &body, "parent_links", "parent_sub", "parent").await
}
async fn teacher_assign(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RecommendReq>) -> ApiResult
{
    recommend(&st, &user, &body, "teacher_links", "teacher_sub", "teacher").await
}

#[derive(Deserialize)]
struct RewardReq {
    student_id: i64,
    name: String,
    price: i64,
    stock: Option<i64>,
    cooldown_days: Option<i64>,
}

async fn parent_rewards_list(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Query(q): Query<HashMap<String, String>>) -> ApiResult
{
    let student_id: i64 = q.get("student_id").and_then(|v| v.parse().ok()).unwrap_or(0);
    check_linked(&st, &user, student_id, "parent_links", "parent_sub").await?;
    let rows: Vec<(i64, String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, name, price, stock, cooldown_days, active FROM rewards \
         WHERE student_id = $1 ORDER BY price",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "rewards": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "name": r.1, "price": r.2, "stock": r.3,
            "cooldown_days": r.4, "active": r.5 == 1,
            // Pricing guidance: a daily plan earns roughly 20-35 capers.
            "days_of_plans": (r.2 as f64 / 25.0 * 10.0).round() / 10.0,
        })).collect::<Vec<_>>(),
    })))
}

async fn parent_reward_create(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RewardReq>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    // Return the id so the UI can land on the new reward's
    // detail level (list -> detail -> edit pattern).
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO rewards (parent_sub, student_id, name, price, stock, cooldown_days, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    ).bind(&user.sub).bind(body.student_id).bind(&body.name)
    .bind(body.price.max(1)).bind(body.stock.unwrap_or(-1))
    .bind(body.cooldown_days.unwrap_or(0)).bind(auth::now())
    .fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

async fn parent_reward_update(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>, Json(body): Json<RewardReq>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    sqlx::query(
        "UPDATE rewards SET name = $1, price = $2, stock = $3, cooldown_days = $4 \
         WHERE id = $5 AND student_id = $6",
    ).bind(&body.name).bind(body.price.max(1)).bind(body.stock.unwrap_or(-1))
    .bind(body.cooldown_days.unwrap_or(0)).bind(id).bind(body.student_id)
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn parent_reward_delete(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>) -> ApiResult
{
    let student_id: Option<i64> = sqlx::query_scalar(
        "SELECT student_id FROM rewards WHERE id = $1",
    ).bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let student_id = student_id.ok_or_else(|| err(StatusCode::NOT_FOUND, "reward not found"))?;
    check_linked(&st, &user, student_id, "parent_links", "parent_sub").await?;
    sqlx::query("UPDATE rewards SET active = 0 WHERE id = $1")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct DecideReq { action: String } // fulfil|refund

async fn parent_redemption_decide(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>, Json(body): Json<DecideReq>) -> ApiResult
{
    let row: Option<(i64, i64, String, i64, String)> = sqlx::query_as(
        "SELECT reward_id, student_id, name, price, status FROM redemptions WHERE id = $1",
    ).bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let Some((reward_id, student_id, name, price, status)) = row else {
        return Err(err(StatusCode::NOT_FOUND, "redemption not found"));
    };
    check_linked(&st, &user, student_id, "parent_links", "parent_sub").await?;
    if status != "pending" {
        return Err(err(StatusCode::CONFLICT, "already decided"));
    }
    let t = auth::now();
    match body.action.as_str() {
        "fulfil" => {
            sqlx::query("UPDATE redemptions SET status = 'fulfilled', decided_at = $1 WHERE id = $2")
                .bind(t).bind(id).execute(&st.pool).await.map_err(db_err)?;
            let _ = sqlx::query(
                "UPDATE rewards SET stock = stock - 1 WHERE id = $1 AND stock > 0",
            ).bind(reward_id).execute(&st.pool).await;
        }
        "refund" => {
            sqlx::query("UPDATE redemptions SET status = 'refunded', decided_at = $1 WHERE id = $2")
                .bind(t).bind(id).execute(&st.pool).await.map_err(db_err)?;
            sqlx::query(
                "INSERT INTO ledger (student_id, delta, reason, \"ref\", created_at) \
                 VALUES ($1, $2, $3, $4, $5)",
            ).bind(student_id).bind(price).bind(format!("Refund: {name}"))
            .bind(id.to_string()).bind(t).execute(&st.pool).await.map_err(db_err)?;
        }
        _ => return Err(err(StatusCode::BAD_REQUEST, "action must be fulfil or refund")),
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct CreateStudent {
    display_name: String,
    avatar: Option<String>,
    pin: String,
    janus_sub: Option<String>,
}

/// Create (or re-link) a student profile. Upsert on janus_sub:
/// an existing student profile (e.g. auto-created when the
/// student first signed in through Janus, or created by the
/// other parent) gets its PIN/avatar/display name updated and
/// is returned, instead of a uniqueness 500. An existing
/// non-student profile for that sub is a clean 409 — a parent
/// account must not be silently turned into a PIN student.
/// Success also extends the signed remembered-device cookie so
/// this device's picker offers the student straight away.
async fn create_student(st: &AppState, user: &CurrentUser, headers: &HeaderMap,
    body: &CreateStudent, table: &str, col: &str) -> Response
{
    if body.pin.len() < 4 || !body.pin.chars().all(|c| c.is_ascii_digit()) {
        return err(StatusCode::BAD_REQUEST, "PIN must be at least 4 digits").into_response();
    }
    if body.display_name.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "display name is required").into_response();
    }
    let janus_sub = body.janus_sub.clone()
        .map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let sub = if st.auth.is_janus() {
        // Janus mode, two shapes: a real Janus sub (pick-existing
        // path), or no sub at all ("create profile, link later")
        // which mints a placeholder profile like an invite does.
        // The placeholder's PIN fail-closes at login until the
        // profile is bound to a Janus account holding the
        // student role (link-student endpoint / invite claim) —
        // creating the tombstone first must not be blocked on
        // Janus account provisioning. An explicitly supplied
        // demo/local/invite sub is refused: placeholders are
        // minted here, never chosen by the caller.
        match janus_sub {
            None => format!("local-student-{}", &auth::random_token()[..12]),
            Some(sub) if !auth::is_placeholder_sub(&sub) => {
                // If we already have a local record for this sub
                // and it lacks the student grant, refuse now
                // rather than mint a profile whose PIN can never
                // log in. (No record yet is fine: the record
                // lands at the student's first Janus login, and
                // PIN login fail-closes until then.)
                let roles_json: Option<String> = sqlx::query_scalar(
                    "SELECT roles_json FROM app_users WHERE sub = $1",
                ).bind(&sub).fetch_optional(&st.pool).await.ok().flatten();
                if let Some(rj) = roles_json {
                    let granted = auth::normalize_roles(
                        &serde_json::from_str::<Vec<String>>(&rj).unwrap_or_default())
                        .iter().any(|r| r == auth::ROLE_STUDENT);
                    if !granted {
                        return err(StatusCode::FORBIDDEN,
                            "that Janus user does not have the student role yet")
                            .into_response();
                    }
                }
                sub
            }
            Some(_) => return err(StatusCode::BAD_REQUEST,
                "that is not a Janus account id — pick a waiting Janus student, or create the profile and link later")
                .into_response(),
        }
    } else {
        janus_sub.unwrap_or_else(||
            format!("local-student-{}", &auth::random_token()[..12]))
    };
    let pin_hash = match hash_pin(&body.pin) {
        Ok(h) => h,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")).into_response(),
    };
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, kind FROM profiles WHERE janus_sub = $1",
    ).bind(&sub).fetch_optional(&st.pool).await.ok().flatten();
    let (id, updated) = match existing {
        Some((_, kind)) if kind != "student" => {
            return err(StatusCode::CONFLICT,
                "that Janus sub already belongs to a non-student profile").into_response();
        }
        Some((id, _)) => {
            let avatar = body.avatar.clone().filter(|a| !a.trim().is_empty());
            let res = match &avatar {
                Some(a) => sqlx::query(
                    "UPDATE profiles SET display_name = $1, avatar = $2, pin_hash = $3, \
                     pin_failures = 0, pin_locked_until = 0 WHERE id = $4",
                ).bind(body.display_name.trim()).bind(a).bind(&pin_hash).bind(id)
                .execute(&st.pool).await,
                None => sqlx::query(
                    "UPDATE profiles SET display_name = $1, pin_hash = $2, \
                     pin_failures = 0, pin_locked_until = 0 WHERE id = $3",
                ).bind(body.display_name.trim()).bind(&pin_hash).bind(id)
                .execute(&st.pool).await,
            };
            if let Err(e) = res { return db_err(e).into_response(); }
            // PIN changed: live PIN sessions die, as with reset.
            let _ = sqlx::query(
                "DELETE FROM sessions WHERE profile_id = $1 AND auth_method = 'pin'",
            ).bind(id).execute(&st.pool).await;
            (id, true)
        }
        None => {
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO profiles (janus_sub, display_name, avatar, kind, pin_hash, created_at) \
                 VALUES ($1, $2, $3, 'student', $4, $5) RETURNING id",
            ).bind(&sub).bind(body.display_name.trim())
            .bind(body.avatar.clone().filter(|a| !a.trim().is_empty())
                .unwrap_or_else(|| "🏕️".into()))
            .bind(&pin_hash).bind(auth::now())
            .fetch_one(&st.pool).await;
            match inserted {
                Ok(id) => (id, false),
                // Lost a race with a concurrent create: report a
                // clean conflict, not a raw database 500.
                Err(e) if e.to_string().to_lowercase().contains("unique")
                    || e.to_string().to_lowercase().contains("duplicate") =>
                    return err(StatusCode::CONFLICT,
                        "a profile for that Janus sub already exists").into_response(),
                Err(e) => return db_err(e).into_response(),
            }
        }
    };
    if let Err(e) = sqlx::query(&format!(
        "INSERT INTO {table} ({col}, student_id) VALUES ($1, $2) \
         ON CONFLICT({col}, student_id) DO NOTHING"
    )).bind(&user.sub).bind(id).execute(&st.pool).await {
        return db_err(e).into_response();
    }
    let _ = sqlx::query(
        "INSERT INTO goals (student_id) VALUES ($1) ON CONFLICT(student_id) DO NOTHING",
    ).bind(id).execute(&st.pool).await;
    let mut resp = Json(serde_json::json!({
        "ok": true, "id": id, "janus_sub": sub, "updated": updated,
        "linked": !auth::is_placeholder_sub(&sub),
    })).into_response();
    resp.headers_mut().append(header::SET_COOKIE,
        auth::remember_cookie(&st.auth, &auth::remembered_ids(&st.auth, headers), id)
            .parse().unwrap());
    resp
}

async fn parent_create_student(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    headers: HeaderMap, Json(body): Json<CreateStudent>) -> Response
{
    create_student(&st, &user, &headers, &body, "parent_links", "parent_sub").await
}
async fn teacher_create_student(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    headers: HeaderMap, Json(body): Json<CreateStudent>) -> Response
{
    create_student(&st, &user, &headers, &body, "teacher_links", "teacher_sub").await
}

/// Janus users holding the student role who are not yet linked
/// to a PIN student profile — the create-student picker. A
/// profile auto-created at the student's first Janus login (no
/// PIN yet) still counts as unlinked: linking sets the PIN via
/// the create-student upsert. Manual sub entry stays as the
/// fallback for a student who has never signed in (no local
/// app_users record exists for them yet).
async fn unlinked_students(State(st): State<AppState>) -> ApiResult {
    let rows: Vec<(String, String, String, String, Option<i64>, Option<String>)> =
        sqlx::query_as(
            "SELECT u.sub, u.username, u.display_name, u.roles_json, p.id, p.pin_hash \
             FROM app_users u LEFT JOIN profiles p ON p.janus_sub = u.sub \
             ORDER BY u.display_name, u.username",
        ).fetch_all(&st.pool).await.unwrap_or_default();
    let students: Vec<serde_json::Value> = rows.into_iter().filter_map(|r| {
        let roles = auth::normalize_roles(
            &serde_json::from_str::<Vec<String>>(&r.3).unwrap_or_default());
        if !roles.iter().any(|x| x == auth::ROLE_STUDENT) {
            return None;
        }
        if r.5.is_some() {
            return None; // already has a PIN profile
        }
        Some(serde_json::json!({
            "sub": r.0, "username": r.1, "display_name": r.2,
            "profile_id": r.4,
        }))
    }).collect();
    Ok(Json(serde_json::json!({ "students": students })))
}

#[derive(Deserialize)]
struct ResetPin { student_id: i64, pin: String }

/// PIN reset (parent and teacher parity): sets the PIN, kills
/// live PIN sessions, and remembers the student on this device.
async fn reset_pin(st: &AppState, user: &CurrentUser, headers: &HeaderMap,
    body: &ResetPin, table: &str, col: &str) -> Response
{
    if let Err(e) = check_linked(st, user, body.student_id, table, col).await {
        return e.into_response();
    }
    if body.pin.len() < 4 || !body.pin.chars().all(|c| c.is_ascii_digit()) {
        return err(StatusCode::BAD_REQUEST, "PIN must be at least 4 digits").into_response();
    }
    let pin_hash = match hash_pin(&body.pin) {
        Ok(h) => h,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")).into_response(),
    };
    if let Err(e) = sqlx::query(
        "UPDATE profiles SET pin_hash = $1, pin_failures = 0, pin_locked_until = 0 WHERE id = $2",
    ).bind(pin_hash).bind(body.student_id).execute(&st.pool).await {
        return db_err(e).into_response();
    }
    // Kill live PIN sessions for that student.
    let _ = sqlx::query("DELETE FROM sessions WHERE profile_id = $1 AND auth_method = 'pin'")
        .bind(body.student_id).execute(&st.pool).await;
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    resp.headers_mut().append(header::SET_COOKIE,
        auth::remember_cookie(&st.auth, &auth::remembered_ids(&st.auth, headers),
            body.student_id).parse().unwrap());
    resp
}

async fn parent_reset_pin(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    headers: HeaderMap, Json(body): Json<ResetPin>) -> Response
{
    reset_pin(&st, &user, &headers, &body, "parent_links", "parent_sub").await
}
async fn teacher_reset_pin(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    headers: HeaderMap, Json(body): Json<ResetPin>) -> Response
{
    reset_pin(&st, &user, &headers, &body, "teacher_links", "teacher_sub").await
}

async fn teacher_roster(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let kids = linked_students(&st, &user, "teacher_links", "teacher_sub").await;
    let mut out = Vec::new();
    for (id, name, avatar) in kids {
        out.push(serde_json::json!({
            "id": id, "display_name": name, "avatar": avatar,
            "analytics": analytics(&st, id).await,
        }));
    }
    let schools = people::my_schools(axum::extract::State(st.clone()),
        axum::extract::Extension(user.clone())).await
        .map(|Json(v)| v["schools"].clone()).unwrap_or_default();
    Ok(Json(serde_json::json!({ "students": out, "schools": schools,
        "calendar": people::calendar_payload(&st, &user).await })))
}

async fn notifications(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT id, text, created_at, read_at FROM notifications \
         WHERE sub = $1 ORDER BY id DESC LIMIT 30",
    ).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "notifications": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "text": r.1, "created_at": r.2, "read": r.3 > 0,
        })).collect::<Vec<_>>(),
        "unread": rows.iter().filter(|r| r.3 == 0).count(),
    })))
}

async fn notifications_read(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    sqlx::query("UPDATE notifications SET read_at = $1 WHERE sub = $2 AND read_at = 0")
        .bind(auth::now()).bind(&user.sub).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn skills_list(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let for_student = user.is_pin() || (user.has(auth::ROLE_STUDENT)
        && !user.has(auth::ROLE_PARENT) && !user.has(auth::ROLE_TEACHER));
    Ok(Json(serde_json::json!({
        "skills": skills.iter().map(|s| skill_json(s, for_student)).collect::<Vec<_>>()
    })))
}

// ---------- content: skills, words, templates ----------
//
// Access (auth::classify): teacher/parent read + preview,
// content_admin/site_admin write, student/PIN none. A skill is
// data (template instance + curriculum metadata); templates
// are code (engine::templates registry). See docs/CONTENT.md.

fn content_skill_json(s: &Skill, all: &[Skill]) -> serde_json::Value {
    let mut v = skill_json(s, false);
    let dependents: Vec<&str> = all.iter()
        .filter(|x| x.prereqs.iter().any(|p| p == &s.slug))
        .map(|x| x.slug.as_str()).collect();
    let def = engine::template_for(&s.template, &s.params);
    if let Some(o) = v.as_object_mut() {
        o.insert("dependents".into(), serde_json::json!(dependents));
        o.insert("template_id".into(),
            serde_json::json!(def.as_ref().map(|d| d.id).unwrap_or("")));
        o.insert("template_label".into(),
            serde_json::json!(def.as_ref().map(|d| d.label).unwrap_or("Unknown template")));
        o.insert("template_version".into(), serde_json::json!(s.template_version));
        o.insert("template_current_version".into(),
            serde_json::json!(def.as_ref().map(|d| d.version).unwrap_or("")));
        // Authored against an older (or unknown) template
        // version: keep working, flag for human review.
        o.insert("needs_review".into(), serde_json::json!(
            def.map(|d| d.version != s.template_version).unwrap_or(true)));
    }
    v
}

async fn content_skills(State(st): State<AppState>) -> ApiResult {
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let links: Vec<(String, i64)> = sqlx::query_as(
        "SELECT skill_slug, entry_id FROM skill_curriculum")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "skills": skills.iter().map(|s| {
            let mut v = content_skill_json(s, &skills);
            v["curriculum_ids"] = serde_json::json!(links.iter()
                .filter(|l| l.0 == s.slug).map(|l| l.1).collect::<Vec<_>>());
            v
        }).collect::<Vec<_>>()
    })))
}

async fn content_templates(State(st): State<AppState>) -> ApiResult {
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let templates: Vec<serde_json::Value> = engine::templates().into_iter().map(|def| {
        let using: Vec<serde_json::Value> = skills.iter()
            .filter(|s| engine::template_for(&s.template, &s.params)
                .map(|d| d.id) == Some(def.id))
            .map(|s| serde_json::json!({ "slug": s.slug, "name": s.name, "template_version": s.template_version }))
            .collect();
        let mut v = serde_json::to_value(&def).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.insert("skill_count".into(), serde_json::json!(using.len()));
            let mut per_version = serde_json::Map::new();
            for u in &using {
                let v = u["template_version"].as_str().unwrap_or("").to_string();
                let n = per_version.get(&v).and_then(|x| x.as_i64()).unwrap_or(0);
                per_version.insert(v, serde_json::json!(n + 1));
            }
            o.insert("skills_by_version".into(), serde_json::Value::Object(per_version));
            o.insert("skills".into(), serde_json::json!(using));
        }
        v
    }).collect();
    Ok(Json(serde_json::json!({ "templates": templates })))
}

#[derive(Deserialize)]
struct SkillWrite {
    #[serde(default)] slug: String,
    name: String,
    subject: String,
    strand: String,
    grade: i64,
    #[serde(default)] expectation: String,
    template: String, // activity kind
    params: serde_json::Value,
    #[serde(default)] prereqs: Vec<String>,
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() { out.push(c.to_ascii_lowercase()); }
        else if !out.ends_with('-') && !out.is_empty() { out.push('-'); }
    }
    out.trim_matches('-').chars().take(60).collect()
}

async fn validate_skill_write(st: &AppState, slug: &str, body: &SkillWrite)
    -> Result<(serde_json::Value, String), (StatusCode, Json<serde_json::Value>)>
{
    if body.name.trim().is_empty() || body.subject.trim().is_empty()
        || body.strand.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "name, subject and strand are required"));
    }
    if !(1..=12).contains(&body.grade) {
        return Err(err(StatusCode::BAD_REQUEST, "nominal grade must be 1–12"));
    }
    let params = engine::validate_params(&body.template, &body.params)
        .map_err(|e| err(StatusCode::BAD_REQUEST, &e))?;
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let known: std::collections::HashSet<&str> =
        skills.iter().map(|s| s.slug.as_str()).collect();
    for pre in &body.prereqs {
        if pre == slug {
            return Err(err(StatusCode::BAD_REQUEST, "a skill cannot require itself"));
        }
        if !known.contains(pre.as_str()) {
            return Err(err(StatusCode::BAD_REQUEST,
                &format!("unknown prerequisite '{pre}'")));
        }
    }
    let graph: HashMap<String, Vec<String>> = skills.iter()
        .map(|s| (s.slug.clone(), s.prereqs.clone())).collect();
    if engine::prereq_cycle(slug, &body.prereqs, &graph) {
        return Err(err(StatusCode::BAD_REQUEST,
            "those prerequisites would create a cycle"));
    }
    let version = engine::template_for(&body.template, &params)
        .map(|d| d.version.to_string()).unwrap_or_else(|| "1.0.0".into());
    Ok((params, version))
}

async fn content_skill_create(State(st): State<AppState>,
    Json(body): Json<SkillWrite>) -> ApiResult
{
    let slug = if body.slug.trim().is_empty() {
        slugify(&body.name)
    } else { slugify(&body.slug) };
    if slug.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "give the skill a name or slug"));
    }
    let (params, version) = validate_skill_write(&st, &slug, &body).await?;
    let n = sqlx::query(
        "INSERT INTO skills (slug, name, subject, strand, grade, expectation, \
         template, params_json, prereqs, source, deleted, template_version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'user', 0, $10) \
         ON CONFLICT(slug) DO NOTHING",
    ).bind(&slug).bind(body.name.trim()).bind(body.subject.trim())
    .bind(body.strand.trim()).bind(body.grade).bind(body.expectation.trim())
    .bind(&body.template).bind(params.to_string())
    .bind(body.prereqs.join(",")).bind(&version)
    .execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::CONFLICT,
            &format!("slug '{slug}' already exists (or was deleted in the overlay)")));
    }
    Ok(Json(serde_json::json!({ "ok": true, "slug": slug })))
}

async fn content_skill_update(State(st): State<AppState>, Path(slug): Path<String>,
    Json(body): Json<SkillWrite>) -> ApiResult
{
    let (params, version) = validate_skill_write(&st, &slug, &body).await?;
    let n = sqlx::query(
        "UPDATE skills SET name = $1, subject = $2, strand = $3, grade = $4, \
         expectation = $5, template = $6, params_json = $7, prereqs = $8, \
         source = 'user', template_version = $9 WHERE slug = $10 AND deleted = 0",
    ).bind(body.name.trim()).bind(body.subject.trim()).bind(body.strand.trim())
    .bind(body.grade).bind(body.expectation.trim()).bind(&body.template)
    .bind(params.to_string()).bind(body.prereqs.join(",")).bind(&version).bind(&slug)
    .execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "no such skill"));
    }
    Ok(Json(serde_json::json!({ "ok": true, "slug": slug })))
}

#[derive(Deserialize)]
struct PreviewReq { #[serde(default)] count: Option<usize> }

/// Adult preview: same generator students get, answers shown.
/// Also serves Templates-tab examples via a synthetic skill.
async fn content_skill_preview(State(st): State<AppState>, Path(slug): Path<String>,
    Json(body): Json<PreviewReq>) -> ApiResult
{
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let skill = skills.iter().find(|s| s.slug == slug)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let words = load_words(&st.pool).await;
    let count = body.count.unwrap_or(10).clamp(1, 30);
    Ok(Json(serde_json::json!({
        "skill": content_skill_json(skill, &skills),
        "items": engine::preview(&st.secret, skill, count, &words),
    })))
}

async fn content_template_preview(State(st): State<AppState>, Path(id): Path<String>,
    Json(body): Json<PreviewReq>) -> ApiResult
{
    let def = engine::templates().into_iter().find(|t| t.id == id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such template"))?;
    let mut params = serde_json::Map::new();
    if !def.op.is_empty() { params.insert("op".into(), serde_json::json!(def.op)); }
    let params = engine::validate_params(def.activity,
        &serde_json::Value::Object(params))
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    let skill = Skill {
        slug: format!("preview-{}", def.id), name: def.label.into(),
        subject: def.subject_hint.into(), strand: String::new(), grade: 1,
        expectation: String::new(), template: def.activity.into(),
        template_version: def.version.into(), params, prereqs: vec![],
    };
    let words = load_words(&st.pool).await;
    let count = body.count.unwrap_or(5).clamp(1, 30);
    Ok(Json(serde_json::json!({
        "template": def.id,
        "items": engine::preview(&st.secret, &skill, count, &words),
    })))
}


/// Ontario subjects + strands, seeded at startup idempotently
/// (not in the migration: wizard targets must stay empty).
/// Existing records are never overwritten — content_admin edits win.
async fn ensure_subjects(pool: &Pool) {
    const SUBJECTS: &[(&str, &str, &str, &str, i64)] = &[
        ("mathematics", "Mathematics", "🔢", "Number, algebra, data, spatial sense, financial literacy.", 1),
        ("language", "Language", "📚", "Foundations, comprehension, composition.", 2),
        ("science", "Science and Technology", "🔬", "Life systems, matter and energy, structures, Earth and space.", 3),
        ("social-studies", "Social Studies", "🌎", "Heritage, identity, people and environments.", 4),
        ("health-pe", "Health and Physical Education", "🏃", "Movement, healthy living, social-emotional learning.", 5),
        ("arts", "The Arts", "🎨", "Dance, drama, media arts, music, visual arts.", 6),
        ("music", "Music", "🎵", "Own subject here (Ontario files music under The Arts) — note names, rhythm, listening.", 7),
        ("computer-studies", "Computer Studies", "💻", "Binary and hex, boolean logic, gates, coding thinking.", 8),
    ];
    const STRANDS: &[(&str, &str)] = &[
        ("mathematics", "A. Social-Emotional Learning"),
        ("mathematics", "B. Number"),
        ("mathematics", "C. Algebra"),
        ("mathematics", "D. Data"),
        ("mathematics", "E. Spatial Sense"),
        ("mathematics", "F. Financial Literacy"),
        ("language", "A. Literacy Connections"),
        ("language", "B. Foundations of Language"),
        ("language", "C. Comprehension"),
        ("language", "D. Composition"),
        ("science", "A. STEM Skills"),
        ("science", "B. Life Systems"),
        ("science", "C. Matter and Energy"),
        ("science", "D. Structures and Mechanisms"),
        ("science", "E. Earth and Space Systems"),
        ("social-studies", "A. Heritage and Identity"),
        ("social-studies", "B. People and Environments"),
        ("health-pe", "A. Social-Emotional Learning"),
        ("health-pe", "B. Active Living"),
        ("health-pe", "C. Movement Competence"),
        ("health-pe", "D. Healthy Living"),
        ("arts", "Dance"),
        ("arts", "Drama"),
        ("arts", "Media Arts"),
        ("arts", "Music"),
        ("arts", "Visual Arts"),
        ("music", "Elements of Music"),
        ("music", "Reading Notation"),
        ("music", "Rhythm"),
        ("computer-studies", "Number Systems"),
        ("computer-studies", "Boolean Logic"),
        ("computer-studies", "Logic Gates"),
        ("computer-studies", "Digital Literacy"),
    ];
    for (slug, name, icon, desc, sort) in SUBJECTS {
        let _ = sqlx::query(
            "INSERT INTO subjects (slug, name, icon, description, sort) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT(slug) DO NOTHING",
        ).bind(slug).bind(name).bind(icon).bind(desc).bind(sort)
        .execute(pool).await;
    }
    for (i, (subject, name)) in STRANDS.iter().enumerate() {
        let _ = sqlx::query(
            "INSERT INTO strands (subject_slug, name, sort) VALUES ($1, $2, $3) \
             ON CONFLICT(subject_slug, name) DO NOTHING",
        ).bind(subject).bind(name).bind(i as i64).execute(pool).await;
    }
}


/// Distilled curriculum reference seed (own words, never copied
/// curriculum text), Ontario first; jurisdiction is a field so
/// other provinces slot in. Codes marked unverified where we
/// have not checked them against the official document.
async fn ensure_curriculum(pool: &Pool) {
    // (subject, grade_min, grade_max, strand, code, title, bullets, url, verified)
    const ENTRIES: &[(&str, i64, i64, &str, &str, &str, &str, &str, i64)] = &[
        ("mathematics", 1, 8, "B. Number", "B1/B2", "Number sense and operations (Grades 1–8)",
         "• Counting, comparing and representing whole numbers grows in range each year\n• Addition/subtraction facts are expected solid by about Grade 3\n• Multiplication/division facts by about Grade 5; Grade 4 reaches 10×10 and numbers to 10,000\n• Fractions start as parts of a whole and become operations later",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-mathematics/context/the-strands-in-the-mathematics-curriculum", 1),
        ("mathematics", 1, 8, "F. Financial Literacy", "F1", "Money concepts (Grades 1–8)",
         "• Coin and bill values, making amounts and change\n• Later years: budgets, interest, financial decisions",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-mathematics", 0),
        ("mathematics", 9, 9, "B. Number (MTH1W)", "B1", "MTH1W number (Grade 9 de-streamed)",
         "• Integers, rational numbers and powers with fluency\n• Percentages, rates and proportional reasoning in context\n• Code/strand detail unverified — check the official MTH1W document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/secondary-mathematics/courses/mth1w", 0),
        ("mathematics", 9, 9, "C. Algebra (MTH1W)", "C1/C2", "MTH1W algebra and linear relations",
         "• Algebraic expressions, equations and inequalities\n• Linear relations: tables, graphs, equations, slope and intercept\n• Code/strand detail unverified — check the official MTH1W document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/secondary-mathematics/courses/mth1w", 0),
        ("language", 1, 8, "B. Foundations of Language", "B2/B3", "Language foundations (Grades 1–8)",
         "• Letter sounds, phonics and word recognition build toward fluent reading\n• Sight words and vocabulary grow by level\n• Grammar and conventions support writing",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-language/grades/grade-4/strands", 1),
        ("language", 9, 9, "B. Foundations of Language (ENG1W)", "B3", "ENG1W vocabulary and comprehension",
         "• Academic vocabulary across subjects\n• Reading strategies: infer, justify with evidence\n• Code/strand detail unverified — check the official ENG1W document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/secondary-english", 0),
        ("science", 1, 8, "B. Life Systems", "B1", "Life systems (Grades 1–8)",
         "• Needs and characteristics of living things\n• Habitats, ecosystems, cells and body systems by year\n• Strand detail unverified — check the official document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-science-and-technology", 0),
        ("science", 1, 8, "C. Matter and Energy", "C1", "Matter and energy (Grades 1–8)",
         "• Properties of materials, states of matter, changes\n• Energy forms, conservation and devices in later years\n• Strand detail unverified — check the official document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-science-and-technology", 0),
        ("science", 9, 9, "A. STEM Skills (SNC1W)", "A1", "SNC1W scientific investigation",
         "• Hypothesis, variables, fair tests, evidence-based conclusions\n• Code/strand detail unverified — check the official SNC1W document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/secondary-science", 0),
        ("music", 1, 8, "Elements of Music", "", "Music elements (The Arts, Grades 1–8)",
         "• Pitch, rhythm/duration, dynamics, timbre, texture, form\n• Reading notation grows from simple patterns upward\n• Ontario files music under The Arts; Basecamp keeps it a subject",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-arts", 0),
        ("computer-studies", 1, 9, "Digital Literacy", "", "Digital literacy and keyboarding (Grades 1–9)",
         "• Keyboarding grows home row → reach rows → words → sentences; accuracy first, speed follows\n• Files/folders, internet safety, unplugged coding patterns, spreadsheet cells\n• Recommended external practice: Typing Jungle (edclub) — a full gamified typing course; Basecamp links out rather than copying it: https://www.edclub.com/library/typing-jungle",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/elementary-mathematics", 0),
        ("music", 9, 9, "Elements of Music (AMI1O)", "", "AMI1O music (Grade 9)",
         "• Creating, performing and responding with the elements of music\n• Notation, terminology and listening analysis\n• Code detail unverified — check the official document",
         "https://www.dcp.edu.gov.on.ca/en/curriculum/secondary-arts", 0),
    ];
    // All 13 provinces/territories: core subjects x elementary/
    // secondary bands, distilled own-words bullets, official
    // source landing page per jurisdiction (verified 2026-12-26
    // via official ministry sites; strand detail unverified).
    // (jurisdiction, official url, jurisdiction note)
    const JURISDICTIONS: &[(&str, &str, &str)] = &[
        ("Alberta", "https://www.alberta.ca/curriculum-and-programs-of-study",
         "Programs of Study; redesigned K-6 curricula rolling out, grades 7-12 earlier programs"),
        ("British Columbia", "https://curriculum.gov.bc.ca/curriculum/all/courses",
         "Know-Do-Understand: big ideas, curricular competencies, content"),
        ("Manitoba", "https://www.edu.gov.mb.ca/k12/cur/csai.html",
         "Early/middle/senior years frameworks of outcomes"),
        ("New Brunswick", "https://www.gnb.ca/en/topic/education-training/k-12/anglophone/education-plan.html",
         "Separate Anglophone and Francophone sectors; Atlantic framework roots"),
        ("Newfoundland and Labrador", "https://www.gov.nl.ca/education/files/k12_curriculum_guides_english_eng2202_2014_curr_guide_eng_2202.pdf",
         "Outcomes-based guides on the Atlantic Canada framework"),
        ("Nova Scotia", "https://curriculum.novascotia.ca/english-programs/course/english-language-arts-grade-3",
         "Atlantic framework roots; renewed outcomes by course"),
        ("Prince Edward Island", "https://www.princeedwardisland.ca/en/information/education-and-early-years/grades-10-to-12-curriculum",
         "Atlantic framework roots; curriculum by grade/course pages"),
        ("Quebec", "https://www.quebec.ca/en/education/preschool-elementary-and-secondary-schools/programs-training-evaluation/ministerial-examinations-evaluation-learning/evaluation-frameworks/elementary-secondary-school",
         "Quebec Education Program: elementary cycles + Secondary I-V, then CEGEP; French-language sector is the norm — Basecamp is English-only, entries describe it in English"),
        ("Saskatchewan", "https://curriculum.gov.sk.ca",
         "Outcomes and indicators by grade; high school courses numbered 10/20/30"),
        ("Northwest Territories", "https://www.ece.gov.nt.ca/en/curriculumrenewal",
         "Adapting British Columbia curriculum for NWT, phased in by grade division; Northern Studies and Indigenous languages remain local"),
        ("Nunavut", "https://www.gov.nu.ca/sites/default/files/publications/2025-08/07-AE_Arts_Curriculum_2025.pdf",
         "Made-in-Nunavut curriculum grounded in Inuit Qaujimajatuqangit rolling out grade by grade; later grades still Alberta-based until they switch"),
        ("Yukon", "https://yukon.ca/sites/default/files/2025-09/edu-outcome-strategy-mapping-2025-1.pdf",
         "British Columbia curriculum adapted with Yukon First Nations content; Dogwood diploma"),
    ];
    // (subject slug, display, elementary strand, secondary strand, focus)
    const CORE: &[(&str, &str, &str, &str, &str)] = &[
        ("mathematics", "Mathematics", "Number and operations", "Algebra and functions",
         "number sense, operations, patterns, shape, data and problem solving"),
        ("language", "Language / English Language Arts", "Foundations of language", "Comprehension and composition",
         "reading, writing, speaking, listening and vocabulary"),
        ("science", "Science", "Life, matter, earth and energy", "Scientific investigation",
         "inquiry, living things, matter and energy, earth and space"),
        ("social-studies", "Social Studies", "Heritage, identity, people and environments", "History, geography and civics",
         "community, maps, timelines, sources, citizenship and Canada"),
        ("arts", "Arts / Music", "Elements of the arts", "Creating, performing, responding",
         "music, visual arts, drama and dance elements and creation"),
        ("health-pe", "Health and Physical Education", "Healthy living and movement", "Active living and well-being",
         "movement skills, healthy choices, safety and well-being"),
    ];
    let mut all: Vec<(String,String,i64,i64,String,String,String,String,String,i64)> = ENTRIES.iter()
        .map(|(subject,gmin,gmax,strand,code,title,bullets,url,verified)|
            ("Ontario".into(), subject.to_string(), *gmin, *gmax, strand.to_string(),
             code.to_string(), title.to_string(), bullets.to_string(), url.to_string(), *verified))
        .collect();
    for (jurisdiction, url, note) in JURISDICTIONS {
        for (subject, display, elem_strand, sec_strand, focus) in CORE {
            for (gmin, gmax, band, strand) in
                [(1, 8, "elementary", *elem_strand), (9, 12, "secondary", *sec_strand)] {
                all.push((jurisdiction.to_string(), subject.to_string(), gmin, gmax,
                    strand.to_string(), String::new(),
                    format!("{display} ({jurisdiction}, {band} grades {gmin}-{gmax})"),
                    format!("\u{2022} Focus: {focus}\n\u{2022} {note}\n\u{2022} Distilled summary only — strand/code detail unverified, check the official source"),
                    url.to_string(), 0));
            }
        }
    }
    for (jurisdiction, subject, gmin, gmax, strand, code, title, bullets, url, verified) in &all {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM curriculum_entries \
             WHERE jurisdiction = $1 AND subject = $2 AND title = $3",
        ).bind(jurisdiction).bind(subject).bind(title).fetch_one(pool).await.unwrap_or(0);
        if exists == 0 {
            let _ = sqlx::query(
                "INSERT INTO curriculum_entries (jurisdiction, subject, grade_min, \
                 grade_max, strand, code, title, bullets, source_url, source_verified) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            ).bind(jurisdiction).bind(subject).bind(gmin).bind(gmax).bind(strand).bind(code)
            .bind(title).bind(bullets).bind(url).bind(verified)
            .execute(pool).await;
        }
    }
    // Link seeded skills to entries by subject+strand family.
    let entries: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, subject, strand FROM curriculum_entries WHERE jurisdiction = 'Ontario'")
        .fetch_all(pool).await.unwrap_or_default();
    let skills = load_skills(pool).await.unwrap_or_default();
    for skill in &skills {
        let strand_head = skill.strand.split(" (").next().unwrap_or("");
        if let Some((id, _, _)) = entries.iter().find(|(_, subj, strand)| {
            subj == &skill.subject
                && strand.split(" (").next().unwrap_or("") == strand_head
        }) {
            let _ = sqlx::query(
                "INSERT INTO skill_curriculum (skill_slug, entry_id) VALUES ($1, $2) \
                 ON CONFLICT(skill_slug, entry_id) DO NOTHING",
            ).bind(&skill.slug).bind(id).execute(pool).await;
        }
    }
}

async fn load_subjects(pool: &Pool) -> Vec<serde_json::Value> {
    let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT slug, name, icon, description, sort FROM subjects ORDER BY sort, name",
    ).fetch_all(pool).await.unwrap_or_default();
    let strands: Vec<(String, String)> = sqlx::query_as(
        "SELECT subject_slug, name FROM strands ORDER BY sort, name",
    ).fetch_all(pool).await.unwrap_or_default();
    let skills = load_skills(pool).await.unwrap_or_default();
    rows.into_iter().map(|r| serde_json::json!({
        "slug": r.0, "name": r.1, "icon": r.2, "description": r.3, "sort": r.4,
        "strands": strands.iter().filter(|x| x.0 == r.0)
            .map(|x| x.1.clone()).collect::<Vec<_>>(),
        "skill_count": skills.iter().filter(|s| s.subject == r.0).count(),
    })).collect()
}

async fn content_subjects(State(st): State<AppState>) -> ApiResult {
    Ok(Json(serde_json::json!({ "subjects": load_subjects(&st.pool).await })))
}

async fn kiosk_subjects(State(st): State<AppState>) -> ApiResult {
    // Public: subject names/icons only, for the kiosk picker.
    let subjects: Vec<serde_json::Value> = load_subjects(&st.pool).await
        .into_iter().filter(|s| s["skill_count"].as_i64().unwrap_or(0) > 0)
        .map(|s| serde_json::json!({
            "slug": s["slug"], "name": s["name"], "icon": s["icon"] }))
        .collect();
    Ok(Json(serde_json::json!({ "subjects": subjects })))
}

#[derive(Deserialize)]
struct SubjectWrite {
    #[serde(default)] slug: String,
    name: String,
    #[serde(default)] icon: String,
    #[serde(default)] description: String,
    #[serde(default)] sort: i64,
    #[serde(default)] strands: Vec<String>,
}

async fn write_strands(st: &AppState, slug: &str, strands: &[String])
    -> Result<(), (StatusCode, Json<serde_json::Value>)>
{
    sqlx::query("DELETE FROM strands WHERE subject_slug = $1")
        .bind(slug).execute(&st.pool).await.map_err(db_err)?;
    for (i, name) in strands.iter().map(|x| x.trim()).filter(|x| !x.is_empty()).enumerate() {
        sqlx::query("INSERT INTO strands (subject_slug, name, sort) VALUES ($1, $2, $3) \
                     ON CONFLICT(subject_slug, name) DO UPDATE SET sort = excluded.sort")
            .bind(slug).bind(name).bind(i as i64)
            .execute(&st.pool).await.map_err(db_err)?;
    }
    Ok(())
}

async fn content_subject_create(State(st): State<AppState>,
    Json(body): Json<SubjectWrite>) -> ApiResult
{
    let slug = if body.slug.trim().is_empty() { slugify(&body.name) }
        else { slugify(&body.slug) };
    if slug.is_empty() || body.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "name is required"));
    }
    let n = sqlx::query(
        "INSERT INTO subjects (slug, name, icon, description, sort) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT(slug) DO NOTHING",
    ).bind(&slug).bind(body.name.trim()).bind(body.icon.trim())
    .bind(body.description.trim()).bind(body.sort)
    .execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::CONFLICT, &format!("subject '{slug}' exists")));
    }
    write_strands(&st, &slug, &body.strands).await?;
    Ok(Json(serde_json::json!({ "ok": true, "slug": slug })))
}

async fn content_subject_update(State(st): State<AppState>, Path(slug): Path<String>,
    Json(body): Json<SubjectWrite>) -> ApiResult
{
    if body.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "name is required"));
    }
    let n = sqlx::query(
        "UPDATE subjects SET name = $1, icon = $2, description = $3, sort = $4 \
         WHERE slug = $5",
    ).bind(body.name.trim()).bind(body.icon.trim())
    .bind(body.description.trim()).bind(body.sort).bind(&slug)
    .execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "no such subject"));
    }
    write_strands(&st, &slug, &body.strands).await?;
    Ok(Json(serde_json::json!({ "ok": true, "slug": slug })))
}

/// Parent-chosen plan subjects for a student (slug, minutes),
/// defaulting to mathematics + language 15 each.
async fn goal_subjects(pool: &Pool, student_id: i64) -> Vec<(String, i64)> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT subject, minutes FROM goal_subjects \
         WHERE student_id = $1 AND minutes > 0 ORDER BY subject",
    ).bind(student_id).fetch_all(pool).await.unwrap_or_default();
    if rows.is_empty() {
        vec![("mathematics".into(), 15), ("language".into(), 15)]
    } else { rows }
}

async fn content_curriculum(State(st): State<AppState>) -> ApiResult {
    let rows: Vec<(i64, String, String, i64, i64, String, String, String, String, String, i64)> =
        sqlx::query_as(
            "SELECT id, jurisdiction, subject, grade_min, grade_max, strand, code, \
             title, bullets, source_url, source_verified FROM curriculum_entries \
             ORDER BY jurisdiction, subject, grade_min, strand, title",
        ).fetch_all(&st.pool).await.unwrap_or_default();
    let links: Vec<(String, i64)> = sqlx::query_as(
        "SELECT skill_slug, entry_id FROM skill_curriculum")
        .fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "entries": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "jurisdiction": r.1, "subject": r.2,
            "grade_min": r.3, "grade_max": r.4, "strand": r.5, "code": r.6,
            "title": r.7, "bullets": r.8, "source_url": r.9,
            "source_verified": r.10 == 1,
            "skills": links.iter().filter(|l| l.1 == r.0)
                .map(|l| l.0.clone()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct CurriculumWrite {
    #[serde(default = "default_jurisdiction")] jurisdiction: String,
    subject: String,
    grade_min: i64,
    grade_max: i64,
    #[serde(default)] strand: String,
    #[serde(default)] code: String,
    title: String,
    #[serde(default)] bullets: String,
    #[serde(default)] source_url: String,
    #[serde(default)] source_verified: bool,
    #[serde(default)] skills: Vec<String>,
}
fn default_jurisdiction() -> String { "Ontario".into() }

fn validate_curriculum(body: &CurriculumWrite)
    -> Result<(), (StatusCode, Json<serde_json::Value>)>
{
    if body.title.trim().is_empty() || body.subject.trim().is_empty()
        || body.jurisdiction.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST,
            "jurisdiction, subject and title are required"));
    }
    if !(1..=12).contains(&body.grade_min) || !(1..=12).contains(&body.grade_max)
        || body.grade_max < body.grade_min {
        return Err(err(StatusCode::BAD_REQUEST, "grade range must be within 1–12"));
    }
    if !body.source_url.is_empty()
        && !body.source_url.starts_with("https://")
        && !body.source_url.starts_with("http://") {
        return Err(err(StatusCode::BAD_REQUEST, "source link must be http(s)"));
    }
    Ok(())
}

async fn write_curriculum_links(st: &AppState, entry_id: i64, skills: &[String])
    -> Result<(), (StatusCode, Json<serde_json::Value>)>
{
    sqlx::query("DELETE FROM skill_curriculum WHERE entry_id = $1")
        .bind(entry_id).execute(&st.pool).await.map_err(db_err)?;
    for slug in skills {
        sqlx::query("INSERT INTO skill_curriculum (skill_slug, entry_id) \
                     VALUES ($1, $2) ON CONFLICT(skill_slug, entry_id) DO NOTHING")
            .bind(slug).bind(entry_id).execute(&st.pool).await.map_err(db_err)?;
    }
    Ok(())
}

async fn content_curriculum_create(State(st): State<AppState>,
    Json(body): Json<CurriculumWrite>) -> ApiResult
{
    validate_curriculum(&body)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO curriculum_entries (jurisdiction, subject, grade_min, grade_max, \
         strand, code, title, bullets, source_url, source_verified) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    ).bind(body.jurisdiction.trim()).bind(body.subject.trim())
    .bind(body.grade_min).bind(body.grade_max).bind(body.strand.trim())
    .bind(body.code.trim()).bind(body.title.trim()).bind(body.bullets.trim())
    .bind(body.source_url.trim()).bind(if body.source_verified { 1 } else { 0 })
    .fetch_one(&st.pool).await.map_err(db_err)?;
    write_curriculum_links(&st, id, &body.skills).await?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

async fn content_curriculum_update(State(st): State<AppState>, Path(id): Path<i64>,
    Json(body): Json<CurriculumWrite>) -> ApiResult
{
    validate_curriculum(&body)?;
    let n = sqlx::query(
        "UPDATE curriculum_entries SET jurisdiction = $1, subject = $2, \
         grade_min = $3, grade_max = $4, strand = $5, code = $6, title = $7, \
         bullets = $8, source_url = $9, source_verified = $10 WHERE id = $11",
    ).bind(body.jurisdiction.trim()).bind(body.subject.trim())
    .bind(body.grade_min).bind(body.grade_max).bind(body.strand.trim())
    .bind(body.code.trim()).bind(body.title.trim()).bind(body.bullets.trim())
    .bind(body.source_url.trim()).bind(if body.source_verified { 1 } else { 0 })
    .bind(id).execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "no such curriculum entry"));
    }
    write_curriculum_links(&st, id, &body.skills).await?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

async fn content_words(State(st): State<AppState>) -> ApiResult {
    let rows: Vec<(String, i64, String, String, String)> = sqlx::query_as(
        "SELECT word, level, kind, hint, source FROM words WHERE deleted = 0 \
         ORDER BY level, word",
    ).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "words": rows.iter().map(|r| serde_json::json!({
            "word": r.0, "level": r.1, "kind": r.2, "hint": r.3, "source": r.4,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct WordAdd { word: String, level: i64, kind: Option<String>, hint: Option<String> }

async fn content_word_add(State(st): State<AppState>, Json(body): Json<WordAdd>) -> ApiResult {
    if body.word.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "word is required"));
    }
    sqlx::query(
        "INSERT INTO words (word, level, kind, hint, source, deleted) VALUES ($1, $2, $3, $4, 'user', 0) \
         ON CONFLICT(word) DO UPDATE SET level = excluded.level, kind = excluded.kind, \
         hint = excluded.hint, source = 'user', deleted = 0",
    ).bind(body.word.trim().to_lowercase()).bind(body.level.clamp(1, 12))
    .bind(body.kind.unwrap_or_else(|| "sight".into()))
    .bind(body.hint.unwrap_or_default())
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn content_reload(State(st): State<AppState>) -> ApiResult {
    let (skills, words) = seed::apply_content(&st.pool).await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("reload failed: {e}")))?;
    Ok(Json(serde_json::json!({ "ok": true, "skills": skills, "words": words })))
}

async fn content_export(State(st): State<AppState>) -> Response {
    match seed::export_overlay(&st.pool).await {
        Ok(csv) => (
            [(header::CONTENT_TYPE, "text/csv")],
            csv,
        ).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")).into_response(),
    }
}

async fn admin_profiles(State(st): State<AppState>,
    Extension(user): Extension<CurrentUser>) -> ApiResult {
    if !user.has(auth::ROLE_SITE) {
        return Err(err(StatusCode::FORBIDDEN, "site admin only"));
    }
    let rows: Vec<(i64, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, janus_sub, display_name, kind, enabled FROM profiles ORDER BY kind, display_name",
    ).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "mode": if st.auth.is_janus() { "janus" } else { "standalone" },
        "roles": auth::ALL_ROLES,
        "profiles": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "janus_sub": r.1, "display_name": r.2,
            "kind": r.3, "enabled": r.4 == 1,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct ToggleProfile { enabled: bool }

async fn admin_profile_toggle(State(st): State<AppState>,
    Extension(user): Extension<CurrentUser>, Path(id): Path<i64>,
    Json(body): Json<ToggleProfile>) -> ApiResult
{
    if !user.has(auth::ROLE_SITE) {
        return Err(err(StatusCode::FORBIDDEN, "site admin only"));
    }
    sqlx::query("UPDATE profiles SET enabled = $1 WHERE id = $2")
        .bind(body.enabled as i64).bind(id).execute(&st.pool).await.map_err(db_err)?;
    if !body.enabled {
        let _ = sqlx::query("DELETE FROM sessions WHERE profile_id = $1")
            .bind(id).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------- startup ----------

async fn seed_demo(pool: &Pool) -> anyhow::Result<()> {
    let existing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM profiles WHERE janus_sub = 'demo-student'",
    ).fetch_one(pool).await?;
    if existing > 0 {
        return Ok(());
    }
    let t = auth::now();
    let pin_hash = hash_pin("1234")?;
    let student_id: i64 = sqlx::query_scalar(
        "INSERT INTO profiles (janus_sub, display_name, avatar, kind, pin_hash, created_at) \
         VALUES ('demo-student', 'Demo Student', '🦊', 'student', $1, $2) RETURNING id",
    ).bind(pin_hash).bind(t).fetch_one(pool).await?;
    for (sub, name, kind) in [
        ("demo-parent", "Demo Parent", "parent"),
        ("demo-teacher", "Demo Teacher", "teacher"),
        ("demo-content", "Demo Content Admin", "content_admin"),
        ("demo-site", "Demo Site Admin", "site_admin"),
    ] {
        sqlx::query(
            "INSERT INTO profiles (janus_sub, display_name, kind, created_at) VALUES ($1, $2, $3, $4)",
        ).bind(sub).bind(name).bind(kind).bind(t).execute(pool).await?;
    }
    sqlx::query("INSERT INTO parent_links (parent_sub, student_id) VALUES ('demo-parent', $1)")
        .bind(student_id).execute(pool).await?;
    sqlx::query(
        "INSERT INTO teacher_links (teacher_sub, student_id, class_name) \
         VALUES ('demo-teacher', $1, 'Demo Class')",
    ).bind(student_id).execute(pool).await?;
    sqlx::query("INSERT INTO goals (student_id) VALUES ($1) ON CONFLICT(student_id) DO NOTHING")
        .bind(student_id).execute(pool).await?;
    for (name, price, cooldown) in [
        ("Pick Friday's movie", 100, 7),
        ("Extra 30 minutes of screen time", 60, 0),
        ("Choose what's for dinner", 80, 0),
        ("Trip to the park", 150, 0),
    ] {
        sqlx::query(
            "INSERT INTO rewards (parent_sub, student_id, name, price, cooldown_days, created_at) \
             VALUES ('demo-parent', $1, $2, $3, $4, $5)",
        ).bind(student_id).bind(name).bind(price).bind(cooldown).bind(t)
        .execute(pool).await?;
    }
    sqlx::query(
        "INSERT INTO recommendations (student_id, skill, by_sub, note, created_at, source) \
         VALUES ($1, 'number-bonds-20', 'demo-parent', 'Warm up with these!', $2, 'parent')",
    ).bind(student_id).bind(t).execute(pool).await?;
    println!("seed: demo accounts created (student PIN 1234; parent/teacher/admin demo logins)");
    Ok(())
}

// ---------- CLI twin of the backend wizard ----------
//
// `basecamp test-db|migrate-db --to <url> [--schema <name>]
// [--wipe] [--verbose]` — the headless path (Kubernetes job,
// shell on the host) running exactly the Settings wizard's code
// (src/backend.rs). Hand-rolled parsing, matching the siblings:
// two verbs, no nested flags worth a dependency.

fn parse_to_url(args: &[String]) -> anyhow::Result<String> {
    let mut url = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--to" => {
                url = args.get(i + 1).cloned();
                i += 2;
            }
            "--schema" => i += 2,
            "--wipe" | "--verbose" => i += 1,
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }
    url.ok_or_else(|| {
        anyhow::anyhow!(
            "usage: basecamp test-db|migrate-db --to <url> [--schema <name>] [--wipe] [--verbose]"
        )
    })
}

fn parse_schema(args: &[String]) -> String {
    args.windows(2)
        .find(|w| w[0] == "--schema")
        .map(|w| w[1].clone())
        .unwrap_or_default()
}

async fn test_db_cli(args: &[String]) -> anyhow::Result<i32> {
    let verbose = args.iter().any(|a| a == "--verbose");
    let target = backend::target_from_url_schema(&parse_to_url(args)?, &parse_schema(args))?;
    match backend::test_connect(&target).await {
        Ok(probe) => {
            println!("connection OK: {}", probe.target_display);
            if !probe.schema.is_empty() {
                println!("schema: {}", probe.schema);
            }
            println!(
                "existing tables in target: {}",
                if probe.tables.is_empty() {
                    "(none)".to_string()
                } else {
                    probe.tables.join(", ")
                }
            );
            for warning in &probe.warnings {
                println!("warning: {warning}");
            }
            Ok(0)
        }
        Err(e) => {
            eprintln!("connection FAILED: {} ({})", target.display, e.message);
            if verbose {
                // Sanitized when categorized: no password, no
                // credential-bearing URL.
                eprintln!("detail: {}", e.detail);
            }
            Ok(1)
        }
    }
}

async fn migrate_db_cli(args: &[String]) -> anyhow::Result<i32> {
    let wipe = args.iter().any(|a| a == "--wipe");
    let verbose = args.iter().any(|a| a == "--verbose");
    let target = backend::target_from_url_schema(&parse_to_url(args)?, &parse_schema(args))?;
    let config = db::DbConfig::from_env();
    let current = backend::target_from_url_schema(&config.database_url, &config.db_schema)?;
    eprintln!(
        "migrating {} -> {}{}",
        current.display,
        target.display,
        if wipe { " (WIPE target first)" } else { "" }
    );
    eprintln!("note: stop the Basecamp server first; the CLI cannot pause a running server.");
    let pool = db::connect(&config).await?;
    match backend::migrate(&pool, &current, &target, wipe).await {
        Ok(report) => {
            for count in &report.counts {
                println!("  {:<22} {} rows", count.table, count.rows);
            }
            println!("Database migration complete.");
            println!(
                "Sessions were not migrated: everyone logs in again. \
                 Student PINs did migrate and keep working."
            );
            println!(
                "Keep DATA_DIR ({}): seed + overlay files live there, not in the database.",
                std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into())
            );
            println!("Please update your environment to:");
            for line in target.env_assignment().lines() {
                println!("  {line}");
            }
            println!("then restart Basecamp. The old database is untouched as a fallback.");
            Ok(0)
        }
        Err(e) => {
            eprintln!("migration FAILED: {}", e.message);
            if verbose {
                eprintln!("detail: {}", e.detail);
            }
            Ok(1)
        }
    }
}

fn print_help() {
    println!("usage: basecamp                 serve the API");
    println!("       basecamp test-db --to <url> [--schema <name>] [--verbose]");
    println!("       basecamp migrate-db --to <url> [--schema <name>] [--wipe] [--verbose]");
    println!("                                copy all data to a new backend (SQLite/PostgreSQL);");
    println!("                                sessions do not migrate, student PINs do. Stop the");
    println!("                                server first, then update DATABASE_URL");
    println!("                                (+ BASECAMP_DB_SCHEMA) in your environment and");
    println!("                                restart — Basecamp never writes .env (it may be");
    println!("                                a Helm secret).");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let code = match args[0].as_str() {
            "test-db" => test_db_cli(&args[1..]).await?,
            "migrate-db" => migrate_db_cli(&args[1..]).await?,
            "help" | "--help" | "-h" => {
                print_help();
                0
            }
            other => anyhow::bail!(
                "unknown command '{other}' (try: test-db, migrate-db, help)"
            ),
        };
        std::process::exit(code);
    }
    // Backend selection: DATABASE_URL picks SQLite vs Postgres,
    // BASECAMP_DB_SCHEMA a dedicated schema in a shared Postgres.
    // db::connect runs the matching embedded migrations.
    let db_config = db::DbConfig::from_env();
    let pool = db::connect(&db_config).await?;
    println!(
        "database: {}",
        backend::target_from_url_schema(&db_config.database_url, &db_config.db_schema)
            .map(|t| t.display)
            .unwrap_or_else(|_| "unknown".into())
    );
    // First run only, either backend: seed + overlay into an empty
    // database; later boots never reload over live data.
    seed::seed_if_empty(&pool).await?;
    ensure_subjects(&pool).await;
    ensure_curriculum(&pool).await;
    // School years: seed 2026-2027 once (startup, not migration,
    // so backend-wizard targets stay empty) and adopt any
    // pre-year classrooms into it.
    let years: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM school_years")
        .fetch_one(&pool).await.unwrap_or(0);
    if years == 0 {
        let _ = sqlx::query(
            "INSERT INTO school_years (label, starts_on, ends_on, created_at) \
             VALUES ('2026-2027', '2026-09-01', '2027-06-30', $1) \
             ON CONFLICT(label) DO NOTHING",
        ).bind(auth::now()).execute(&pool).await;
    }
    let _ = sqlx::query(
        "UPDATE classrooms SET school_year_id = \
         (SELECT id FROM school_years WHERE label = '2026-2027') \
         WHERE school_year_id = 0",
    ).execute(&pool).await;

    let config = AuthConfig::from_env()?;
    let janus = config.mode == auth::AuthMode::Janus;
    // Default board/school adopt existing classrooms (R4A);
    // Ontario closures seed for 2026-2027 as editable records.
    people::ensure_default_taxonomy(&pool, !janus).await;
    people::ensure_ontario_closures(&pool).await;
    if !janus {
        seed_demo(&pool).await?;
        people::ensure_default_taxonomy(&pool, true).await;
    }
    // Item-signing secret: env, else generated once and persisted.
    let secret = match std::env::var("ITEM_SECRET") {
        Ok(s) if !s.is_empty() => s,
        _ => {
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT value FROM settings WHERE key = 'item_secret'",
            ).fetch_optional(&pool).await.ok().flatten();
            match existing {
                Some(s) => s,
                None => {
                    let s = auth::random_token();
                    let _ = sqlx::query(
                        "INSERT INTO settings (key, value) VALUES ('item_secret', $1) \
                         ON CONFLICT(key) DO NOTHING",
                    ).bind(&s).execute(&pool).await;
                    s
                }
            }
        }
    };
    let auth_state = AuthState::new(pool.clone(), config, secret.clone());
    let backend_state = backend::BackendState::new(pool.clone(), db_config);
    let state = AppState { pool, auth: auth_state.clone(), secret, chat: chat::ChatState::default() };

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/kiosk/skills", get(kiosk_skills))
        .route("/api/kiosk/subjects", get(kiosk_subjects))
        .route("/api/kiosk/start", post(kiosk_start))
        .route("/api/answer", post(answer))
        .route("/api/profiles/picker", get(picker))
        .route("/api/login/pin", post(login_pin))
        .route("/api/login/demo", post(login_demo))
        .route("/api/skills", get(skills_list))
        .route("/api/chat/start", post(chat::start))
        .route("/api/chat/pair", post(chat::pair))
        .route("/api/chat/incoming", get(chat::incoming))
        .route("/api/chat/{id}/action", post(chat::action))
        .route("/api/chat/{id}/ws", get(chat::ws))
        .route("/api/forum/boards", get(forum::list_boards).post(forum::create_board))
        .route("/api/forum/boards/{id}/threads", get(forum::list_threads).post(forum::create_thread))
        .route("/api/forum/boards/{id}/flags", get(forum::list_flags))
        .route("/api/forum/threads/{id}", get(forum::get_thread))
        .route("/api/forum/threads/{id}/posts", post(forum::create_post))
        .route("/api/forum/threads/{id}/moderate", post(forum::moderate_thread))
        .route("/api/forum/posts/{id}/delete", post(forum::delete_post))
        .route("/api/forum/posts/{id}/flag", post(forum::flag_post))
        .route("/api/forum/flags/{id}/resolve", post(forum::resolve_flag))
        .route("/api/notifications", get(notifications))
        .route("/api/notifications/read", post(notifications_read))
        .route("/api/student/home", get(student_home))
        .route("/api/set/start", post(|State(st): State<AppState>, Json(req): Json<StartSet>| async move {
            match make_set(&st, &req).await {
                Ok(v) => Json(v).into_response(),
                Err(e) => e.into_response(),
            }
        }))
        .route("/api/set/complete", post(set_complete))
        .route("/api/student/store", get(student_store))
        .route("/api/student/redeem", post(student_redeem))
        .route("/api/student/backpack/start", post(backpack::start))
        .route("/api/student/backpack/answer", post(backpack::answer))
        .route("/api/student/backpack/end", post(backpack::end))
        .route("/api/student/arena", get(arena_history))
        .route("/api/student/arena/start", post(arena_start))
        .route("/api/student/arena/answer", post(arena_answer))
        .route("/api/parent/children", get(parent_children))
        .route("/api/parent/goals", post(parent_goals))
        .route("/api/parent/recommend", post(parent_recommend))
        .route("/api/parent/rewards", get(parent_rewards_list).post(parent_reward_create))
        .route("/api/parent/rewards/{id}", put(parent_reward_update).delete(parent_reward_delete))
        .route("/api/parent/redemptions/{id}/decide", post(parent_redemption_decide))
        .route("/api/parent/students", post(parent_create_student))
        .route("/api/parent/unlinked-students", get(unlinked_students))
        .route("/api/parent/reset-pin", post(parent_reset_pin))
        .route("/api/teacher/roster", get(teacher_roster))
        .route("/api/teacher/assign", post(teacher_assign))
        .route("/api/teacher/students", post(teacher_create_student))
        .route("/api/teacher/students/{id}", put(people::update_student_profile))
        .route("/api/teacher/unlinked-students", get(unlinked_students))
        .route("/api/teacher/reset-pin", post(teacher_reset_pin))
        .route("/api/content/skills", get(content_skills).post(content_skill_create))
        .route("/api/content/skills/{slug}", put(content_skill_update))
        .route("/api/content/skills/{slug}/preview", post(content_skill_preview))
        .route("/api/content/templates", get(content_templates))
        .route("/api/content/templates/{id}/preview", post(content_template_preview))
        .route("/api/content/subjects", get(content_subjects).post(content_subject_create))
        .route("/api/content/subjects/{slug}", put(content_subject_update))
        .route("/api/content/curriculum", get(content_curriculum).post(content_curriculum_create))
        .route("/api/content/curriculum/{id}", put(content_curriculum_update))
        .route("/api/content/words", get(content_words).post(content_word_add))
        .route("/api/content/reload", post(content_reload))
        .route("/api/content/export", get(content_export))
        .route("/api/teacher/school-years", get(people::list_school_years))
        .route("/api/admin/school-years", get(people::list_school_years).post(people::create_school_year))
        .route("/api/admin/school-years/{id}", put(people::update_school_year).delete(people::delete_school_year))
        .route("/api/teacher/classrooms", get(people::list_classrooms).post(people::create_classroom))
        .route("/api/teacher/classrooms/{id}/status", post(people::set_classroom_status))
        .route("/api/teacher/classrooms/{id}", get(people::classroom_detail)
            .put(people::update_classroom).delete(people::delete_classroom))
        .route("/api/teacher/classrooms/{id}/students", post(people::roster_add))
        .route("/api/teacher/classrooms/{id}/students/{student_id}", delete(people::roster_remove))
        .route("/api/people/parents", get(people::known_parents))
        .route("/api/people/link-parent", post(people::link_parent))
        .route("/api/people/link-student", post(people::link_student))
        .route("/api/people/unlink-parent", post(people::unlink_parent))
        .route("/api/people/invite", post(people::create_invite))
        .route("/api/people/invites", get(people::list_invites))
        .route("/api/people/invites/{id}/revoke", post(people::revoke_invite))
        .route("/api/invites/claim", post(people::claim_invite))
        .route("/api/admin/boards", get(people::list_boards).post(people::create_board))
        .route("/api/admin/boards/{id}", put(people::update_board).delete(people::delete_board))
        .route("/api/admin/schools", get(people::list_schools).post(people::create_school))
        .route("/api/admin/schools/{id}", put(people::update_school).delete(people::delete_school))
        .route("/api/admin/taxonomy-people", get(people::taxonomy_people))
        .route("/api/admin/teacher-schools", post(people::add_teacher_school))
        .route("/api/admin/teacher-schools/remove", post(people::remove_teacher_school))
        .route("/api/admin/admin-scopes", post(people::set_admin_scope))
        .route("/api/admin/admin-scopes/remove", post(people::remove_admin_scope))
        .route("/api/admin/closures", get(people::list_closures).post(people::create_closure))
        .route("/api/admin/closures/{id}", put(people::update_closure).delete(people::delete_closure))
        .route("/api/teacher/schools", get(people::my_schools))
        .route("/api/calendar", get(people::get_calendar))
        .route("/api/admin/profiles", get(admin_profiles))
        .route("/api/admin/profiles/{id}", post(admin_profile_toggle))
        .with_state(state)
        .merge(auth::auth_routes().with_state(auth_state.clone()))
        // Settings database-backend wizard; handlers gate
        // themselves to site_admin (see backend.rs header).
        .merge(backend::backend_routes().with_state(backend_state.clone()))
        .layer(middleware::from_fn_with_state(auth_state, auth::auth_middleware))
        // Outermost: during a backend migration, writes get a
        // clear 503 before auth/session work touches the source.
        .layer(middleware::from_fn_with_state(
            backend_state.maintenance.clone(),
            backend::maintenance_guard,
        ));

    let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("basecamp listening on {bind} (mode: {})",
        if janus { "janus" } else { "standalone/demo" });
    // ConnectInfo gives the wizard handlers the TCP peer for
    // attempt rate limiting.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod ledger_tests {
    use super::*;

    fn rec(id: i64, source: &str, done: bool, set_id: i64) -> RecRow {
        RecRow {
            id, skill: "bonds".into(), by_name: "Ms T".into(),
            source: source.into(), note: String::new(), done,
            created_at: 100, done_at: if done { 200 } else { 0 },
            set_id, classroom_name: "R4A".into(), school_year_label: "2026-2027".into(),
            school_name: "Default School".into(), board_name: "Default School Board".into(),
        }
    }
    fn set(id: i64, source: &str, rec_id: i64, at: i64) -> SetRow {
        SetRow {
            id, skill: "bonds".into(), items: 10, accuracy: 0.8,
            avg_ms: 3000, created_at: at, source: source.into(),
            recommendation_id: rec_id, typing_wpm: 0.0, typing_accuracy: 0.0,
        }
    }
    fn name(_: &str) -> (String, String) {
        ("Number bonds".into(), "mathematics".into())
    }

    #[test]
    fn multi_class_assignments_both_labelled_no_duplication() {
        // Child in two classes, different teachers assigning
        // different skills: ledger shows both, each labelled by
        // teacher/classroom/school, exactly once.
        let mut a = rec(1, "teacher", false, 0);
        a.by_name = "Ms A".into(); a.classroom_name = "R4A".into();
        let mut b = rec(2, "teacher", true, 9);
        b.by_name = "Mr B".into(); b.classroom_name = "Music 4".into();
        b.school_name = "Other School".into(); b.skill = "rhyme".into();
        let rows = derive_ledger(&[a, b], &[set(9, "teacher", 2, 300)], &name);
        assert_eq!(rows.len(), 2);
        let labels: Vec<String> = rows.iter().map(|r| format!("{}|{}|{}",
            r["assigned_by"].as_str().unwrap(),
            r["classroom_name"].as_str().unwrap(),
            r["school_name"].as_str().unwrap())).collect();
        assert!(labels.contains(&"Ms A|R4A|Default School".to_string()));
        assert!(labels.contains(&"Mr B|Music 4|Other School".to_string()));
    }

    #[test]
    fn assigned_pending_row_before_attempt() {
        let rows = derive_ledger(&[rec(1, "teacher", false, 0)], &[], &name);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["status"], "pending");
        assert_eq!(rows[0]["source"], "teacher");
        assert_eq!(rows[0]["assigned_by"], "Ms T");
        assert_eq!(rows[0]["classroom_name"], "R4A");
        assert!(rows[0]["attempted_at"].is_null());
        assert!(rows[0]["score"].is_null());
    }

    #[test]
    fn assigned_attempted_is_one_row_with_score_and_time() {
        let rows = derive_ledger(
            &[rec(1, "parent", true, 7)], &[set(7, "parent", 1, 200)], &name);
        assert_eq!(rows.len(), 1, "assignment + set merge into one ledger row");
        assert_eq!(rows[0]["status"], "done");
        assert_eq!(rows[0]["attempted_at"], 200);
        assert_eq!(rows[0]["duration_ms"], 30_000);
        assert_eq!(rows[0]["correct"], 8);
        assert_eq!(rows[0]["score"], 0.8);
    }

    #[test]
    fn self_and_plan_sets_are_rows_newest_first() {
        let rows = derive_ledger(&[], &[
            set(1, "self", 0, 100), set(2, "plan", 0, 300), set(3, "", 0, 200),
        ], &name);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["source"], "plan");
        assert_eq!(rows[1]["source"], "unknown", "pre-ledger source stays unknown");
        assert_eq!(rows[2]["source"], "self");
        assert!(rows[2]["assigned_at"].is_null());
    }

    #[test]
    fn legacy_done_assignment_shows_unknown_score() {
        let rows = derive_ledger(&[rec(1, "", true, 0)], &[], &name);
        assert_eq!(rows[0]["status"], "done");
        assert_eq!(rows[0]["source"], "assigned");
        assert!(rows[0]["score"].is_null());
        assert!(rows[0]["duration_ms"].is_null());
    }
}
