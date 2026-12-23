//! Seed + overlay lifecycle (fleet pattern).
//!
//! Bundled seed CSVs are embedded at compile time and also live in
//! `data/` in git. A gitignored `data/skills-user.csv` /
//! `data/words-user.csv` overlay merges by stable key (slug / word),
//! user layer wins, `_deleted=1` tombstones a seed row. Seeding runs
//! automatically only on first run against an empty database; after
//! that the DB is the working store and files move only by deliberate
//! Reload/Export (content-admin screen).

use sqlx::SqlitePool;
use std::collections::HashMap;

const SKILLS_SEED: &str = include_str!("../data/skills.csv");
const WORDS_SEED: &str = include_str!("../data/words.csv");

fn data_dir() -> String {
    std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into())
}

fn read_overlay(name: &str) -> Option<String> {
    std::fs::read_to_string(format!("{}/{name}", data_dir())).ok()
}

/// Parse CSV text into header->value maps. Hand-rolled via the csv
/// crate's StringRecord so column order in overlay files is free.
fn parse_csv(text: &str) -> Vec<HashMap<String, String>> {
    let mut reader = csv::Reader::from_reader(text.as_bytes());
    let headers: Vec<String> = reader.headers()
        .map(|h| h.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    reader.records().filter_map(|r| r.ok()).map(|rec| {
        headers.iter().cloned()
            .zip(rec.iter().map(|s| s.to_string()))
            .collect()
    }).collect()
}

/// Merge seed + overlay rows by key; overlay wins, tombstones kept
/// as deleted rows so a later reload does not resurrect them.
fn merge(seed: &str, overlay: Option<String>, key: &str) -> Vec<(HashMap<String, String>, &'static str)> {
    let mut map: HashMap<String, (HashMap<String, String>, &'static str)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for row in parse_csv(seed) {
        if let Some(k) = row.get(key) {
            order.push(k.clone());
            map.insert(k.clone(), (row, "seed"));
        }
    }
    if let Some(text) = overlay {
        for row in parse_csv(&text) {
            if let Some(k) = row.get(key) {
                if !map.contains_key(k) {
                    order.push(k.clone());
                }
                map.insert(k.clone(), (row, "user"));
            }
        }
    }
    order.iter().filter_map(|k| map.remove(k)).collect()
}

pub async fn apply_content(pool: &SqlitePool) -> anyhow::Result<(usize, usize)> {
    let skills = merge(SKILLS_SEED, read_overlay("skills-user.csv"), "slug");
    let words = merge(WORDS_SEED, read_overlay("words-user.csv"), "word");
    for (row, source) in &skills {
        let deleted = row.get("_deleted").map(|v| v == "1").unwrap_or(false);
        sqlx::query(
            "INSERT INTO skills (slug, name, subject, strand, grade, expectation, template, \
             params_json, prereqs, source, deleted) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(slug) DO UPDATE SET name=excluded.name, subject=excluded.subject, \
             strand=excluded.strand, grade=excluded.grade, expectation=excluded.expectation, \
             template=excluded.template, params_json=excluded.params_json, \
             prereqs=excluded.prereqs, source=excluded.source, deleted=excluded.deleted",
        )
        .bind(row.get("slug").cloned().unwrap_or_default())
        .bind(row.get("name").cloned().unwrap_or_default())
        .bind(row.get("subject").cloned().unwrap_or_default())
        .bind(row.get("strand").cloned().unwrap_or_default())
        .bind(row.get("grade").and_then(|v| v.parse::<i64>().ok()).unwrap_or(1))
        .bind(row.get("expectation").cloned().unwrap_or_default())
        .bind(row.get("template").cloned().unwrap_or_else(|| "choice".into()))
        .bind(row.get("params_json").cloned().unwrap_or_else(|| "{}".into()))
        // Seed CSV uses | between prereq slugs (comma is the CSV sep).
        .bind(row.get("prereqs").cloned().unwrap_or_default().replace('|', ","))
        .bind(source)
        .bind(deleted as i64)
        .execute(pool).await?;
    }
    for (row, source) in &words {
        let deleted = row.get("_deleted").map(|v| v == "1").unwrap_or(false);
        sqlx::query(
            "INSERT INTO words (word, level, kind, hint, source, deleted) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(word) DO UPDATE SET level=excluded.level, kind=excluded.kind, \
             hint=excluded.hint, source=excluded.source, deleted=excluded.deleted",
        )
        .bind(row.get("word").cloned().unwrap_or_default())
        .bind(row.get("level").and_then(|v| v.parse::<i64>().ok()).unwrap_or(1))
        .bind(row.get("kind").cloned().unwrap_or_else(|| "sight".into()))
        .bind(row.get("hint").cloned().unwrap_or_default())
        .bind(source)
        .bind(deleted as i64)
        .execute(pool).await?;
    }
    Ok((skills.len(), words.len()))
}

/// First-run seeding only. Returns true if it seeded.
pub async fn seed_if_empty(pool: &SqlitePool) -> anyhow::Result<bool> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skills")
        .fetch_one(pool).await?;
    if count > 0 {
        println!("seed: database already has {count} skills; not reseeding (DB is the working store)");
        return Ok(false);
    }
    let (skills, words) = apply_content(pool).await?;
    println!("seed: first run — loaded {skills} skills, {words} words (seed + user overlay)");
    Ok(true)
}

/// Export user-layer rows as overlay CSV text (deliberate action).
pub async fn export_overlay(pool: &SqlitePool) -> anyhow::Result<String> {
    let rows: Vec<(String, String, String, String, i64, String, String, String, String, i64)> =
        sqlx::query_as(
            "SELECT slug, name, subject, strand, grade, expectation, template, \
             params_json, prereqs, deleted FROM skills WHERE source = 'user' ORDER BY slug",
        ).fetch_all(pool).await?;
    let mut out = String::from(
        "slug,name,subject,strand,grade,expectation,template,params_json,prereqs,_deleted\n");
    for r in rows {
        let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        out.push_str(&format!("{},{},{},{},{},{},{},{},{},{}\n",
            esc(&r.0), esc(&r.1), esc(&r.2), esc(&r.3), r.4, esc(&r.5), esc(&r.6),
            esc(&r.7), esc(&r.8.replace(',', "|")), r.9));
    }
    Ok(out)
}
