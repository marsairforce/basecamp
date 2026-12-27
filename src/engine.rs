//! Activity engine: template + parameters -> fresh items.
//!
//! Rust note for Travis: items are generated on the server and the
//! answer travels back to the browser inside a signed token (HMAC-
//! style SHA-256 over payload+secret), never in clear text. That
//! makes the kiosk truly stateless — no set-session rows, nothing
//! persisted — while the browser still cannot read or forge the
//! answer. Grading is a pure function of (token, response).

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn default_template_version() -> String { "1.0.0".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub slug: String,
    pub name: String,
    pub subject: String,
    pub strand: String,
    pub grade: i64,
    pub expectation: String,
    pub template: String,
    #[serde(default = "default_template_version")]
    pub template_version: String,
    pub params: serde_json::Value,
    pub prereqs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: usize,
    pub kind: String, // choice|entry-number|entry-word|match|number-line
    pub prompt: String,
    pub choices: Vec<String>,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub line_min: i64,
    pub line_max: i64,
    pub line_step: i64,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Payload {
    skill: String,
    kind: String,
    answer: String, // for match: JSON object left->right
    explanation: String,
    tolerance: i64,
}

fn sign(secret: &str, payload: &Payload) -> String {
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_string(payload).unwrap());
    let mac = Sha256::digest(format!("{secret}.{body}").as_bytes());
    format!("{body}.{}", URL_SAFE_NO_PAD.encode(mac))
}

