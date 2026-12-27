//! Backpack hiking: "just work at something for half an hour."
//!
//! The child packs a backpack with sets (assigned / plan /
//! frontier defaults, parent-configured subjects + time goal),
//! enters the path, and gets mixed questions from the packed
//! skills in any order. Progress is weighted frontier minutes
//! earned by answering — idle clock time earns nothing, so
//! there is nothing to clock-watch or sit-and-succeed at.
//!
//! Each skill has a jar: a set of 10, partially filled. Answer
//! 7 of 10 in the backpack, stop, and the jar persists —
//! "7 out of 10, 3 to go!" — low-hanging fruit on the student
//! home. Filling a jar runs the exact normal set-completion
//! semantics (mastery, improvement-only coins, credit, ledger),
//! because a normal set IS a jar of 10 filled in one sitting.

use crate::auth::{self, CurrentUser};
use crate::{complete_set_inner, db_err, engine, err, load_skills, load_words,
            skill_json, ApiResult, AppState, CompleteSet, ItemResult};
use axum::{extract::{Extension, State}, http::StatusCode, Json};
use serde::Deserialize;

pub const JAR_TARGET: i64 = 10;

/// Weighted minutes for one answered item. Frontier work counts
/// fully (planning unit 1.5 min/item, same as set credit);
/// solid repeats count 30%. Idle time is never an input.
pub fn weighted_item_minutes(already_solid: bool) -> f64 {
    engine::credit_minutes(1, already_solid)
}

/// Deterministic-ish pick from the pack: rotate by a seed so
/// questions mix across skills instead of draining one jar.
pub fn pick_skill<'a>(pack: &'a [String], seed: u64, avoid: Option<&str>) -> Option<&'a String> {
    if pack.is_empty() { return None; }
    let mut idx = (seed % pack.len() as u64) as usize;
    if pack.len() > 1 && avoid == Some(pack[idx].as_str()) {
        idx = (idx + 1) % pack.len();
    }
    Some(&pack[idx])
}

fn seed_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

async fn config(st: &AppState, student_id: i64) -> (i64, Vec<String>) {
    let minutes: i64 = sqlx::query_scalar(
        "SELECT backpack_minutes FROM goals WHERE student_id = $1")
        .bind(student_id).fetch_optional(&st.pool).await.ok().flatten()
        .unwrap_or(30);
    let subjects: Vec<String> = sqlx::query_scalar(
        "SELECT subject FROM goal_subjects WHERE student_id = $1 AND minutes > 0 ORDER BY subject")
        .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let subjects = if subjects.is_empty() {
        vec!["mathematics".into(), "language".into()]
    } else { subjects };
    (minutes, subjects)
}

#[derive(sqlx::FromRow)]
struct JarRow {
    id: i64, skill: String, subject: String, target_items: i64,
    answered: i64, results_json: String, source: String,
    recommendation_id: i64,
}

async fn open_jars(st: &AppState, student_id: i64) -> Vec<JarRow> {
    sqlx::query_as(
        "SELECT id, skill, subject, target_items, answered, results_json, source, \
         recommendation_id FROM set_jars \
         WHERE student_id = $1 AND status = 'open' ORDER BY answered DESC, updated_at DESC")
        .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default()
}

fn jar_json(j: &JarRow, name: &str) -> serde_json::Value {
    serde_json::json!({
        "id": j.id, "skill": j.skill, "name": name, "subject": j.subject,
        "answered": j.answered, "target": j.target_items,
        "to_go": (j.target_items - j.answered).max(0),
        "almost": j.target_items - j.answered <= 3 && j.answered > 0,
        "source": j.source,
    })
}

pub async fn jars_payload(st: &AppState, student_id: i64) -> serde_json::Value {
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    let jars: Vec<_> = open_jars(st, student_id).await.into_iter().filter(|j| j.answered > 0).collect();
    serde_json::json!(jars.iter().map(|j| {
        let name = skills.iter().find(|s| s.slug == j.skill)
            .map(|s| s.name.as_str()).unwrap_or(&j.skill);
        jar_json(j, name)
    }).collect::<Vec<_>>())
}

