//! Marsairforce's Basecamp — Ontario curriculum practice, K–12.
//!
//! One Rust binary: axum API + SQLite working store, SvelteKit SPA
//! served by nginx in Docker (vite dev proxy locally). Modules:
//! `auth` (Janus OIDC / student PIN / demo), `engine` (activity
//! generation, grading, coin/mastery/streak rules), `seed`
//! (seed CSV + user overlay lifecycle). This file is routes and
//! handlers; business rules that can be pure live in `engine` so
//! they are unit-tested without a database.

mod auth;
mod engine;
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
    routing::{get, post, put},
};
use engine::Skill;
use serde::Deserialize;
use sqlx::SqlitePool;
use std::collections::HashMap;

#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
    auth: AuthState,
    secret: String,
}

type ApiResult = Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)>;

fn err(status: StatusCode, msg: &str) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(serde_json::json!({ "error": msg })))
}
fn db_err(e: sqlx::Error) -> (StatusCode, Json<serde_json::Value>) {
    err(StatusCode::INTERNAL_SERVER_ERROR, &format!("database error: {e}"))
}

fn hash_pin(pin: &str) -> anyhow::Result<String> {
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

async fn load_skills(pool: &SqlitePool) -> Result<Vec<Skill>, sqlx::Error> {
    let rows: Vec<(String, String, String, String, i64, String, String, String, String)> =
        sqlx::query_as(
            "SELECT slug, name, subject, strand, grade, expectation, template, \
             params_json, prereqs FROM skills WHERE deleted = 0 ORDER BY subject, grade, slug",
        ).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|r| Skill {
        slug: r.0, name: r.1, subject: r.2, strand: r.3, grade: r.4,
        expectation: r.5, template: r.6,
        params: serde_json::from_str(&r.7).unwrap_or_default(),
        prereqs: r.8.split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect(),
    }).collect())
}

async fn load_words(pool: &SqlitePool) -> Vec<(String, i64, String, String)> {
    sqlx::query_as("SELECT word, level, kind, hint FROM words WHERE deleted = 0")
        .fetch_all(pool).await.unwrap_or_default()
}

fn skill_json(s: &Skill, for_student: bool) -> serde_json::Value {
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

async fn balance(pool: &SqlitePool, student_id: i64) -> i64 {
    sqlx::query_scalar("SELECT COALESCE(SUM(delta), 0) FROM ledger WHERE student_id = ?")
        .bind(student_id).fetch_one(pool).await.unwrap_or(0)
}

async fn mastery_map(pool: &SqlitePool, student_id: i64) -> HashMap<String, String> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT skill, state FROM mastery WHERE student_id = ?",
    ).bind(student_id).fetch_all(pool).await.unwrap_or_default();
    rows.into_iter().collect()
}