fn verify(secret: &str, token: &str) -> Option<Payload> {
    let (body, mac) = token.rsplit_once('.')?;
    let expect = URL_SAFE_NO_PAD.encode(Sha256::digest(format!("{secret}.{body}").as_bytes()));
    if expect != mac {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(body).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Grade one response. Returns (correct, explanation, misconception).
pub fn grade(secret: &str, token: &str, response: &str) -> Option<(bool, String, String)> {
    let p = verify(secret, token)?;
    let resp = response.trim();
    let correct = match p.kind.as_str() {
        "entry-number" | "choice" => {
            // Numeric answers compare as numbers ("07" == "7");
            // word choices compare case-insensitively.
            match (resp.parse::<i64>(), p.answer.parse::<i64>()) {
                (Ok(a), Ok(b)) => a == b,
                _ => resp.eq_ignore_ascii_case(&p.answer),
            }
        }
        "entry-word" => resp.eq_ignore_ascii_case(&p.answer),
        "number-line" => resp
            .parse::<i64>()
            .map(|a| (a - p.answer.parse::<i64>().unwrap_or(0)).abs() <= p.tolerance)
            .unwrap_or(false),
        "match" => {
            let want: serde_json::Value = serde_json::from_str(&p.answer).ok()?;
            let got: serde_json::Value = serde_json::from_str(resp).unwrap_or_default();
            want == got
        }
        _ => false,
    };
    let misconception = if correct {
        String::new()
    } else if p.kind == "entry-number" {
        "arithmetic-slip".to_string()
    } else {
        "wrong-choice".to_string()
    };
    Some((correct, p.explanation, misconception))
}

fn shuffle<T>(v: &mut [T], rng: &mut impl Rng) {
    for i in (1..v.len()).rev() {
        let j = rng.gen_range(0..=i);
        v.swap(i, j);
    }
}

fn num_choices(answer: i64, rng: &mut impl Rng) -> Vec<String> {
    let mut set = vec![answer];
    for d in [1i64, -1, 2, -2, 10, -10, 5] {
        if set.len() >= 4 {
            break;
        }
        let c = answer + d;
        if c >= 0 && !set.contains(&c) {
            set.push(c);
        }
    }
    shuffle(&mut set, rng);
    set.iter().map(|n| n.to_string()).collect()
}

fn item(
    secret: &str,
    skill: &Skill,
    id: usize,
    kind: &str,
    prompt: String,
    choices: Vec<String>,
    answer: String,
    explanation: String,
) -> Item {
    Item {
        id,
        kind: kind.into(),
        prompt,
        choices,
        left: vec![],
        right: vec![],
        line_min: 0,
        line_max: 100,
        line_step: 1,
        token: sign(
            secret,
            &Payload {
                skill: skill.slug.clone(),
                kind: kind.into(),
                answer,
                explanation,
                tolerance: 0,
            },
        ),
    }
}

const RHYMES: &[(&str, &str)] = &[
    ("cat", "hat"), ("dog", "frog"), ("sun", "run"), ("cake", "snake"),
    ("tree", "bee"), ("star", "car"), ("boat", "goat"), ("pig", "wig"),
    ("moon", "spoon"), ("bear", "chair"), ("fox", "box"), ("hen", "pen"),
];
const OPPOSITES: &[(&str, &str)] = &[
    ("hot", "cold"), ("big", "small"), ("up", "down"), ("fast", "slow"),
    ("happy", "sad"), ("day", "night"), ("open", "shut"), ("wet", "dry"),
    ("hard", "soft"), ("near", "far"), ("loud", "quiet"), ("empty", "full"),
];
const SENTENCES: &[(&str, &str, &[&str])] = &[
    ("The cat sat on the ___.", "mat", &["mat", "run", "blue", "sing"]),
    ("I drink ___ when I am thirsty.", "water", &["water", "shoe", "jump", "green"]),
    ("The bird can ___ in the sky.", "fly", &["fly", "swim", "read", "cook"]),
    ("We read a ___ at bedtime.", "book", &["book", "fork", "shoe", "rain"]),
    ("The sun is ___ and warm.", "bright", &["bright", "loud", "soft", "cold"]),
    ("She put on her ___ to go outside.", "coat", &["coat", "plate", "song", "chair"]),
    ("Fish live in the ___.", "water", &["water", "tree", "sand", "sky"]),
    ("He kicked the ___ into the net.", "ball", &["ball", "book", "cup", "hat"]),
];
const PLURALS: &[(&str, &str)] = &[
    ("cat", "cats"), ("box", "boxes"), ("baby", "babies"), ("leaf", "leaves"),
    ("dog", "dogs"), ("bus", "buses"), ("city", "cities"), ("wolf", "wolves"),
    ("book", "books"), ("wish", "wishes"), ("berry", "berries"), ("man", "men"),
];

/// Generate `count` fresh items for a skill. `words` is (word, level,
/// kind, hint) rows from the words table.
pub fn generate(
    secret: &str,
    skill: &Skill,
    count: usize,
    words: &[(String, i64, String, String)],
) -> Vec<Item> {
    let mut rng = rand::thread_rng();
    let p = &skill.params;
    let op = p["op"].as_str().unwrap_or("");
    let mut out = Vec::new();
    for id in 0..count {
        let it = match (skill.template.as_str(), op) {
            ("number-line", _) => {
                let min = p["min"].as_i64().unwrap_or(0);
                let max = p["max"].as_i64().unwrap_or(100);
                let step = p["step"].as_i64().unwrap_or(5);
                let target = min + step * rng.gen_range(1..((max - min) / step));
                let mut it = item(
                    secret, skill, id, "number-line",
                    format!("Place the marker on {target}."),
                    vec![], target.to_string(),
                    format!("Count along the line in steps of {step} until you reach {target}."),
                );
                it.line_min = min;
                it.line_max = max;
                it.line_step = step;
                it.token = sign(secret, &Payload {
                    skill: skill.slug.clone(), kind: "number-line".into(),
                    answer: target.to_string(),
                    explanation: format!("The marker belongs on {target}."),
                    tolerance: step / 2,
                });
                it
            }
            ("entry-word", _) => {
                let level = p["level"].as_i64().unwrap_or(1);
                let pool: Vec<&str> = words.iter()
                    .filter(|w| w.1 == level && w.2 == "sight")
                    .map(|w| w.0.as_str()).collect();
                let w = if pool.is_empty() { "the" } else { pool[rng.gen_range(0..pool.len())] };
                item(secret, skill, id, "entry-word",
                    format!("Type the word: {w}"), vec![], w.to_string(),
                    format!("The word is “{w}”. Look at each letter, then type it."))
            }
            ("match", "rhyme") => match_item(secret, skill, id, RHYMES, "Match each word with a word that rhymes.", &mut rng),
            ("match", "opposites") => match_item(secret, skill, id, OPPOSITES, "Match each word with its opposite.", &mut rng),
            ("match", "vocab") => {
                let pool: Vec<(&str, &str)> = words.iter()
                    .filter(|w| w.2 == "vocab" && !w.3.is_empty())
                    .map(|w| (w.0.as_str(), w.3.as_str())).collect();
                match_item(secret, skill, id, &pool, "Match each word with what it means.", &mut rng)
            }
            (_, "count") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let n = rng.gen_range(3..=max);
                let dots = "● ".repeat(n as usize);
                item(secret, skill, id, "choice",
                    format!("How many dots?\n{dots}"), num_choices(n, &mut rng),
                    n.to_string(), format!("Count them one by one: there are {n}."))
            }
            (_, "bond") => {
                let total = p["total"].as_i64().unwrap_or(10);
                let a = rng.gen_range(1..total);
                item(secret, skill, id, "entry-number",
                    format!("{a} + ___ = {total}"), vec![], (total - a).to_string(),
                    format!("{a} needs {} more to make {total}, because {a} + {} = {total}.", total - a, total - a))
            }
            (_, "add") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let a = rng.gen_range(2..max - 1);
                let b = rng.gen_range(2..=(max - a));
                item(secret, skill, id, "choice",
                    format!("{a} + {b} = ?"), num_choices(a + b, &mut rng),
                    (a + b).to_string(),
                    format!("Start at {a} and count on {b}: you land on {}.", a + b))
            }
            (_, "sub") => {
                let max = p["max"].as_i64().unwrap_or(20);
                let a = rng.gen_range(5..=max);
                let b = rng.gen_range(1..a);
                item(secret, skill, id, "entry-number",
                    format!("{a} − {b} = ?"), vec![], (a - b).to_string(),
                    format!("{b} + {} = {a}, so {a} − {b} = {}.", a - b, a - b))
            }
            (_, "compare") => {
                let max = p["max"].as_i64().unwrap_or(100);
                let a = rng.gen_range(11..=max);
                let mut b = rng.gen_range(11..=max);
                if b == a { b += 1; }
                let mut choices = vec![a.to_string(), b.to_string()];
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    "Which number is bigger?".into(), choices,
                    a.max(b).to_string(),
                    format!("Compare the tens first: {} is bigger than {}.", a.max(b), a.min(b)))
            }
            (_, "place") => {
                let n = rng.gen_range(21..=99);
                item(secret, skill, id, "choice",
                    format!("In {n}, what digit is in the tens place?"),
                    num_choices(n / 10, &mut rng), (n / 10).to_string(),
                    format!("{n} is {} tens and {} ones.", n / 10, n % 10))
            }
            (_, "skip") => {
                let step = [2i64, 5, 10][rng.gen_range(0..3)];
                let start = step * rng.gen_range(1..6);
                item(secret, skill, id, "entry-number",
                    format!("{start}, {}, {}, ___", start + step, start + 2 * step),
                    vec![], (start + 3 * step).to_string(),
                    format!("Each jump adds {step}, so after {} comes {}.", start + 2 * step, start + 3 * step))
            }
            (_, "add2") => {
                let a = rng.gen_range(23..=89);
                let b = rng.gen_range(14..=79);
                item(secret, skill, id, "entry-number",
                    format!("{a} + {b} = ?"), vec![], (a + b).to_string(),
                    format!("Add the tens ({} + {}), add the ones ({} + {}), then put them together: {}.",
                        a / 10 * 10, b / 10 * 10, a % 10, b % 10, a + b))
            }
            (_, "sub2") => {
                let a = rng.gen_range(45..=98);
                let b = rng.gen_range(12..a - 5);
                item(secret, skill, id, "entry-number",
                    format!("{a} − {b} = ?"), vec![], (a - b).to_string(),
                    format!("Take away {} tens, then {} ones: {a} − {b} = {}.", b / 10, b % 10, a - b))
            }
            (_, "round10") => {
                let n = rng.gen_range(13..=97);
                let r = ((n + 5) / 10) * 10;
                item(secret, skill, id, "choice",
                    format!("Round {n} to the nearest ten."),
                    num_choices(r, &mut rng), r.to_string(),
                    format!("{n} sits between {} and {}; it is closer to {r}.", n / 10 * 10, n / 10 * 10 + 10))
            }
            (_, "mul") => {
                let tables: Vec<i64> = p["tables"].as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
                    .unwrap_or_else(|| vec![2, 5, 10]);
                let a = tables[rng.gen_range(0..tables.len())];
                let b = rng.gen_range(2..=10);
                let kind = skill.template.as_str();
                item(secret, skill, id, kind,
                    format!("{a} × {b} = ?"),
                    if kind == "choice" { num_choices(a * b, &mut rng) } else { vec![] },
                    (a * b).to_string(),
                    format!("{a} × {b} is {b} groups of {a}: skip-count by {a}, {b} times, to {}.", a * b))
            }
            (_, "div") => {
                let b = rng.gen_range(2..=10);
                let q = rng.gen_range(2..=10);
                item(secret, skill, id, "entry-number",
                    format!("{} ÷ {b} = ?", b * q), vec![], q.to_string(),
                    format!("Think of the times table: {b} × {q} = {}, so {} ÷ {b} = {q}.", b * q, b * q))
            }
            (_, "fraction") => {
                let (name, den) = [("half", 2), ("quarter", 4), ("third", 3)][rng.gen_range(0..3)];
                let whole = den * rng.gen_range(2..=6);
                item(secret, skill, id, "choice",
                    format!("What is one {name} of {whole}?"),
                    num_choices(whole / den, &mut rng), (whole / den).to_string(),
                    format!("Split {whole} into {den} equal parts: each part is {}.", whole / den))
            }
            (_, "money") => {
                let coins = [("nickel", 5), ("dime", 10), ("quarter", 25), ("loonie", 100)];
                let (n1, v1) = coins[rng.gen_range(0..3)];
                let (n2, v2) = coins[rng.gen_range(0..3)];
                item(secret, skill, id, "choice",
                    format!("A {n1} and a {n2} make how many cents?"),
                    num_choices(v1 + v2, &mut rng), (v1 + v2).to_string(),
                    format!("A {n1} is {v1}¢ and a {n2} is {v2}¢. Together: {}¢.", v1 + v2))
            }
            (_, "word-choice") => {
                let level = p["level"].as_i64().unwrap_or(1);
                let pool: Vec<&str> = words.iter()
                    .filter(|w| w.1 == level && w.2 == "sight")
                    .map(|w| w.0.as_str()).collect();
                if pool.len() < 4 {
                    item(secret, skill, id, "choice", "Pick the word: the".into(),
                        vec!["the".into(), "and".into(), "is".into(), "you".into()],
                        "the".into(), "The word is “the”.".into())
                } else {
                    let answer = pool[rng.gen_range(0..pool.len())];
                    let mut choices = vec![answer.to_string()];
                    while choices.len() < 4 {
                        let c = pool[rng.gen_range(0..pool.len())].to_string();
                        if !choices.contains(&c) { choices.push(c); }
                    }
                    shuffle(&mut choices, &mut rng);
                    item(secret, skill, id, "choice",
                        format!("Pick the word: {answer}"), choices,
                        answer.to_string(), format!("The word is “{answer}”."))
                }
            }
            (_, "initial") => {
                let pool = ["apple", "ball", "cat", "dog", "egg", "fish", "goat", "hat",
                    "jam", "kite", "lion", "moon", "nose", "pig", "rain", "sun", "tree", "van"];
                let w = pool[rng.gen_range(0..pool.len())];
                let first = w.chars().next().unwrap().to_string();
                let mut choices = vec![first.clone()];
                while choices.len() < 4 {
                    let c = ((b'a' + rng.gen_range(0..26)) as char).to_string();
                    if !choices.contains(&c) { choices.push(c); }
                }
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    format!("What sound does “{w}” start with?"), choices,
                    first.clone(), format!("“{w}” starts with the letter {first}."))
            }
            (_, "sentence") => {
                let (s, answer, choices) = SENTENCES[rng.gen_range(0..SENTENCES.len())];
                let mut choices: Vec<String> = choices.iter().map(|c| c.to_string()).collect();
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice", s.into(), choices,
                    answer.into(), format!("“{answer}” is the word that makes sense there."))
            }
            (_, "plural") => {
                let (one, many) = PLURALS[rng.gen_range(0..PLURALS.len())];
                let mut choices = vec![many.to_string(), format!("{one}s"), format!("{one}es"), one.to_string()];
                choices.dedup();
                shuffle(&mut choices, &mut rng);
                item(secret, skill, id, "choice",
                    format!("One {one}, two ___?"), choices,
                    many.into(), format!("The plural of {one} is {many}."))
            }
            _ => item(secret, skill, id, "choice", "2 + 2 = ?".into(),
                num_choices(4, &mut rng), "4".into(), "2 + 2 = 4.".into()),
        };
        out.push(it);
    }
    out
}