/// Student-home payload: parent config, open jars (low-hanging
/// fruit first), and default pack = assigned + plan + jars.
pub async fn home_payload(st: &AppState, student_id: i64,
    skills: &[engine::Skill], plan: &[serde_json::Value],
    recommended: &[serde_json::Value]) -> serde_json::Value
{
    let (minutes, subjects) = config(st, student_id).await;
    let jars: Vec<_> = open_jars(st, student_id).await.into_iter().filter(|j| j.answered > 0).collect();
    let name_of = |slug: &str| skills.iter().find(|s| s.slug == slug)
        .map(|s| s.name.clone()).unwrap_or_else(|| slug.to_string());
    let mut defaults: Vec<String> = Vec::new();
    let push = |slug: &str, defaults: &mut Vec<String>| {
        if !defaults.iter().any(|d| d == slug) { defaults.push(slug.to_string()); }
    };
    for j in &jars { push(&j.skill, &mut defaults); }
    for r in recommended {
        if let Some(s) = r["skill"]["slug"].as_str() { push(s, &mut defaults); }
    }
    for p in plan {
        if let Some(s) = p["skill"]["slug"].as_str() { push(s, &mut defaults); }
    }
    serde_json::json!({
        "enabled": minutes > 0,
        "goal_minutes": minutes,
        "subjects": subjects,
        "jars": jars.iter().map(|j| jar_json(j, &name_of(&j.skill))).collect::<Vec<_>>(),
        "default_pack": defaults,
    })
}

async fn ensure_jar(st: &AppState, student_id: i64, skill: &engine::Skill)
    -> Result<JarRow, (StatusCode, Json<serde_json::Value>)>
{
    if let Some(j) = open_jars(st, student_id).await.into_iter()
        .find(|j| j.skill == skill.slug) {
        return Ok(j);
    }
    // Carry assignment linkage into the jar when one is pending.
    let rec: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, source FROM recommendations \
         WHERE student_id = $1 AND skill = $2 AND done = 0 ORDER BY created_at ASC LIMIT 1")
        .bind(student_id).bind(&skill.slug)
        .fetch_optional(&st.pool).await.ok().flatten();
    let (rec_id, source) = rec.unwrap_or((0, "backpack".into()));
    let t = auth::now();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO set_jars (student_id, skill, subject, target_items, source, \
         recommendation_id, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $7) \
         RETURNING id")
        .bind(student_id).bind(&skill.slug).bind(&skill.subject)
        .bind(JAR_TARGET).bind(&source).bind(rec_id).bind(t)
        .fetch_one(&st.pool).await.map_err(db_err)?;
    Ok(JarRow { id, skill: skill.slug.clone(), subject: skill.subject.clone(),
        target_items: JAR_TARGET, answered: 0, results_json: "[]".into(),
        source, recommendation_id: rec_id })
}

async fn next_item(st: &AppState, student_id: i64, pack: &[String],
    avoid: Option<&str>) -> Result<serde_json::Value, (StatusCode, Json<serde_json::Value>)>
{
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let slug = pick_skill(pack, seed_now(), avoid)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "backpack is empty"))?.clone();
    let skill = skills.iter().find(|s| s.slug == slug)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let jar = ensure_jar(st, student_id, skill).await?;
    let words = load_words(&st.pool).await;
    let items = engine::generate(&st.secret, skill, 1, &words);
    Ok(serde_json::json!({
        "skill": skill_json(skill, true),
        "item": items.into_iter().next(),
        "jar": jar_json(&jar, &skill.name),
    }))
}

async fn jars_state(st: &AppState, student_id: i64, pack: &[String])
    -> serde_json::Value
{
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    open_jars(st, student_id).await.iter()
        .filter(|j| pack.contains(&j.skill))
        .map(|j| {
            let name = skills.iter().find(|s| s.slug == j.skill)
                .map(|s| s.name.as_str()).unwrap_or(&j.skill);
            jar_json(j, name)
        }).collect::<Vec<_>>().into()
}

#[derive(Deserialize)]
pub struct StartReq {
    skills: Vec<String>,
    minutes: Option<i64>,
}