async fn streak_of(pool: &SqlitePool, student_id: i64) -> i64 {
    let days: Vec<String> = sqlx::query_scalar(
        "SELECT day FROM plan_days WHERE student_id = ? AND completed = 1",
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
    // Remembered device: only the remembered profile is offered.
    // Standalone/demo mode also offers the seeded demo student.
    let remembered = auth::cookie_value(&headers, auth::REMEMBER_COOKIE)
        .and_then(|v| v.parse::<i64>().ok());
    let rows: Vec<(i64, String, String)> = if let Some(id) = remembered {
        sqlx::query_as("SELECT id, display_name, avatar FROM profiles \
                        WHERE id = ? AND kind = 'student' AND enabled = 1 AND pin_hash IS NOT NULL")
            .bind(id).fetch_all(&st.pool).await.unwrap_or_default()
    } else if !st.auth.is_janus() {
        sqlx::query_as("SELECT id, display_name, avatar FROM profiles \
                        WHERE kind = 'student' AND enabled = 1 AND pin_hash IS NOT NULL ORDER BY id")
            .fetch_all(&st.pool).await.unwrap_or_default()
    } else {
        vec![]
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

async fn login_pin(State(st): State<AppState>, Json(req): Json<PinLogin>) -> Response {
    if !st.auth.pin_rate_ok(req.profile_id) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many tries; wait a minute").into_response();
    }
    let row: Option<(String, Option<String>, i64, i64, i64)> = sqlx::query_as(
        "SELECT janus_sub, pin_hash, pin_failures, pin_locked_until, enabled \
         FROM profiles WHERE id = ? AND kind = 'student'",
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
        let _ = sqlx::query("UPDATE profiles SET pin_failures = ?, pin_locked_until = ? WHERE id = ?")
            .bind(if lock > 0 { 0 } else { failures }).bind(lock).bind(req.profile_id)
            .execute(&st.pool).await;
        return err(StatusCode::UNAUTHORIZED, "wrong PIN").into_response();
    }
    // Janus mode revocation check: if we have a local record of this
    // user's Janus roles, the student grant must still be there.
    // (Live server-to-server revalidation against Janus is not yet
    // wired — see PATTERNS.md; back-channel logout kills sessions.)
    if st.auth.is_janus() {
        let roles_json: Option<String> = sqlx::query_scalar(
            "SELECT roles_json FROM app_users WHERE sub = ?",
        ).bind(&sub).fetch_optional(&st.pool).await.ok().flatten();
        if let Some(rj) = roles_json {
            let roles: Vec<String> = serde_json::from_str(&rj).unwrap_or_default();
            if !roles.iter().any(|r| r == auth::ROLE_STUDENT) {
                return err(StatusCode::FORBIDDEN,
                    "student access has not been granted in Janus").into_response();
            }
        }
    }
    let _ = sqlx::query("UPDATE profiles SET pin_failures = 0, pin_locked_until = 0 WHERE id = ?")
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
                auth::remember_cookie(&st.auth, req.profile_id).parse().unwrap());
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
        _ => return err(StatusCode::BAD_REQUEST, "unknown demo role").into_response(),
    };
    let profile_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM profiles WHERE janus_sub = ?",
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
    // Today's plan: one frontier set per subject + a due review.
    let mut plan: Vec<serde_json::Value> = Vec::new();
    for subject in ["mathematics", "language"] {
        if let Some(s) = frontier.iter().find(|s| s.subject == subject) {
            plan.push(serde_json::json!({
                "skill": skill_json(s, true), "why": "next on your path",
                "state": state_of(s),
            }));
        }
    }
    let due: Vec<String> = sqlx::query_scalar(
        "SELECT skill FROM mastery WHERE student_id = ? AND state = 'solid' \
         AND review_due > 0 AND review_due <= ? LIMIT 1",
    ).bind(student_id).bind(auth::now()).fetch_all(&st.pool).await.unwrap_or_default();
    for slug in due {
        if let Some(s) = skills.iter().find(|s| s.slug == slug) {
            plan.push(serde_json::json!({
                "skill": skill_json(s, true), "why": "review to keep it solid",
                "state": "review",
            }));
        }
    }
    let recs: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, skill, note FROM recommendations \
         WHERE student_id = ? AND done = 0 ORDER BY created_at DESC",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let recommended: Vec<serde_json::Value> = recs.iter().filter_map(|(id, slug, note)| {
        skills.iter().find(|s| &s.slug == slug).map(|s| serde_json::json!({
            "id": id, "skill": skill_json(s, true), "note": note,
        }))
    }).collect();
    let badges: Vec<String> = sqlx::query_scalar(
        "SELECT skill FROM badges WHERE student_id = ? ORDER BY awarded_at",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let goals: (i64, i64, i64) = sqlx::query_as(
        "SELECT minutes_math, minutes_language, days_per_week FROM goals WHERE student_id = ?",
    ).bind(student_id).fetch_optional(&st.pool).await.ok().flatten()
        .unwrap_or((15, 15, 5));
    let credit: Vec<(String, f64)> = sqlx::query_as(
        "SELECT subject, COALESCE(SUM(credit_minutes), 0) FROM sets_completed \
         WHERE student_id = ? AND day = ? GROUP BY subject",
    ).bind(student_id).bind(auth::today()).fetch_all(&st.pool).await.unwrap_or_default();
    let credit_of = |subject: &str| credit.iter()
        .find(|(s, _)| s == subject).map(|(_, v)| *v).unwrap_or(0.0);
    let plan_done: i64 = sqlx::query_scalar(
        "SELECT completed FROM plan_days WHERE student_id = ? AND day = ?",
    ).bind(student_id).bind(auth::today()).fetch_optional(&st.pool).await
        .ok().flatten().unwrap_or(0);
    Ok(Json(serde_json::json!({
        "plan": plan,
        "recommended": recommended,
        "pick_anything": skills.iter().map(|s| {
            let mut v = skill_json(s, true);
            v["state"] = serde_json::json!(state_of(s));
            v
        }).collect::<Vec<_>>(),
        "badges": badges.iter().filter_map(|slug|
            skills.iter().find(|s| &s.slug == slug)
                .map(|s| serde_json::json!({"slug": slug, "name": s.name})))
            .collect::<Vec<_>>(),
        "balance": balance(&st.pool, student_id).await,
        "streak": streak_of(&st.pool, student_id).await,
        "goals": {
            "minutes_math": goals.0, "minutes_language": goals.1,
            "days_per_week": goals.2,
            "credit_math": credit_of("mathematics"),
            "credit_language": credit_of("language"),
            "plan_done_today": plan_done == 1,
        },
    })))
}