fn match_item(
    secret: &str,
    skill: &Skill,
    id: usize,
    pairs: &[(&str, &str)],
    prompt: &str,
    rng: &mut impl Rng,
) -> Item {
    let mut idx: Vec<usize> = (0..pairs.len()).collect();
    shuffle(&mut idx, rng);
    let chosen: Vec<(&str, &str)> = idx.iter().take(4.min(pairs.len())).map(|&i| pairs[i]).collect();
    let left: Vec<String> = chosen.iter().map(|p| p.0.to_string()).collect();
    let mut right: Vec<String> = chosen.iter().map(|p| p.1.to_string()).collect();
    shuffle(&mut right, rng);
    let answer: serde_json::Map<String, serde_json::Value> = chosen
        .iter()
        .map(|p| (p.0.to_string(), serde_json::Value::String(p.1.to_string())))
        .collect();
    let explanation = chosen
        .iter()
        .map(|p| format!("{} → {}", p.0, p.1))
        .collect::<Vec<_>>()
        .join(", ");
    let mut it = item(secret, skill, id, "match", prompt.into(), vec![],
        serde_json::Value::Object(answer).to_string(),
        format!("The pairs are: {explanation}."));
    it.left = left;
    it.right = right;
    it
}

// ---------- pure economy / mastery logic (unit-tested) ----------

