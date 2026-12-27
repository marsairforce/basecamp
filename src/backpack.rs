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
        "history": history_payload(st, student_id).await,
    })
}


/// Best gentle streak ever: runs of hike days where a single
/// rest day (gap of 2) does not break the run — same rule as
/// engine::streak for plan days.
pub fn best_streak(days: &[i64]) -> i64 {
    let mut sorted = days.to_vec();
    sorted.sort_unstable(); sorted.dedup();
    let (mut best, mut run) = (0i64, 0i64);
    let mut prev: Option<i64> = None;
    for d in sorted {
        run = match prev { Some(p) if d - p <= 2 => run + 1, _ => 1 };
        best = best.max(run); prev = Some(d);
    }
    best
}

/// Completed-hike history: every ended hike with answered > 0,
/// newest first, plus totals, gentle streak (one forgiven rest
/// day, consistent with plan streak), best streak, and daily
/// trail minutes for the last 14 days (chart).
pub async fn history_payload(st: &AppState, student_id: i64) -> serde_json::Value {
    #[derive(sqlx::FromRow)]
    struct HikeRow { id: i64, goal_minutes: i64, weighted_minutes: f64,
        answered: i64, correct: i64, touched_json: String,
        completed_json: String, goal_reached: i64,
        started_at: i64, ended_at: i64 }
    let rows: Vec<HikeRow> = sqlx::query_as(
        "SELECT id, goal_minutes, CAST(weighted_minutes AS DOUBLE PRECISION) AS weighted_minutes, \
         answered, correct, touched_json, completed_json, goal_reached, started_at, ended_at \
         FROM backpack_sessions WHERE student_id = $1 AND status = 'ended' AND answered > 0 \
         ORDER BY ended_at DESC, id DESC LIMIT 200")
        .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    let name_of = |slug: &str| skills.iter().find(|x| x.slug == slug)
        .map(|x| x.name.clone()).unwrap_or_else(|| slug.to_string());
    let names = |json: &str| -> Vec<serde_json::Value> {
        serde_json::from_str::<Vec<String>>(json).unwrap_or_default().iter()
            .map(|slug| serde_json::json!({"skill": slug, "name": name_of(slug)}))
            .collect()
    };
    let today = auth::now() / 86400;
    let hike_days: Vec<i64> = rows.iter().map(|r| r.ended_at / 86400).collect();
    let daily: Vec<serde_json::Value> = (0..14).rev().map(|back| {
        let day = today - back;
        let minutes: f64 = rows.iter().filter(|r| r.ended_at / 86400 == day)
            .map(|r| r.weighted_minutes).sum();
        serde_json::json!({"day": day, "minutes": (minutes * 10.0).round() / 10.0})
    }).collect();
    serde_json::json!({
        "hikes": rows.iter().take(50).map(|r| serde_json::json!({
            "id": r.id, "date": r.ended_at, "started_at": r.started_at,
            "goal_minutes": r.goal_minutes,
            "weighted_minutes": (r.weighted_minutes * 10.0).round() / 10.0,
            "answered": r.answered, "correct": r.correct,
            "accuracy": if r.answered > 0 { r.correct as f64 / r.answered as f64 } else { 0.0 },
            "touched": names(&r.touched_json),
            "completed_jars": names(&r.completed_json),
            "goal_reached": r.goal_reached != 0
                || r.weighted_minutes >= r.goal_minutes as f64,
        })).collect::<Vec<_>>(),
        "total_hikes": rows.len(),
        "total_trail_minutes": (rows.iter().map(|r| r.weighted_minutes).sum::<f64>() * 10.0).round() / 10.0,
        "total_answered": rows.iter().map(|r| r.answered).sum::<i64>(),
        "goals_reached": rows.iter().filter(|r|
            r.goal_reached != 0 || r.weighted_minutes >= r.goal_minutes as f64).count(),
        "streak": engine::streak(&hike_days, today),
        "milestones": sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT milestone, capers, awarded_at FROM hike_streak_milestones \
             WHERE student_id = $1 ORDER BY awarded_at DESC")
            .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default()
            .iter().map(|(m, c, at)| serde_json::json!({
                "milestone": m, "capers": c, "awarded_at": at,
                "label": format!("{m}-day hike streak") }))
            .collect::<Vec<_>>(),
        "best_streak": best_streak(&hike_days),
        "daily": daily,
    })
}