pub async fn start(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<StartReq>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let (max_minutes, subjects) = config(&st, student_id).await;
    if max_minutes <= 0 {
        return Err(err(StatusCode::FORBIDDEN,
            "backpack hiking is turned off by a parent"));
    }
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let mut pack: Vec<String> = Vec::new();
    for slug in &body.skills {
        let skill = skills.iter().find(|s| &s.slug == slug)
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
        if !subjects.contains(&skill.subject) {
            return Err(err(StatusCode::FORBIDDEN,
                "that subject is not in the backpack plan"));
        }
        if !pack.contains(slug) { pack.push(slug.clone()); }
    }
    if pack.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "pack at least one set"));
    }
    if pack.len() > 12 {
        return Err(err(StatusCode::BAD_REQUEST, "backpack holds at most 12 sets"));
    }
    let goal = body.minutes.unwrap_or(max_minutes).clamp(5, max_minutes);
    // One active hike at a time; starting again resumes the pack.
    let _ = sqlx::query(
        "UPDATE backpack_sessions SET status = 'ended', ended_at = $1 \
         WHERE student_id = $2 AND status = 'active'")
        .bind(auth::now()).bind(student_id).execute(&st.pool).await;
    let session_id: i64 = sqlx::query_scalar(
        "INSERT INTO backpack_sessions (student_id, goal_minutes, pack_json, started_at) \
         VALUES ($1, $2, $3, $4) RETURNING id")
        .bind(student_id).bind(goal)
        .bind(serde_json::to_string(&pack).unwrap_or_else(|_| "[]".into()))
        .bind(auth::now())
        .fetch_one(&st.pool).await.map_err(db_err)?;
    for slug in &pack {
        if let Some(skill) = skills.iter().find(|s| &s.slug == slug) {
            ensure_jar(&st, student_id, skill).await?;
        }
    }
    let first = next_item(&st, student_id, &pack, None).await?;
    Ok(Json(serde_json::json!({
        "session_id": session_id, "goal_minutes": goal,
        "weighted_minutes": 0.0, "answered": 0, "pack": pack,
        "jars": jars_state(&st, student_id, &pack).await,
        "next": first,
    })))
}

#[derive(Deserialize)]
pub struct AnswerReq {
    session_id: i64,
    skill: String,
    result: ItemResultIn,
}
#[derive(Deserialize)]
pub struct ItemResultIn {
    first_try_correct: bool,
    final_correct: bool,
    #[serde(default)] hints: i64,
    #[serde(default)] ms: i64,
    #[serde(default)] misconception: String,
    #[serde(default)] wpm: f64,
    #[serde(default)] typing_accuracy: f64,
}

pub async fn answer(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<AnswerReq>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let session: Option<(i64, f64, i64, String)> = sqlx::query_as(
        "SELECT goal_minutes, CAST(weighted_minutes AS DOUBLE PRECISION), answered, pack_json \
         FROM backpack_sessions WHERE id = $1 AND student_id = $2 AND status = 'active'")
        .bind(body.session_id).bind(student_id)
        .fetch_optional(&st.pool).await.ok().flatten();
    let (goal, weighted, answered, pack_json) = session
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no active hike"))?;
    let pack: Vec<String> = serde_json::from_str(&pack_json).unwrap_or_default();
    if !pack.contains(&body.skill) {
        return Err(err(StatusCode::BAD_REQUEST, "that skill is not in the backpack"));
    }
    let skills = load_skills(&st.pool).await.map_err(db_err)?;
    let skill = skills.iter().find(|s| s.slug == body.skill)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill"))?;
    let mut jar = ensure_jar(&st, student_id, skill).await?;
    // Append this answer to the jar — partial progress persists
    // even if the hike ends right here.
    let mut results: Vec<serde_json::Value> =
        serde_json::from_str(&jar.results_json).unwrap_or_default();
    results.push(serde_json::json!({
        "first_try_correct": body.result.first_try_correct,
        "final_correct": body.result.final_correct,
        "hints": body.result.hints,
        "ms": body.result.ms.clamp(0, 120_000),
        "misconception": body.result.misconception,
        "wpm": body.result.wpm,
        "typing_accuracy": body.result.typing_accuracy,
    }));
    jar.answered += 1;
    let t = auth::now();
    sqlx::query(
        "UPDATE set_jars SET answered = $1, results_json = $2, updated_at = $3 WHERE id = $4")
        .bind(jar.answered)
        .bind(serde_json::to_string(&results).unwrap_or_else(|_| "[]".into()))
        .bind(t).bind(jar.id)
        .execute(&st.pool).await.map_err(db_err)?;

    // Weighted trail progress: answering earns, idling doesn't.
    let solid: bool = sqlx::query_scalar::<_, String>(
        "SELECT state FROM mastery WHERE student_id = $1 AND skill = $2")
        .bind(student_id).bind(&skill.slug)
        .fetch_optional(&st.pool).await.ok().flatten()
        .map(|s| s == "solid").unwrap_or(false);
    let weighted = weighted + weighted_item_minutes(solid);
    let answered = answered + 1;
    sqlx::query(
        "UPDATE backpack_sessions SET weighted_minutes = $1, answered = $2 WHERE id = $3")
        .bind(weighted).bind(answered).bind(body.session_id)
        .execute(&st.pool).await.map_err(db_err)?;

    // Jar full? Complete it with normal set semantics — coins
    // only here, improvement rules unchanged.
    let mut completed: Option<serde_json::Value> = None;
    if jar.answered >= jar.target_items {
        let item_results: Vec<ItemResult> = results.iter().map(|r| ItemResult {
            first_try_correct: r["first_try_correct"].as_bool().unwrap_or(false),
            final_correct: r["final_correct"].as_bool().unwrap_or(false),
            hints: r["hints"].as_i64().unwrap_or(0),
            ms: r["ms"].as_i64().unwrap_or(0),
            misconception: r["misconception"].as_str().unwrap_or("").to_string(),
            wpm: r["wpm"].as_f64().unwrap_or(0.0),
            typing_accuracy: r["typing_accuracy"].as_f64().unwrap_or(0.0),
        }).collect();
        let out = complete_set_inner(&st, student_id, CompleteSet {
            skill: skill.slug.clone(),
            results: item_results,
            source: Some(jar.source.clone()),
            recommendation_id: Some(jar.recommendation_id),
        }).await?;
        completed = Some(serde_json::json!({
            "skill": skill.slug, "name": skill.name,
            "accuracy": out["accuracy"], "coins_earned": out["coins_earned"],
            "new_badge": out["new_badge"], "balance": out["balance"],
            "plan_just_done": out["plan_just_done"],
        }));
    }

    let goal_reached = weighted >= goal as f64;
    let next = if goal_reached { None } else {
        Some(next_item(&st, student_id, &pack, Some(&body.skill)).await?)
    };
    if goal_reached {
        let _ = sqlx::query(
            "UPDATE backpack_sessions SET status = 'ended', ended_at = $1 WHERE id = $2")
            .bind(t).bind(body.session_id).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({
        "weighted_minutes": weighted, "goal_minutes": goal,
        "answered": answered, "goal_reached": goal_reached,
        "jar": jar_json(&jar, &skill.name),
        "jars": jars_state(&st, student_id, &pack).await,
        "completed_jar": completed,
        "next": next,
    })))
}