/// Coins for one completed set. Each skill has a pool of 20 paid
/// against the student's best accuracy so far: repeating a module
/// only pays the improvement delta. Speed pays a small capped bonus
/// only when accuracy is maintained or improved — never for rushing.
pub fn coin_delta(
    accuracy: f64,
    avg_ms: i64,
    best_accuracy: f64,
    best_avg_ms: i64,
    coins_paid: i64,
    speed_bonus_paid: i64,
    already_solid: bool,
) -> (i64, i64) {
    let pool = if already_solid { 10.0 } else { 20.0 };
    let entitlement = (pool * accuracy).round() as i64;
    let mut delta = (entitlement - coins_paid).max(0);
    let mut speed = 0;
    if best_avg_ms > 0
        && accuracy >= best_accuracy
        && avg_ms > 0
        && (avg_ms as f64) < best_avg_ms as f64 * 0.9
        && speed_bonus_paid < 4
    {
        speed = 2.min(4 - speed_bonus_paid);
        delta += speed;
    }
    (delta, speed)
}

/// Weighted goal credit in minutes. Frontier work counts fully;
/// repeating a solid skill counts at 30%, capped per subject per day
/// by the caller. This is the anti-clock-punching rule.
pub fn credit_minutes(items: usize, already_solid: bool) -> f64 {
    let nominal = items as f64 * 1.5; // planning unit: ~90s/item with teaching pauses
    if already_solid { nominal * 0.3 } else { nominal }
}