pub const MILESTONES: [(i64, i64); 4] = [(5, 25), (10, 50), (15, 75), (30, 150)];

/// Current gentle run: (streak, run_start_day). One rest day
/// forgiven, consistent with engine::streak.
pub fn current_run(days: &[i64], today: i64) -> (i64, i64) {
    let mut sorted = days.to_vec();
    sorted.sort_unstable(); sorted.dedup();
    match sorted.last() {
        None => (0, today),
        Some(&last) if today - last > 2 => (0, today),
        Some(_) => {
            let mut start = *sorted.last().unwrap();
            let mut count = 1;
            for w in sorted.windows(2).rev() {
                if w[1] - w[0] <= 2 { count += 1; start = w[0]; } else { break; }
            }
            (count, start)
        }
    }
}

/// Award any newly-crossed streak milestones for the current
/// run: badge (once ever) + caper bonus (once per milestone
/// per run — a broken streak can earn again on a new run, the
/// same run cannot farm repeats) + parent notification.
/// Returns celebrations for the student view.
pub async fn award_milestones(st: &AppState, student_id: i64) -> Vec<serde_json::Value> {
    let ended: Vec<i64> = sqlx::query_scalar(
        "SELECT ended_at FROM backpack_sessions \
         WHERE student_id = $1 AND status = 'ended' AND answered > 0")
        .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
    let days: Vec<i64> = ended.iter().map(|t| t / 86400).collect();
    let (streak, run_start) = current_run(&days, auth::now() / 86400);
    let mut out = Vec::new();
    for (milestone, capers) in MILESTONES {
        if streak < milestone { continue; }
        let t = auth::now();
        let inserted = sqlx::query(
            "INSERT INTO hike_streak_milestones \
             (student_id, run_start_day, milestone, capers, awarded_at) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT(student_id, run_start_day, milestone) DO NOTHING")
            .bind(student_id).bind(run_start).bind(milestone).bind(capers).bind(t)
            .execute(&st.pool).await;
        if inserted.map(|r| r.rows_affected()).unwrap_or(0) == 0 { continue; }
        let _ = sqlx::query(
            "INSERT INTO badges (student_id, skill, awarded_at) VALUES ($1, $2, $3) \
             ON CONFLICT(student_id, skill) DO NOTHING")
            .bind(student_id).bind(format!("hike-streak-{milestone}")).bind(t)
            .execute(&st.pool).await;
        let _ = sqlx::query(
            "INSERT INTO ledger (student_id, delta, reason, \"ref\", created_at) \
             VALUES ($1, $2, $3, $4, $5)")
            .bind(student_id).bind(capers)
            .bind(format!("🥾 {milestone}-day hike streak"))
            .bind(format!("hike-streak-{milestone}-{run_start}")).bind(t)
            .execute(&st.pool).await;
        let name: String = sqlx::query_scalar(
            "SELECT display_name FROM profiles WHERE id = $1")
            .bind(student_id).fetch_optional(&st.pool).await.ok().flatten()
            .unwrap_or_else(|| "Your hiker".into());
        let parents: Vec<String> = sqlx::query_scalar(
            "SELECT parent_sub FROM parent_links WHERE student_id = $1")
            .bind(student_id).fetch_all(&st.pool).await.unwrap_or_default();
        for parent in parents {
            let _ = sqlx::query(
                "INSERT INTO notifications (sub, text, created_at) VALUES ($1, $2, $3)")
                .bind(parent)
                .bind(format!("🥾 {name} reached a {milestone}-day hike streak \
                               and earned {capers} capers!"))
                .bind(t).execute(&st.pool).await;
        }
        out.push(serde_json::json!({
            "milestone": milestone, "capers": capers,
            "badge": format!("hike-streak-{milestone}"),
            "label": format!("{milestone}-day hike streak"),
        }));
    }
    out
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
        "UPDATE backpack_sessions SET status = 'ended', ended_at = $1, \
         goal_reached = CASE WHEN weighted_minutes >= goal_minutes THEN 1 ELSE 0 END \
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
    let session: Option<(i64, f64, i64, String, i64, String, String)> = sqlx::query_as(
        "SELECT goal_minutes, CAST(weighted_minutes AS DOUBLE PRECISION), answered, pack_json, \
         correct, touched_json, completed_json \
         FROM backpack_sessions WHERE id = $1 AND student_id = $2 AND status = 'active'")
        .bind(body.session_id).bind(student_id)
        .fetch_optional(&st.pool).await.ok().flatten();
    let (goal, weighted, answered, pack_json, correct, touched_json, completed_json) = session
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
    let correct = correct + i64::from(body.result.final_correct);
    let mut touched: Vec<String> = serde_json::from_str(&touched_json).unwrap_or_default();
    if !touched.contains(&skill.slug) { touched.push(skill.slug.clone()); }
    let mut completed_slugs: Vec<String> =
        serde_json::from_str(&completed_json).unwrap_or_default();
    sqlx::query(
        "UPDATE backpack_sessions SET weighted_minutes = $1, answered = $2, \
         correct = $3, touched_json = $4 WHERE id = $5")
        .bind(weighted).bind(answered).bind(correct)
        .bind(serde_json::to_string(&touched).unwrap_or_else(|_| "[]".into()))
        .bind(body.session_id)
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
        if !completed_slugs.contains(&skill.slug) {
            completed_slugs.push(skill.slug.clone());
            let _ = sqlx::query(
                "UPDATE backpack_sessions SET completed_json = $1 WHERE id = $2")
                .bind(serde_json::to_string(&completed_slugs).unwrap_or_else(|_| "[]".into()))
                .bind(body.session_id).execute(&st.pool).await;
        }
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
            "UPDATE backpack_sessions SET status = 'ended', ended_at = $1, \
             goal_reached = 1 WHERE id = $2")
            .bind(t).bind(body.session_id).execute(&st.pool).await;
    }
    Ok(Json(serde_json::json!({
        "weighted_minutes": weighted, "goal_minutes": goal,
        "answered": answered, "correct": correct,
        "goal_reached": goal_reached,
        "milestones": if goal_reached {
            award_milestones(&st, student_id).await } else { Vec::new() },
        "history": if goal_reached {
            Some(history_payload(&st, student_id).await) } else { None },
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
    let row: Option<(i64, f64, i64, String, i64, String, String)> = sqlx::query_as(
        "SELECT goal_minutes, CAST(weighted_minutes AS DOUBLE PRECISION), answered, pack_json, \
         correct, touched_json, completed_json \
         FROM backpack_sessions WHERE id = $1 AND student_id = $2")
        .bind(body.session_id).bind(student_id)
        .fetch_optional(&st.pool).await.ok().flatten();
    let (goal, weighted, answered, pack_json, correct, touched_json, completed_json) = row
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such hike"))?;
    let pack: Vec<String> = serde_json::from_str(&pack_json).unwrap_or_default();
    let goal_reached = weighted >= goal as f64;
    let _ = sqlx::query(
        "UPDATE backpack_sessions SET status = 'ended', ended_at = $1, \
         goal_reached = $2 WHERE id = $3 AND status = 'active'")
        .bind(auth::now()).bind(i64::from(goal_reached)).bind(body.session_id)
        .execute(&st.pool).await;
    let skills = load_skills(&st.pool).await.unwrap_or_default();
    let names = |json: &str| serde_json::from_str::<Vec<String>>(json)
        .unwrap_or_default().iter().map(|slug| serde_json::json!({
            "skill": slug,
            "name": skills.iter().find(|x| &x.slug == slug)
                .map(|x| x.name.clone()).unwrap_or_else(|| slug.clone()),
        })).collect::<Vec<_>>();
    Ok(Json(serde_json::json!({
        "goal_minutes": goal, "weighted_minutes": weighted,
        "answered": answered, "correct": correct,
        "goal_reached": goal_reached,
        "touched": names(&touched_json),
        "completed_jars": names(&completed_json),
        "jars": jars_state(&st, student_id, &pack).await,
        "milestones": award_milestones(&st, student_id).await,
        "history": history_payload(&st, student_id).await,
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
    fn hike_streak_forgives_one_rest_day() {
        // Days 10,11, (12 rest), 13,14 = gentle streak of 4.
        assert_eq!(engine::streak(&[10, 11, 13, 14], 14), 4);
        assert_eq!(engine::streak(&[10, 11, 13, 14], 16), 4); // rest day
        assert_eq!(engine::streak(&[10, 11, 13, 14], 17), 0); // gone
        assert_eq!(best_streak(&[1, 2, 4, 10, 11, 12, 14]), 4);
        assert_eq!(best_streak(&[]), 0);
        assert_eq!(current_run(&[10, 11, 13, 14], 14), (4, 10));
        assert_eq!(current_run(&[10, 11, 13, 14], 17), (0, 17));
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