#[derive(Deserialize)]
struct CompleteSet {
    skill: String,
    results: Vec<ItemResult>,
}
#[derive(Deserialize)]
struct ItemResult {
    first_try_correct: bool,
    final_correct: bool,
    hints: i64,
    ms: i64,
    misconception: String,
}

async fn set_complete(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<CompleteSet>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let skill = skills.iter().find(|s| s.slug == body.skill)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let items = body.results.len().max(1);
    let first_correct = body.results.iter().filter(|r| r.first_try_correct).count();
    let accuracy = first_correct as f64 / items as f64;
    let avg_ms = (body.results.iter().map(|r| r.ms.clamp(0, 120_000)).sum::<i64>()
        / items as i64).max(1);
    let t = auth::now();
    for r in &body.results {
        let _ = sqlx::query(
            "INSERT INTO attempts (student_id, skill, template, first_try_correct, \
             final_correct, hints, ms, misconception, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        ).bind(student_id).bind(&skill.slug).bind(&skill.template)
        .bind(r.first_try_correct as i64).bind(r.final_correct as i64)
        .bind(r.hints).bind(r.ms.clamp(0, 120_000)).bind(&r.misconception).bind(t)
        .execute(&st.pool).await;
    }
    let prev: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT state, attempts, first_correct FROM mastery WHERE student_id = ? AND skill = ?",
    ).bind(student_id).bind(&skill.slug).fetch_optional(&st.pool).await.ok().flatten();
    let (prev_state, prev_attempts, prev_first) = prev
        .unwrap_or_else(|| ("unseen".into(), 0, 0));
    let total_attempts = prev_attempts + items as i64;
    let new_state = engine::mastery_state(&prev_state, accuracy, total_attempts);
    let already_solid = prev_state == "solid";
    let review_due = if new_state == "solid" { t + 7 * 86400 } else { 0 };
    sqlx::query(
        "INSERT INTO mastery (student_id, skill, state, attempts, first_correct, \
         best_accuracy, last_at, solid_at, review_due) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(student_id, skill) DO UPDATE SET state = excluded.state, \
         attempts = excluded.attempts, first_correct = excluded.first_correct, \
         best_accuracy = MAX(best_accuracy, excluded.best_accuracy), \
         last_at = excluded.last_at, \
         solid_at = CASE WHEN excluded.state = 'solid' AND solid_at = 0 \
                    THEN excluded.solid_at ELSE solid_at END, \
         review_due = excluded.review_due",
    ).bind(student_id).bind(&skill.slug).bind(new_state).bind(total_attempts)
    .bind(prev_first + first_correct as i64).bind(accuracy).bind(t)
    .bind(if new_state == "solid" { t } else { 0 }).bind(review_due)
    .execute(&st.pool).await.map_err(db_err)?;

    // Coins: pool paid against best result; only improvement pays.
    let best: (f64, i64, i64, i64) = sqlx::query_as(
        "SELECT best_accuracy, best_avg_ms, coins_paid, speed_bonus_paid \
         FROM module_best WHERE student_id = ? AND skill = ?",
    ).bind(student_id).bind(&skill.slug).fetch_optional(&st.pool).await
        .ok().flatten().unwrap_or((0.0, 0, 0, 0));
    let (coin_delta, speed_bonus) = engine::coin_delta(
        accuracy, avg_ms, best.0, best.1, best.2, best.3, already_solid);
    sqlx::query(
        "INSERT INTO module_best (student_id, skill, best_accuracy, best_avg_ms, \
         coins_paid, speed_bonus_paid) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(student_id, skill) DO UPDATE SET \
         best_accuracy = MAX(best_accuracy, excluded.best_accuracy), \
         best_avg_ms = CASE WHEN excluded.best_avg_ms > 0 AND \
             (best_avg_ms = 0 OR excluded.best_avg_ms < best_avg_ms) \
             THEN excluded.best_avg_ms ELSE best_avg_ms END, \
         coins_paid = coins_paid + ?, speed_bonus_paid = speed_bonus_paid + ?",
    ).bind(student_id).bind(&skill.slug).bind(accuracy).bind(avg_ms)
    .bind(coin_delta - speed_bonus).bind(speed_bonus)
    .bind(coin_delta - speed_bonus).bind(speed_bonus)
    .execute(&st.pool).await.map_err(db_err)?;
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
            "INSERT OR IGNORE INTO badges (student_id, skill, awarded_at) VALUES (?, ?, ?)",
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
            "SELECT COALESCE(SUM(credit_minutes), 0) FROM sets_completed \
             WHERE student_id = ? AND day = ? AND subject = ?",
        ).bind(student_id).bind(auth::today()).bind(&skill.subject)
        .fetch_one(&st.pool).await.unwrap_or(0.0);
        credit = credit.min((5.0 - used).max(0.0));
    }
    sqlx::query(
        "INSERT INTO sets_completed (student_id, skill, subject, items, accuracy, \
         avg_ms, coins, credit_minutes, created_at, day) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    ).bind(student_id).bind(&skill.slug).bind(&skill.subject).bind(items as i64)
    .bind(accuracy).bind(avg_ms).bind(coin_delta).bind(credit).bind(t).bind(auth::today())
    .execute(&st.pool).await.map_err(db_err)?;
    let _ = sqlx::query(
        "UPDATE recommendations SET done = 1 WHERE student_id = ? AND skill = ? AND done = 0",
    ).bind(student_id).bind(&skill.slug).execute(&st.pool).await;

    // Daily plan completion: credit targets met in both subjects.
    let goals: (i64, i64) = sqlx::query_as(
        "SELECT minutes_math, minutes_language FROM goals WHERE student_id = ?",
    ).bind(student_id).fetch_optional(&st.pool).await.ok().flatten().unwrap_or((15, 15));
    let credit_rows: Vec<(String, f64)> = sqlx::query_as(
        "SELECT subject, COALESCE(SUM(credit_minutes), 0) FROM sets_completed \
         WHERE student_id = ? AND day = ? GROUP BY subject",
    ).bind(student_id).bind(auth::today()).fetch_all(&st.pool).await.unwrap_or_default();
    let credit_of = |subject: &str| credit_rows.iter()
        .find(|(s, _)| s == subject).map(|(_, v)| *v).unwrap_or(0.0);
    let plan_met = credit_of("mathematics") >= goals.0 as f64
        && credit_of("language") >= goals.1 as f64;
    let mut plan_just_done = false;
    if plan_met {
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO plan_days (student_id, day, completed) VALUES (?, ?, 1)",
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
            "INSERT INTO ledger (student_id, delta, reason, ref, created_at) VALUES (?, ?, ?, ?, ?)",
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
    Ok(Json(serde_json::json!({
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
    })))
}

async fn student_store(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let rewards: Vec<(i64, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, name, price, stock, cooldown_days FROM rewards \
         WHERE student_id = ? AND active = 1 ORDER BY price",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let ledger: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT delta, reason, created_at FROM ledger \
         WHERE student_id = ? ORDER BY id DESC LIMIT 30",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let redemptions: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT id, name, price, status FROM redemptions \
         WHERE student_id = ? ORDER BY id DESC LIMIT 20",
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
         WHERE id = ? AND student_id = ? AND active = 1",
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
            "SELECT MAX(created_at) FROM redemptions WHERE reward_id = ? AND status != 'refunded'",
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
        "INSERT INTO ledger (student_id, delta, reason, ref, created_at) VALUES (?, ?, ?, ?, ?)",
    ).bind(student_id).bind(-price).bind(format!("Store: {name}"))
    .bind(body.reward_id.to_string()).bind(t).execute(&st.pool).await.map_err(db_err)?;
    sqlx::query(
        "INSERT INTO redemptions (reward_id, student_id, name, price, status, created_at) \
         VALUES (?, ?, ?, ?, 'pending', ?)",
    ).bind(body.reward_id).bind(student_id).bind(&name).bind(price).bind(t)
    .execute(&st.pool).await.map_err(db_err)?;
    // Notify linked parents: time to pay up.
    let parents: Vec<String> = sqlx::query_scalar(
        "SELECT parent_sub FROM parent_links WHERE student_id = ?",
    ).bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    for parent in parents {
        let _ = sqlx::query(
            "INSERT INTO notifications (sub, text, created_at) VALUES (?, ?, ?)",
        ).bind(parent)
        .bind(format!("{} redeemed “{name}” for {price} capers — time to pay up!", user.display_name))
        .bind(t).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({
        "ok": true, "balance": balance(&st.pool, student_id).await,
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
         JOIN {table} l ON l.student_id = p.id WHERE l.{col} = ? ORDER BY p.display_name"
    )).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default()
}

async fn check_linked(st: &AppState, user: &CurrentUser, student_id: i64,
    table: &str, col: &str) -> Result<(), (StatusCode, Json<serde_json::Value>)>
{
    if user.has(auth::ROLE_SITE) {
        return Ok(());
    }
    let n: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM {table} WHERE {col} = ? AND student_id = ?"
    )).bind(&user.sub).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
    if n == 0 {
        return Err(err(StatusCode::FORBIDDEN, "that student is not linked to you"));
    }
    Ok(())
}