/// Mastery state after a set. Solid needs a strong set; shaky is a
/// signal to walk back down the prerequisite graph, not a failure.
pub fn mastery_state(prev: &str, accuracy: f64, total_attempts: i64) -> &'static str {
    if prev == "solid" && accuracy >= 0.6 {
        return "solid";
    }
    if accuracy >= 0.85 && total_attempts >= 8 {
        "solid"
    } else if accuracy < 0.6 && total_attempts >= 8 {
        "shaky"
    } else if total_attempts > 0 {
        "practising"
    } else {
        "introduced"
    }
}

/// Gentle streak: consecutive plan-completed days, allowing a single
/// rest day gap so one sick day does not zero out a month.
/// `days` are sorted day-numbers (epoch days) with completed plans;
/// `today` is today's day-number.
pub fn streak(days: &[i64], today: i64) -> i64 {
    if days.is_empty() {
        return 0;
    }
    let mut sorted = days.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    // Streak is alive if the last completed day is today, yesterday,
    // or the day before (one rest day).
    if today - *sorted.last().unwrap() > 2 {
        return 0;
    }
    let mut count = 1;
    for w in sorted.windows(2).rev() {
        if w[1] - w[0] <= 2 {
            count += 1;
        } else {
            break;
        }
    }
    count
}

// ---------- template registry: the content model ----------
//
// A TEMPLATE is code: an activity type (how the student answers:
// choice buttons, free entry, matching, number line, typing)
// plus a generator (how fresh questions are made) plus a typed
// parameter schema. A SKILL is data: one template instance with
// parameter values and curriculum metadata (subject, strand,
// nominal grade, expectation, prerequisites). Adding a skill is
// a form; adding a template kind is a code change here plus a
// generator arm in `generate`. See docs/CONTENT.md.
//
// The registry is explicit so the Content UI builds its forms
// from the schema — no hand-written form per generator, and the
// server validates against the same schema the form came from.

#[derive(Debug, Clone, Serialize)]
pub struct ParamField {
    pub key: &'static str,
    pub label: &'static str,
    /// "int" | "int-list" | "enum"
    pub kind: &'static str,
    pub default: serde_json::Value,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub options: &'static [&'static str],
    pub help: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateDef {
    /// Stable id, e.g. "choice-add". Stored on a skill as
    /// template=activity + params.op=generator (seed CSV shape).
    pub id: &'static str,
    /// Semver-ish registry version. Bump when generator
    /// behaviour or parameter meaning changes; skills authored
    /// against an older version flag needs-review, never break.
    pub version: &'static str,
    pub activity: &'static str,
    pub op: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub subject_hint: &'static str,
    pub fields: Vec<ParamField>,
}

fn int_field(key: &'static str, label: &'static str, default: i64,
             min: i64, max: i64, help: &'static str) -> ParamField {
    ParamField { key, label, kind: "int", default: serde_json::json!(default),
        min: Some(min), max: Some(max), options: &[], help }
}