#[derive(Deserialize)]
pub struct EndReq { session_id: i64 }

/// End the hike any time. Jars keep their partial progress.
pub async fn end(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
    Json(body): Json<EndReq>) -> ApiResult
{
    let student_id = user.profile_id
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "no student profile"))?;
    let row: Option<(i64, f64, i64, String)> = sqlx::query_as(
        "SELECT goal_minutes, CAST(weighted_minutes AS DOUBLE PRECISION), answered, pack_json \
         FROM backpack_sessions WHERE id = $1 AND student_id = $2")
        .bind(body.session_id).bind(student_id)
        .fetch_optional(&st.pool).await.ok().flatten();
    let (goal, weighted, answered, pack_json) = row
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such hike"))?;
    let pack: Vec<String> = serde_json::from_str(&pack_json).unwrap_or_default();
    let _ = sqlx::query(
        "UPDATE backpack_sessions SET status = 'ended', ended_at = $1 WHERE id = $2")
        .bind(auth::now()).bind(body.session_id).execute(&st.pool).await;
    Ok(Json(serde_json::json!({
        "goal_minutes": goal, "weighted_minutes": weighted,
        "answered": answered, "goal_reached": weighted >= goal as f64,
        "jars": jars_state(&st, student_id, &pack).await,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_minutes_come_from_answering_not_idle() {
        // 20 frontier answers = 30 weighted minutes (half-hour hike);
        // solid repeats earn at 30% so easy farming stalls.
        assert_eq!(weighted_item_minutes(false) * 20.0, 30.0);
        assert!((weighted_item_minutes(true) - 0.45).abs() < 1e-9);
    }

    #[test]
    fn mixed_pick_rotates_and_avoids_repeat() {
        let pack = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(pick_skill(&pack, 0, None).unwrap(), "a");
        assert_eq!(pick_skill(&pack, 1, None).unwrap(), "b");
        // Same skill twice in a row is nudged to the next jar.
        assert_eq!(pick_skill(&pack, 3, Some("a")).unwrap(), "b");
        assert!(pick_skill(&[], 1, None).is_none());
    }

    #[test]
    fn jar_to_go_is_low_hanging_fruit() {
        let j = JarRow { id: 1, skill: "x".into(), subject: "mathematics".into(),
            target_items: 10, answered: 7, results_json: "[]".into(),
            source: "backpack".into(), recommendation_id: 0 };
        let v = jar_json(&j, "X");
        assert_eq!(v["to_go"], 3);
        assert_eq!(v["almost"], true);
    }
}