async fn analytics(st: &AppState, student_id: i64) -> serde_json::Value {
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    let mastery = mastery_map(&st.pool, student_id).await;
    let attempts: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT skill, COUNT(*), SUM(first_try_correct), AVG(ms) FROM attempts \
         WHERE student_id = ? GROUP BY skill",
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
        "SELECT COUNT(*) FROM sets_completed WHERE student_id = ?",
    ).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
    let minutes: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(credit_minutes), 0) FROM sets_completed WHERE student_id = ?",
    ).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0.0);
    serde_json::json!({
        "skills": rows,
        "balance": balance(&st.pool, student_id).await,
        "streak": streak_of(&st.pool, student_id).await,
        "sets_completed": sets,
        "credit_minutes_total": minutes,
        "solid_count": mastery.values().filter(|m| *m == "solid").count(),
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
         WHERE l.parent_sub = ? AND r.status = 'pending' ORDER BY r.id",
    ).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "children": out,
        "pending_redemptions": pending.iter().map(|r| serde_json::json!({
            "id": r.0, "student_id": r.1, "name": r.2, "price": r.3,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct GoalsReq {
    student_id: i64,
    minutes_math: i64,
    minutes_language: i64,
    days_per_week: i64,
}

async fn parent_goals(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<GoalsReq>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    sqlx::query(
        "INSERT INTO goals (student_id, minutes_math, minutes_language, days_per_week) \
         VALUES (?, ?, ?, ?) ON CONFLICT(student_id) DO UPDATE SET \
         minutes_math = excluded.minutes_math, \
         minutes_language = excluded.minutes_language, \
         days_per_week = excluded.days_per_week",
    ).bind(body.student_id).bind(body.minutes_math.clamp(0, 120))
    .bind(body.minutes_language.clamp(0, 120)).bind(body.days_per_week.clamp(1, 7))
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RecommendReq {
    student_id: i64,
    skill: String,
    note: Option<String>,
}

async fn recommend(st: &AppState, user: &CurrentUser, body: &RecommendReq,
    table: &str, col: &str) -> ApiResult
{
    check_linked(st, user, body.student_id, table, col).await?;
    sqlx::query(
        "INSERT INTO recommendations (student_id, skill, by_sub, note, created_at) \
         VALUES (?, ?, ?, ?, ?)",
    ).bind(body.student_id).bind(&body.skill).bind(&user.sub)
    .bind(body.note.clone().unwrap_or_default()).bind(auth::now())
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn parent_recommend(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RecommendReq>) -> ApiResult
{
    recommend(&st, &user, &body, "parent_links", "parent_sub").await
}
async fn teacher_assign(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<RecommendReq>) -> ApiResult
{
    recommend(&st, &user, &body, "teacher_links", "teacher_sub").await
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
         WHERE student_id = ? ORDER BY price",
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
    sqlx::query(
        "INSERT INTO rewards (parent_sub, student_id, name, price, stock, cooldown_days, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    ).bind(&user.sub).bind(body.student_id).bind(&body.name)
    .bind(body.price.max(1)).bind(body.stock.unwrap_or(-1))
    .bind(body.cooldown_days.unwrap_or(0)).bind(auth::now())
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn parent_reward_update(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>, Json(body): Json<RewardReq>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    sqlx::query(
        "UPDATE rewards SET name = ?, price = ?, stock = ?, cooldown_days = ? \
         WHERE id = ? AND student_id = ?",
    ).bind(&body.name).bind(body.price.max(1)).bind(body.stock.unwrap_or(-1))
    .bind(body.cooldown_days.unwrap_or(0)).bind(id).bind(body.student_id)
    .execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn parent_reward_delete(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>) -> ApiResult
{
    let student_id: Option<i64> = sqlx::query_scalar(
        "SELECT student_id FROM rewards WHERE id = ?",
    ).bind(id).fetch_optional(&st.pool).await.ok().flatten();
    let student_id = student_id.ok_or_else(|| err(StatusCode::NOT_FOUND, "reward not found"))?;
    check_linked(&st, &user, student_id, "parent_links", "parent_sub").await?;
    sqlx::query("UPDATE rewards SET active = 0 WHERE id = ?")
        .bind(id).execute(&st.pool).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct DecideReq { action: String } // fulfil|refund

async fn parent_redemption_decide(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Path(id): Path<i64>, Json(body): Json<DecideReq>) -> ApiResult
{
    let row: Option<(i64, i64, String, i64, String)> = sqlx::query_as(
        "SELECT reward_id, student_id, name, price, status FROM redemptions WHERE id = ?",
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
            sqlx::query("UPDATE redemptions SET status = 'fulfilled', decided_at = ? WHERE id = ?")
                .bind(t).bind(id).execute(&st.pool).await.map_err(db_err)?;
            let _ = sqlx::query(
                "UPDATE rewards SET stock = stock - 1 WHERE id = ? AND stock > 0",
            ).bind(reward_id).execute(&st.pool).await;
        }
        "refund" => {
            sqlx::query("UPDATE redemptions SET status = 'refunded', decided_at = ? WHERE id = ?")
                .bind(t).bind(id).execute(&st.pool).await.map_err(db_err)?;
            sqlx::query(
                "INSERT INTO ledger (student_id, delta, reason, ref, created_at) \
                 VALUES (?, ?, ?, ?, ?)",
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

async fn create_student(st: &AppState, user: &CurrentUser, body: &CreateStudent,
    table: &str, col: &str) -> ApiResult
{
    if body.pin.len() < 4 || !body.pin.chars().all(|c| c.is_ascii_digit()) {
        return Err(err(StatusCode::BAD_REQUEST, "PIN must be at least 4 digits"));
    }
    // In Janus mode the student must already exist in Janus (grant
    // the student role there, then link by sub). Provisioning a
    // Janus user from here is not wired yet — see PATTERNS.md.
    let sub = body.janus_sub.clone().filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("local-student-{}", &auth::random_token()[..12]));
    let pin_hash = hash_pin(&body.pin)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")))?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO profiles (janus_sub, display_name, avatar, kind, pin_hash, created_at) \
         VALUES (?, ?, ?, 'student', ?, ?) RETURNING id",
    ).bind(&sub).bind(&body.display_name)
    .bind(body.avatar.clone().unwrap_or_else(|| "🏕️".into()))
    .bind(pin_hash).bind(auth::now())
    .fetch_one(&st.pool).await.map_err(db_err)?;
    sqlx::query(&format!(
        "INSERT OR IGNORE INTO {table} ({col}, student_id) VALUES (?, ?)"
    )).bind(&user.sub).bind(id).execute(&st.pool).await.map_err(db_err)?;
    let _ = sqlx::query(
        "INSERT OR IGNORE INTO goals (student_id) VALUES (?)",
    ).bind(id).execute(&st.pool).await;
    Ok(Json(serde_json::json!({ "ok": true, "id": id, "janus_sub": sub })))
}

async fn parent_create_student(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<CreateStudent>) -> ApiResult
{
    create_student(&st, &user, &body, "parent_links", "parent_sub").await
}
async fn teacher_create_student(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<CreateStudent>) -> ApiResult
{
    create_student(&st, &user, &body, "teacher_links", "teacher_sub").await
}

#[derive(Deserialize)]
struct ResetPin { student_id: i64, pin: String }

async fn parent_reset_pin(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<ResetPin>) -> ApiResult
{
    check_linked(&st, &user, body.student_id, "parent_links", "parent_sub").await?;
    if body.pin.len() < 4 || !body.pin.chars().all(|c| c.is_ascii_digit()) {
        return Err(err(StatusCode::BAD_REQUEST, "PIN must be at least 4 digits"));
    }
    let pin_hash = hash_pin(&body.pin)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e}")))?;
    sqlx::query(
        "UPDATE profiles SET pin_hash = ?, pin_failures = 0, pin_locked_until = 0 WHERE id = ?",
    ).bind(pin_hash).bind(body.student_id).execute(&st.pool).await.map_err(db_err)?;
    // Kill live PIN sessions for that student.
    let _ = sqlx::query("DELETE FROM sessions WHERE profile_id = ? AND auth_method = 'pin'")
        .bind(body.student_id).execute(&st.pool).await;
    Ok(Json(serde_json::json!({ "ok": true })))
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
    Ok(Json(serde_json::json!({ "students": out })))
}

async fn notifications(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT id, text, created_at, read_at FROM notifications \
         WHERE sub = ? ORDER BY id DESC LIMIT 30",
    ).bind(&user.sub).fetch_all(&st.pool).await.unwrap_or_default();
    Ok(Json(serde_json::json!({
        "notifications": rows.iter().map(|r| serde_json::json!({
            "id": r.0, "text": r.1, "created_at": r.2, "read": r.3 > 0,
        })).collect::<Vec<_>>(),
        "unread": rows.iter().filter(|r| r.3 == 0).count(),
    })))
}

async fn notifications_read(State(st): State<AppState>, Extension(user): Extension<CurrentUser>) -> ApiResult {
    sqlx::query("UPDATE notifications SET read_at = ? WHERE sub = ? AND read_at = 0")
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

// ---------- content admin / site admin (minimal screens) ----------

#[derive(Deserialize)]
struct SkillEdit {
    name: String,
    template: String,
    params_json: String,
}

async fn content_skill_update(State(st): State<AppState>, Path(slug): Path<String>,
    Json(body): Json<SkillEdit>) -> ApiResult
{
    // Validate params JSON before storing it.
    let _: serde_json::Value = serde_json::from_str(&body.params_json)
        .map_err(|_| err(StatusCode::BAD_REQUEST, "params_json is not valid JSON"))?;
    let n = sqlx::query(
        "UPDATE skills SET name = ?, template = ?, params_json = ?, source = 'user' \
         WHERE slug = ?",
    ).bind(&body.name).bind(&body.template).bind(&body.params_json).bind(&slug)
    .execute(&st.pool).await.map_err(db_err)?;
    if n.rows_affected() == 0 {
        return Err(err(StatusCode::NOT_FOUND, "no such skill"));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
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
    sqlx::query(
        "INSERT INTO words (word, level, kind, hint, source, deleted) VALUES (?, ?, ?, ?, 'user', 0) \
         ON CONFLICT(word) DO UPDATE SET level = excluded.level, kind = excluded.kind, \
         hint = excluded.hint, source = 'user', deleted = 0",
    ).bind(body.word.trim().to_lowercase()).bind(body.level.clamp(1, 9))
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

async fn admin_profiles(State(st): State<AppState>) -> ApiResult {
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

async fn admin_profile_toggle(State(st): State<AppState>, Path(id): Path<i64>,
    Json(body): Json<ToggleProfile>) -> ApiResult
{
    sqlx::query("UPDATE profiles SET enabled = ? WHERE id = ?")
        .bind(body.enabled as i64).bind(id).execute(&st.pool).await.map_err(db_err)?;
    if !body.enabled {
        let _ = sqlx::query("DELETE FROM sessions WHERE profile_id = ?")
            .bind(id).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------- startup ----------

async fn seed_demo(pool: &SqlitePool) -> anyhow::Result<()> {
    let existing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM profiles WHERE janus_sub LIKE 'demo-%'",
    ).fetch_one(pool).await?;
    if existing > 0 {
        return Ok(());
    }
    let t = auth::now();
    let pin_hash = hash_pin("1234")?;
    let student_id: i64 = sqlx::query_scalar(
        "INSERT INTO profiles (janus_sub, display_name, avatar, kind, pin_hash, created_at) \
         VALUES ('demo-student', 'Demo Student', '🦊', 'student', ?, ?) RETURNING id",
    ).bind(pin_hash).bind(t).fetch_one(pool).await?;
    for (sub, name, kind) in [
        ("demo-parent", "Demo Parent", "parent"),
        ("demo-teacher", "Demo Teacher", "teacher"),
        ("demo-content", "Demo Content Admin", "content_admin"),
        ("demo-site", "Demo Site Admin", "site_admin"),
    ] {
        sqlx::query(
            "INSERT INTO profiles (janus_sub, display_name, kind, created_at) VALUES (?, ?, ?, ?)",
        ).bind(sub).bind(name).bind(kind).bind(t).execute(pool).await?;
    }
    sqlx::query("INSERT INTO parent_links (parent_sub, student_id) VALUES ('demo-parent', ?)")
        .bind(student_id).execute(pool).await?;
    sqlx::query(
        "INSERT INTO teacher_links (teacher_sub, student_id, class_name) \
         VALUES ('demo-teacher', ?, 'Demo Class')",
    ).bind(student_id).execute(pool).await?;
    sqlx::query("INSERT OR IGNORE INTO goals (student_id) VALUES (?)")
        .bind(student_id).execute(pool).await?;
    for (name, price, cooldown) in [
        ("Pick Friday's movie", 100, 7),
        ("Extra 30 minutes of screen time", 60, 0),
        ("Choose what's for dinner", 80, 0),
        ("Trip to the park", 150, 0),
    ] {
        sqlx::query(
            "INSERT INTO rewards (parent_sub, student_id, name, price, cooldown_days, created_at) \
             VALUES ('demo-parent', ?, ?, ?, ?, ?)",
        ).bind(student_id).bind(name).bind(price).bind(cooldown).bind(t)
        .execute(pool).await?;
    }
    sqlx::query(
        "INSERT INTO recommendations (student_id, skill, by_sub, note, created_at) \
         VALUES (?, 'number-bonds-20', 'demo-parent', 'Warm up with these!', ?)",
    ).bind(student_id).bind(t).execute(pool).await?;
    println!("seed: demo accounts created (student PIN 1234; parent/teacher/admin demo logins)");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "sqlite://basecamp.db?mode=rwc".into());
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&database_url).await?;
    sqlx::migrate!("./migrations/sqlite").run(&pool).await?;
    seed::seed_if_empty(&pool).await?;

    let config = AuthConfig::from_env()?;
    let janus = config.mode == auth::AuthMode::Janus;
    if !janus {
        seed_demo(&pool).await?;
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
                        "INSERT OR IGNORE INTO settings (key, value) VALUES ('item_secret', ?)",
                    ).bind(&s).execute(&pool).await;
                    s
                }
            }
        }
    };
    let auth_state = AuthState::new(pool.clone(), config);
    let state = AppState { pool, auth: auth_state.clone(), secret };

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/kiosk/skills", get(kiosk_skills))
        .route("/api/kiosk/start", post(kiosk_start))
        .route("/api/answer", post(answer))
        .route("/api/profiles/picker", get(picker))
        .route("/api/login/pin", post(login_pin))
        .route("/api/login/demo", post(login_demo))
        .route("/api/skills", get(skills_list))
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
        .route("/api/parent/children", get(parent_children))
        .route("/api/parent/goals", post(parent_goals))
        .route("/api/parent/recommend", post(parent_recommend))
        .route("/api/parent/rewards", get(parent_rewards_list).post(parent_reward_create))
        .route("/api/parent/rewards/{id}", put(parent_reward_update).delete(parent_reward_delete))
        .route("/api/parent/redemptions/{id}/decide", post(parent_redemption_decide))
        .route("/api/parent/students", post(parent_create_student))
        .route("/api/parent/reset-pin", post(parent_reset_pin))
        .route("/api/teacher/roster", get(teacher_roster))
        .route("/api/teacher/assign", post(teacher_assign))
        .route("/api/teacher/students", post(teacher_create_student))
        .route("/api/content/skills/{slug}", put(content_skill_update))
        .route("/api/content/words", get(content_words).post(content_word_add))
        .route("/api/content/reload", post(content_reload))
        .route("/api/content/export", get(content_export))
        .route("/api/admin/profiles", get(admin_profiles))
        .route("/api/admin/profiles/{id}", post(admin_profile_toggle))
        .with_state(state)
        .merge(auth::auth_routes().with_state(auth_state.clone()))
        .layer(middleware::from_fn_with_state(auth_state, auth::auth_middleware));

    let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("basecamp listening on {bind} (mode: {})",
        if janus { "janus" } else { "standalone/demo" });
    axum::serve(listener, app).await?;
    Ok(())
}