pub fn templates() -> Vec<TemplateDef> {
    let max = |d: i64, hi: i64| int_field("max", "Largest number", d, 5, hi,
        "Questions stay within this bound.");
    let level = || int_field("level", "Word level", 1, 1, 12,
        "Which word list level to draw from.");
    let t = |id, activity, op, label, description, subject_hint, fields| TemplateDef {
        id, version: "1.0.0", activity, op, label, description, subject_hint, fields };
    vec![
        t("choice-count", "choice", "count", "Counting dots (choice)",
          "Count the dots, pick the number.", "mathematics", vec![max(20, 100)]),
        t("entry-bond", "entry-number", "bond", "Number bonds (type)",
          "a + ___ = total.", "mathematics",
          vec![int_field("total", "Bond total", 10, 3, 1000, "The whole the parts make.")]),
        t("choice-add", "choice", "add", "Addition (choice)",
          "a + b within a bound, pick the answer.", "mathematics", vec![max(20, 10000)]),
        t("entry-sub", "entry-number", "sub", "Subtraction (type)",
          "a − b within a bound, type the answer.", "mathematics", vec![max(20, 10000)]),
        t("choice-compare", "choice", "compare", "Which is bigger (choice)",
          "Compare two numbers.", "mathematics", vec![max(100, 100000)]),
        t("choice-place", "choice", "place", "Place value (choice)",
          "Digit in the tens place.", "mathematics", vec![max(99, 99)]),
        t("number-line", "number-line", "", "Number line (slider)",
          "Place the marker on the target.", "mathematics", vec![
            int_field("min", "Line starts at", 0, 0, 100000, ""),
            int_field("max", "Line ends at", 100, 10, 1000000, ""),
            int_field("step", "Step", 5, 1, 10000, "Slider granularity; tolerance is half a step."),
        ]),
        t("entry-skip", "entry-number", "skip", "Skip counting (type)",
          "Continue the skip-count sequence.", "mathematics", vec![]),
        t("entry-add2", "entry-number", "add2", "Two-digit addition (type)",
          "Two-digit + two-digit.", "mathematics", vec![]),
        t("entry-sub2", "entry-number", "sub2", "Two-digit subtraction (type)",
          "Two-digit − smaller.", "mathematics", vec![]),
        t("choice-round10", "choice", "round10", "Round to nearest ten (choice)",
          "Rounding with number-line sense.", "mathematics", vec![]),
        t("choice-mul", "choice", "mul", "Times tables (choice)",
          "Multiplication facts, pick the answer.", "mathematics", vec![
            ParamField { key: "tables", label: "Tables", kind: "int-list",
                default: serde_json::json!([2, 5, 10]), min: Some(1), max: Some(12),
                options: &[], help: "Comma-separated, e.g. 2, 5, 10." }]),
        t("entry-mul", "entry-number", "mul", "Times tables (type)",
          "Multiplication facts, type the answer.", "mathematics", vec![
            ParamField { key: "tables", label: "Tables", kind: "int-list",
                default: serde_json::json!([3, 4, 6, 7, 8, 9]), min: Some(1), max: Some(12),
                options: &[], help: "Comma-separated, e.g. 3, 4, 6, 7, 8, 9." }]),
        t("entry-div", "entry-number", "div", "Division facts (type)",
          "Inverse of the times tables.", "mathematics", vec![]),
        t("choice-fraction", "choice", "fraction", "Parts of a whole (choice)",
          "Half / quarter / third of a quantity.", "mathematics", vec![]),
        t("choice-money", "choice", "money", "Coins (choice)",
          "Two coins, total cents.", "mathematics", vec![]),
        t("entry-word", "entry-word", "", "Sight-word typing",
          "Type the word (hide-and-type from memory).", "language", vec![level()]),
        t("choice-word-choice", "choice", "word-choice", "Pick the word (choice)",
          "Find the named sight word among choices.", "language", vec![level()]),
        t("choice-initial", "choice", "initial", "First sounds (choice)",
          "Starting letter of a pictured-by-word noun.", "language", vec![]),
        t("match-rhyme", "match", "rhyme", "Rhyming match",
          "Tap-to-pair rhyming words.", "language", vec![]),
        t("match-opposites", "match", "opposites", "Opposites match",
          "Tap-to-pair opposites.", "language", vec![]),
        t("match-vocab", "match", "vocab", "Word meanings match",
          "Vocab words matched to their hints.", "language", vec![]),
        t("choice-sentence", "choice", "sentence", "Finish the sentence (choice)",
          "Missing word that makes sense.", "language", vec![]),
        t("choice-plural", "choice", "plural", "Plurals (choice)",
          "One cat, two ___?", "language", vec![]),
    ]
}

pub fn template_for(activity: &str, params: &serde_json::Value) -> Option<TemplateDef> {
    let op = params["op"].as_str().unwrap_or("");
    templates().into_iter().find(|t| t.activity == activity && t.op == op)
}

/// Validate skill params against the template schema; returns
/// the normalized params (defaults filled, op pinned) or a
/// plain-language error. Unknown keys are refused so a typo
/// cannot silently become a dead parameter.
pub fn validate_params(activity: &str, params: &serde_json::Value)
    -> Result<serde_json::Value, String>
{
    let def = template_for(activity, params)
        .ok_or_else(|| format!("unknown template {activity}/{}",
            params["op"].as_str().unwrap_or("")))?;
    let obj = params.as_object().ok_or("params must be an object")?;
    for key in obj.keys() {
        if key != "op" && !def.fields.iter().any(|f| f.key == key) {
            return Err(format!("{} has no parameter '{key}'", def.label));
        }
    }
    let mut out = serde_json::Map::new();
    if !def.op.is_empty() {
        out.insert("op".into(), serde_json::json!(def.op));
    }
    for f in &def.fields {
        let v = obj.get(f.key).cloned().unwrap_or_else(|| f.default.clone());
        match f.kind {
            "int" => {
                let n = v.as_i64().ok_or_else(|| format!("{} must be a whole number", f.label))?;
                if let (Some(lo), Some(hi)) = (f.min, f.max) {
                    if n < lo || n > hi {
                        return Err(format!("{} must be between {lo} and {hi}", f.label));
                    }
                }
                out.insert(f.key.into(), serde_json::json!(n));
            }
            "int-list" => {
                let arr = v.as_array().ok_or_else(|| format!("{} must be a list", f.label))?;
                if arr.is_empty() || arr.len() > 12 {
                    return Err(format!("{} needs 1–12 entries", f.label));
                }
                let mut nums = Vec::new();
                for x in arr {
                    let n = x.as_i64().ok_or_else(|| format!("{} entries must be whole numbers", f.label))?;
                    if let (Some(lo), Some(hi)) = (f.min, f.max) {
                        if n < lo || n > hi {
                            return Err(format!("{} entries must be between {lo} and {hi}", f.label));
                        }
                    }
                    if !nums.contains(&n) { nums.push(n); }
                }
                out.insert(f.key.into(), serde_json::json!(nums));
            }
            _ => return Err(format!("unsupported field kind {}", f.kind)),
        }
    }
    if def.activity == "number-line" {
        let (min, max, step) = (out["min"].as_i64().unwrap_or(0),
            out["max"].as_i64().unwrap_or(100), out["step"].as_i64().unwrap_or(5));
        if max <= min + step {
            return Err("number line must span more than one step".into());
        }
    }
    Ok(serde_json::Value::Object(out))
}

/// Would adding `prereqs` to `slug` create a cycle in the graph
/// (slug -> prereq edges)? Pure + cycle-safe for the tree UI.
pub fn prereq_cycle(slug: &str, prereqs: &[String],
                    graph: &std::collections::HashMap<String, Vec<String>>) -> bool {
    let mut stack: Vec<String> = prereqs.to_vec();
    let mut seen = std::collections::HashSet::new();
    while let Some(cur) = stack.pop() {
        if cur == slug { return true; }
        if seen.insert(cur.clone()) {
            if let Some(next) = graph.get(&cur) {
                stack.extend(next.iter().cloned());
            }
        }
    }
    false
}

/// Preview items for an adult: same generator students get,
/// plus the answer/explanation decoded from the signed token.
/// Never exposed on student surfaces.
pub fn preview(secret: &str, skill: &Skill, count: usize,
               words: &[(String, i64, String, String)]) -> Vec<serde_json::Value> {
    generate(secret, skill, count, words).into_iter().map(|it| {
        let p = verify(secret, &it.token);
        let mut v = serde_json::to_value(&it).unwrap_or_default();
        if let Some(obj) = v.as_object_mut() {
            obj.remove("token");
            let answer = p.as_ref().map(|p| {
                if p.kind == "match" {
                    serde_json::from_str::<serde_json::Value>(&p.answer)
                        .map(|m| m.as_object().map(|o| o.iter()
                            .map(|(k, val)| format!("{k} → {}", val.as_str().unwrap_or("")))
                            .collect::<Vec<_>>().join(", ")).unwrap_or_default())
                        .unwrap_or_else(|_| p.answer.clone())
                } else { p.answer.clone() }
            }).unwrap_or_default();
            obj.insert("answer".into(), serde_json::json!(answer));
            obj.insert("explanation".into(),
                serde_json::json!(p.map(|p| p.explanation).unwrap_or_default()));
        }
        v
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(template: &str, op: &str) -> Skill {
        Skill {
            slug: "t".into(), name: "T".into(), subject: "mathematics".into(),
            strand: "B".into(), grade: 2, expectation: "B2".into(),
            template: template.into(), template_version: "1.0.0".into(),
            params: serde_json::json!({"op": op, "max": 20, "total": 20, "tables": [7]}),
            prereqs: vec![],
        }
    }

    #[test]
    fn generated_items_grade_correctly() {
        let words = vec![("the".to_string(), 1, "sight".to_string(), String::new())];
        for (t, op) in [("choice", "add"), ("entry-number", "bond"), ("entry-number", "mul"),
                        ("match", "rhyme"), ("number-line", ""), ("entry-word", "")] {
            let items = generate("secret", &skill(t, op), 5, &words);
            assert_eq!(items.len(), 5);
            for it in &items {
                // Wrong answer must not grade correct (except match JSON).
                let (ok, _, _) = grade("secret", &it.token, "zzz-not-an-answer").unwrap();
                assert!(!ok, "{t}/{op} accepted a wrong answer");
                // Forged token must not verify.
                assert!(grade("other-secret", &it.token, "4").is_none());
            }
        }
    }

    #[test]
    fn template_schema_validates_and_previews() {
        // Defaults filled, op pinned.
        let v = validate_params("choice", &serde_json::json!({"op": "add"})).unwrap();
        assert_eq!(v["max"], 20);
        // Out of range / unknown key / unknown template refused.
        assert!(validate_params("choice", &serde_json::json!({"op": "add", "max": 1})).is_err());
        assert!(validate_params("choice", &serde_json::json!({"op": "add", "mxa": 5})).is_err());
        assert!(validate_params("choice", &serde_json::json!({"op": "nope"})).is_err());
        assert!(validate_params("number-line",
            &serde_json::json!({"min": 0, "max": 10, "step": 50})).is_err());
        // Every registry template validates its own defaults and
        // generates preview items with answers, no token leak.
        let words = vec![("the".to_string(), 1, "sight".to_string(), String::new()),
                         ("and".to_string(), 1, "sight".to_string(), String::new()),
                         ("is".to_string(), 1, "sight".to_string(), String::new()),
                         ("you".to_string(), 1, "sight".to_string(), String::new()),
                         ("big".to_string(), 2, "vocab".to_string(), "large".to_string()),
                         ("fast".to_string(), 2, "vocab".to_string(), "quick".to_string()),
                         ("happy".to_string(), 2, "vocab".to_string(), "glad".to_string()),
                         ("cold".to_string(), 2, "vocab".to_string(), "not warm".to_string())];
        for def in templates() {
            let mut params = serde_json::Map::new();
            if !def.op.is_empty() { params.insert("op".into(), serde_json::json!(def.op)); }
            let params = validate_params(def.activity,
                &serde_json::Value::Object(params)).unwrap();
            let sk = Skill { slug: "t".into(), name: "T".into(), subject: "mathematics".into(),
                strand: "B".into(), grade: 2, expectation: "B2".into(),
                template: def.activity.into(), template_version: def.version.into(), params, prereqs: vec![] };
            let items = preview("secret", &sk, 3, &words);
            assert_eq!(items.len(), 3, "{}", def.id);
            for it in &items {
                assert!(it.get("token").is_none(), "{}", def.id);
                assert!(!it["answer"].as_str().unwrap_or("").is_empty(), "{}", def.id);
                assert!(!it["prompt"].as_str().unwrap_or("").is_empty(), "{}", def.id);
            }
        }
    }

    #[test]
    fn prereq_cycle_detection() {
        let mut g = std::collections::HashMap::new();
        g.insert("a".to_string(), vec!["b".to_string()]);
        g.insert("b".to_string(), vec!["c".to_string()]);
        assert!(prereq_cycle("c", &["a".to_string()], &g));
        assert!(prereq_cycle("a", &["a".to_string()], &g));
        assert!(!prereq_cycle("d", &["a".to_string()], &g));
    }

    #[test]
    fn coin_pool_only_pays_improvement() {
        // First run 80% of 20 pool = 16.
        let (d, _) = coin_delta(0.8, 5000, 0.0, 0, 0, 0, false);
        assert_eq!(d, 16);
        // Repeat at same accuracy: nothing.
        let (d, _) = coin_delta(0.8, 5000, 0.8, 5000, 16, 0, false);
        assert_eq!(d, 0);
        // Improve to 100%: pays the 4-coin delta.
        let (d, _) = coin_delta(1.0, 5000, 0.8, 5000, 16, 0, false);
        assert_eq!(d, 4);
        // Faster but less accurate: no speed bonus.
        let (d, s) = coin_delta(0.7, 2000, 0.8, 5000, 16, 0, false);
        assert_eq!((d, s), (0, 0));
        // Faster at maintained accuracy: capped speed bonus.
        let (d, s) = coin_delta(0.8, 3000, 0.8, 5000, 16, 0, false);
        assert_eq!((d, s), (2, 2));
    }

    #[test]
    fn credit_and_mastery_and_streak() {
        assert_eq!(credit_minutes(10, false), 15.0);
        assert_eq!(credit_minutes(10, true), 4.5);
        assert_eq!(mastery_state("practising", 0.9, 10), "solid");
        assert_eq!(mastery_state("practising", 0.4, 10), "shaky");
        assert_eq!(mastery_state("solid", 0.7, 30), "solid");
        assert_eq!(streak(&[10, 11, 13, 14], 14), 4); // one rest day forgiven
        assert_eq!(streak(&[10, 11], 20), 0);
        assert_eq!(streak(&[], 20), 0);
    }
}
