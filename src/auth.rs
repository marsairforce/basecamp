//! Identity: Janus authenticates, Basecamp authorizes.
//!
//! Three ways in, by design:
//! - Parent/teacher/content-admin/site-admin: full Janus OIDC login
//!   (AUTH_MODE=janus), roles from the ID token `roles` claim.
//! - Student: app-local PIN on a local profile keyed by Janus `sub`.
//!   The PIN is never a Janus credential. A PIN session is
//!   low-assurance: student surfaces only, enforced here in the
//!   middleware classification, not by hiding buttons.
//! - Standalone/demo (AUTH_MODE=standalone, the default): seeded
//!   demo accounts so a fresh clone is a working app with no
//!   identity server. The kiosk needs no login in either mode.
//!
//! Adapted from Bandscope's auth.rs (same fleet OIDC pattern:
//! discovery, PKCE, EdDSA ID-token verification against JWKS,
//! back-channel logout deleting local sessions by `sid`/`sub`).

use axum::{
    Json, Router,
    extract::{Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use crate::db::Pool; // sqlx AnyPool: SQLite or Postgres, see db.rs
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

pub const SESSION_COOKIE: &str = "basecamp_session";
pub const CSRF_COOKIE: &str = "basecamp_csrf";
pub const REMEMBER_COOKIE: &str = "basecamp_remembered";
const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;
const PIN_SESSION_TTL_SECS: i64 = 12 * 3600;
const FLOW_TTL_SECS: i64 = 600;

pub const ROLE_STUDENT: &str = "student";
pub const ROLE_PARENT: &str = "parent";
pub const ROLE_TEACHER: &str = "teacher";
pub const ROLE_CONTENT: &str = "content_admin";
pub const ROLE_SITE: &str = "site_admin";
/// Scoped taxonomy admins: the Janus grant says the role, local
/// side tables (board_admin_boards / school_admin_schools) say
/// which board/school it covers. No scope rows = no reach.
pub const ROLE_BOARD: &str = "board_admin";
pub const ROLE_SCHOOL: &str = "school_admin";
pub const ALL_ROLES: [&str; 7] = [ROLE_STUDENT, ROLE_PARENT, ROLE_TEACHER, ROLE_CONTENT, ROLE_SITE, ROLE_BOARD, ROLE_SCHOOL];

/// Placeholder subs for student profiles created before their
/// Janus account exists/is linked ("create profile, link
/// later", invite placeholders). PIN login fail-closes for
/// these in Janus mode until the profile is bound to a real
/// Janus sub holding the student role.
pub fn is_placeholder_sub(sub: &str) -> bool {
    sub.starts_with("local-") || sub.starts_with("invite-") || sub.starts_with("demo-")
}

#[derive(Debug, Clone, PartialEq)]
pub enum AuthMode {
    Standalone,
    Janus,
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub issuer_url: String,
    pub internal_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub public_url: String,
    pub cookie_secure: bool,
}

fn env_trim(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().trim_end_matches('/').to_string()
}

impl AuthConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let mode = match std::env::var("AUTH_MODE").unwrap_or_else(|_| "standalone".into())
            .trim().to_ascii_lowercase().as_str()
        {
            "standalone" => AuthMode::Standalone,
            "janus" => AuthMode::Janus,
            other => anyhow::bail!("AUTH_MODE must be standalone or janus, got '{other}'"),
        };
        let issuer_url = env_trim("JANUS_ISSUER_URL");
        let internal_url = {
            let v = env_trim("JANUS_INTERNAL_URL");
            if v.is_empty() { issuer_url.clone() } else { v }
        };
        let cfg = Self {
            mode,
            issuer_url,
            internal_url,
            client_id: std::env::var("JANUS_CLIENT_ID").unwrap_or_else(|_| "basecamp".into()).trim().to_string(),
            client_secret: std::env::var("JANUS_CLIENT_SECRET").unwrap_or_default(),
            public_url: env_trim("PUBLIC_URL"),
            cookie_secure: std::env::var("COOKIE_SECURE")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false),
        };
        if cfg.mode == AuthMode::Janus {
            anyhow::ensure!(!cfg.issuer_url.is_empty(), "AUTH_MODE=janus needs JANUS_ISSUER_URL");
            anyhow::ensure!(!cfg.client_id.is_empty(), "AUTH_MODE=janus needs JANUS_CLIENT_ID");
            anyhow::ensure!(!cfg.client_secret.is_empty(), "AUTH_MODE=janus needs JANUS_CLIENT_SECRET");
            anyhow::ensure!(!cfg.public_url.is_empty(), "AUTH_MODE=janus needs PUBLIC_URL");
        }
        Ok(cfg)
    }
    fn redirect_uri(&self) -> String {
        format!("{}/auth/callback", self.public_url)
    }
}

/// Normalize Janus role spellings to our vocabulary. Only the
/// hyphenated spellings of our own two admin roles are aliased;
/// a bare "admin" is deliberately NOT site_admin — Janus grants
/// must name the exact role, so a generic admin grant elsewhere
/// cannot silently become full site control here.
pub fn normalize_roles(roles: &[String]) -> Vec<String> {
    roles.iter().map(|r| match r.as_str() {
        "content-admin" => ROLE_CONTENT.to_string(),
        "site-admin" => ROLE_SITE.to_string(),
        "board-admin" => ROLE_BOARD.to_string(),
        "school-admin" => ROLE_SCHOOL.to_string(),
        other => other.to_string(),
    }).collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct CurrentUser {
    pub sub: String,
    pub display_name: String,
    pub roles: Vec<String>,
    pub profile_id: Option<i64>,
    pub auth_method: String, // oidc|pin|demo
    /// Janus preferred_username when known (oidc sessions).
    pub username: Option<String>,
    /// Profile avatar emoji, or Janus picture URL when no profile.
    pub avatar: Option<String>,
}

impl CurrentUser {
    pub fn has(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
    pub fn has_access(&self) -> bool {
        ALL_ROLES.iter().any(|r| self.has(r))
    }
    pub fn is_pin(&self) -> bool {
        self.auth_method == "pin"
    }
}

#[derive(Clone)]
pub struct AuthState {
    pub pool: Pool,
    pub config: Arc<AuthConfig>,
    discovery: Arc<RwLock<Option<Discovery>>>,
    http: reqwest::Client,
    /// Item-signing secret, reused to HMAC-sign the remembered-
    /// device cookie so profile ids in it cannot be forged.
    secret: String,
    /// PIN attempt limiter: profile_id -> (window, count).
    pin_attempts: Arc<std::sync::Mutex<HashMap<i64, (i64, i64)>>>,
}

impl AuthState {
    pub fn new(pool: Pool, config: AuthConfig, secret: String) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            discovery: Arc::new(RwLock::new(None)),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build().expect("build Janus HTTP client"),
            pin_attempts: Arc::new(std::sync::Mutex::new(HashMap::new())),
            secret,
        }
    }
    pub fn is_janus(&self) -> bool {
        self.config.mode == AuthMode::Janus
    }
    pub fn pin_rate_ok(&self, profile_id: i64) -> bool {
        let window = now() / 60;
        let mut map = self.pin_attempts.lock().unwrap();
        let e = map.entry(profile_id).or_insert((window, 0));
        if e.0 != window { *e = (window, 0); }
        e.1 += 1;
        e.1 <= 10
    }
}

#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    #[serde(default)]
    end_session_endpoint: Option<String>,
    #[serde(skip)]
    jwks: serde_json::Value,
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Today's date as YYYY-MM-DD in UTC. (House-network app; a timezone
/// setting is a later refinement — streaks use day numbers below.)
pub fn today() -> String {
    let days = now() / 86400;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn day_number(date: &str) -> i64 {
    let parts: Vec<i64> = date.split('-').filter_map(|p| p.parse().ok()).collect();
    if parts.len() != 3 { return 0; }
    days_from_civil(parts[0], parts[1], parts[2])
}

// Howard Hinnant's civil-date algorithms; avoids a chrono dependency
// for the two conversions streaks need.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn random_token() -> String {
    let mut buf = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

fn set_cookie(name: &str, value: &str, http_only: bool, secure: bool, max_age: i64) -> String {
    let mut c = format!("{name}={value}; Path=/; SameSite=Lax; Max-Age={max_age}");
    if http_only { c.push_str("; HttpOnly"); }
    if secure { c.push_str("; Secure"); }
    c
}

/// Mint a local session + cookies. Shared by OIDC, PIN and demo.
pub async fn mint_session(
    state: &AuthState,
    sub: &str,
    profile_id: Option<i64>,
    auth_method: &str,
    roles: &[String],
    janus_sid: Option<&str>,
) -> anyhow::Result<(String, String)> {
    let token = random_token();
    let csrf = random_token();
    let ttl = if auth_method == "pin" { PIN_SESSION_TTL_SECS } else { SESSION_TTL_SECS };
    let t = now();
    sqlx::query(
        "INSERT INTO sessions (token_hash, sub, profile_id, auth_method, roles_json, \
         csrf_hash, janus_sid, created_at, expires_at, last_seen_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(hash_token(&token)).bind(sub).bind(profile_id).bind(auth_method)
    .bind(serde_json::json!(roles).to_string()).bind(hash_token(&csrf))
    .bind(janus_sid).bind(t).bind(t + ttl).bind(t)
    .execute(&state.pool).await?;
    Ok((token, csrf))
}

pub fn session_cookies(state: &AuthState, token: &str, csrf: &str, pin: bool) -> Vec<String> {
    let ttl = if pin { PIN_SESSION_TTL_SECS } else { SESSION_TTL_SECS };
    vec![
        set_cookie(SESSION_COOKIE, token, true, state.config.cookie_secure, ttl),
        set_cookie(CSRF_COOKIE, csrf, false, state.config.cookie_secure, ttl),
    ]
}

/// Remembered-device cookie: a small list of student profile ids
/// this device has legitimately seen (PIN login, parent/teacher
/// create or PIN reset), HMAC-signed with the item secret
/// (SHA-256 over payload + secret, same construction as item
/// tokens in engine.rs) and HttpOnly. The picker trusts only a
/// valid signature: an unsigned/forged/legacy cookie yields an
/// empty picker in Janus mode, so nobody can enumerate or claim
/// another family's student profile by guessing ids. Format:
/// `id,id,... . base64url(mac)` (no spaces).
pub const REMEMBER_CAP: usize = 5;

fn remember_mac(secret: &str, payload: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(
        format!("remember:{secret}.{payload}").as_bytes()))
}

pub fn sign_remember_ids(secret: &str, ids: &[i64]) -> String {
    let payload = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    format!("{payload}.{}", remember_mac(secret, &payload))
}

/// Verify a remembered-device cookie value; anything unsigned,
/// forged or malformed is an empty list (fail closed).
pub fn verify_remember_value(secret: &str, value: &str) -> Vec<i64> {
    let Some((payload, mac)) = value.rsplit_once('.') else { return vec![] };
    let expect = remember_mac(secret, payload);
    // Constant-time-ish compare; lengths are not secret.
    if mac.len() != expect.len()
        || mac.bytes().zip(expect.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0
    {
        return vec![];
    }
    let mut ids: Vec<i64> = Vec::new();
    for part in payload.split(',').filter(|p| !p.is_empty()) {
        match part.parse::<i64>() {
            Ok(id) if id > 0 => { if !ids.contains(&id) { ids.push(id); } }
            _ => return vec![],
        }
    }
    ids.truncate(REMEMBER_CAP);
    ids
}

pub fn remembered_ids(state: &AuthState, headers: &HeaderMap) -> Vec<i64> {
    cookie_value(headers, REMEMBER_COOKIE)
        .map(|v| verify_remember_value(&state.secret, &v))
        .unwrap_or_default()
}

/// Cookie adding `profile_id` to the remembered list (most recent
/// first, deduped, capped).
pub fn remember_cookie(state: &AuthState, existing: &[i64], profile_id: i64) -> String {
    let mut ids = vec![profile_id];
    for id in existing {
        if *id != profile_id && ids.len() < REMEMBER_CAP {
            ids.push(*id);
        }
    }
    set_cookie(REMEMBER_COOKIE, &sign_remember_ids(&state.secret, &ids), true,
        state.config.cookie_secure, 365 * 24 * 3600)
}

// ---------- route classification ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    Public,
    /// Any real (non-PIN) login, even with no Basecamp grant yet:
    /// invite claim must work before the admin grants the role.
    Authenticated,
    AnyRole,
    Student,
    Parent,
    Teacher,
    Content,
    /// Content read: teacher/parent browse + preview;
    /// writes stay Content (content_admin/site_admin).
    ContentRead,
    Site,
    /// Taxonomy admin: site, board, or school admin. Handlers
    /// scope-check which board/school the caller may touch.
    TaxonomyAdmin,
}

pub fn classify(method: &Method, path: &str) -> Requirement {
    if path == "/api/health" || path == "/api/me" || path.starts_with("/auth/")
        || path.starts_with("/api/kiosk/") || path == "/api/answer"
        || path == "/api/profiles/picker" || path == "/api/login/pin"
        || path == "/api/login/demo"
    {
        return Requirement::Public;
    }
    if path.starts_with("/api/student/") || path.starts_with("/api/set/") {
        return Requirement::Student;
    }
    if path.starts_with("/api/parent/") {
        return Requirement::Parent;
    }
    if path.starts_with("/api/teacher/") {
        return Requirement::Teacher;
    }
    if path == "/api/invites/claim" {
        return Requirement::Authenticated;
    }
    if path.starts_with("/api/people/") {
        // Teacher/parent people management; handlers scope-check
        // (parent only own children, teacher only own roster).
        return Requirement::AnyRole;
    }
    if path.starts_with("/api/content/") {
        // Teacher/parent read, content_admin/site_admin write.
        // Preview is a POST but read-only generation; export is
        // a GET but a write-role surface (overlay download).
        let read = (*method == Method::GET && path != "/api/content/export")
            || path.ends_with("/preview");
        return if read { Requirement::ContentRead } else { Requirement::Content };
    }
    if path.starts_with("/api/settings/") {
        // Settings (incl. the database-backend wizard) is site
        // admin only. The wizard handlers also gate themselves;
        // this rule is defense in depth so a PIN/parent session
        // is refused by the middleware before any handler runs.
        return Requirement::Site;
    }
    if path.starts_with("/api/admin/") {
        // Taxonomy admin surfaces; site-only handlers inside
        // (profiles, school years, scope assignment) re-check.
        return Requirement::TaxonomyAdmin;
    }
    Requirement::AnyRole
}

pub fn authorize(req: Requirement, user: Option<&CurrentUser>) -> Result<(), StatusCode> {
    match req {
        Requirement::Public => Ok(()),
        _ => {
            let u = user.ok_or(StatusCode::UNAUTHORIZED)?;
            if req == Requirement::Authenticated {
                if u.is_pin() { return Err(StatusCode::FORBIDDEN); }
                return Ok(());
            }
            if !u.has_access() {
                return Err(StatusCode::FORBIDDEN);
            }
            // Assurance boundary: a PIN session reaches student
            // surfaces only, whatever roles the profile holds.
            if u.is_pin() && req != Requirement::Student && req != Requirement::AnyRole {
                return Err(StatusCode::FORBIDDEN);
            }
            let ok = match req {
                Requirement::AnyRole => true,
                Requirement::Student => u.has(ROLE_STUDENT) || u.has(ROLE_SITE),
                Requirement::Parent => u.has(ROLE_PARENT) || u.has(ROLE_SITE),
                Requirement::Teacher => u.has(ROLE_TEACHER) || u.has(ROLE_SITE) || u.has(ROLE_BOARD) || u.has(ROLE_SCHOOL),
                Requirement::Content => u.has(ROLE_CONTENT) || u.has(ROLE_SITE),
                Requirement::ContentRead => u.has(ROLE_TEACHER) || u.has(ROLE_PARENT)
                    || u.has(ROLE_CONTENT) || u.has(ROLE_SITE),
                Requirement::Site => u.has(ROLE_SITE),
                Requirement::TaxonomyAdmin => u.has(ROLE_SITE) || u.has(ROLE_BOARD) || u.has(ROLE_SCHOOL),
                Requirement::Public | Requirement::Authenticated => true,
            };
            if ok { Ok(()) } else { Err(StatusCode::FORBIDDEN) }
        }
    }
}

/// CSRF double-submit applies to cookie-authenticated writes:
/// every /api/ write, plus POST /auth/logout (a cross-site form
/// must not be able to sign a parent out / bounce them through
/// Janus end-session). Back-channel logout is exempt: it is a
/// server-to-server call authenticated by the signed logout
/// token itself, and Janus has no CSRF cookie to present.
pub fn csrf_required(method: &Method, path: &str) -> bool {
    if path == "/auth/backchannel-logout" {
        return false;
    }
    method != &Method::GET && method != &Method::HEAD
        && (path.starts_with("/api/") || path == "/auth/logout")
}

async fn resolve_session(state: &AuthState, headers: &HeaderMap) -> Option<(CurrentUser, String)> {
    let token = cookie_value(headers, SESSION_COOKIE)?;
    let row: Option<(String, Option<i64>, String, String, String, i64)> = sqlx::query_as(
        "SELECT sub, profile_id, auth_method, roles_json, csrf_hash, expires_at \
         FROM sessions WHERE token_hash = $1",
    )
    .bind(hash_token(&token))
    .fetch_optional(&state.pool).await.ok()?;
    let (sub, profile_id, auth_method, roles_json, csrf_hash, expires_at) = row?;
    if expires_at <= now() {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(hash_token(&token)).execute(&state.pool).await;
        return None;
    }
    // Fail closed: a demo session minted in standalone mode must
    // never resolve once the app runs in Janus mode (mode flip
    // with a live DB must not carry demo access across).
    if state.is_janus() && auth_method == "demo" {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(hash_token(&token)).execute(&state.pool).await;
        return None;
    }
    // Local profile (by id when the session carries one, else by
    // sub). A disabled profile is the kill switch: its sessions
    // stop resolving immediately, PIN and OIDC alike.
    let profile: Option<(i64, String, String, i64)> = match profile_id {
        Some(id) => sqlx::query_as(
            "SELECT id, display_name, avatar, enabled FROM profiles WHERE id = $1",
        ).bind(id).fetch_optional(&state.pool).await.ok().flatten(),
        None => sqlx::query_as(
            "SELECT id, display_name, avatar, enabled FROM profiles WHERE janus_sub = $1",
        ).bind(&sub).fetch_optional(&state.pool).await.ok().flatten(),
    };
    if let Some((_, _, _, enabled)) = &profile {
        if *enabled == 0 {
            return None;
        }
    }
    // Janus-side record, refreshed at every OIDC login.
    let app_user: Option<(String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT username, display_name, picture, roles_json FROM app_users WHERE sub = $1",
    ).bind(&sub).fetch_optional(&state.pool).await.ok().flatten();
    // Roles at request time, by assurance level:
    // - oidc: the locally recorded Janus roles (app_users), so a
    //   grant change recorded at the user's next Janus login (or
    //   a back-channel logout) takes effect without waiting for
    //   this session to expire. No app_users row = no roles.
    // - pin: forced to [student], always. A PIN session must
    //   never inherit whatever Janus roles the profile's owner
    //   holds — the PIN proves the child, not the account.
    // - demo: the roles minted into the session row (standalone).
    let roles: Vec<String> = match auth_method.as_str() {
        "pin" => vec![ROLE_STUDENT.to_string()],
        "oidc" => app_user.as_ref()
            .map(|u| normalize_roles(
                &serde_json::from_str::<Vec<String>>(&u.3).unwrap_or_default()))
            .unwrap_or_default(),
        _ => serde_json::from_str(&roles_json).unwrap_or_default(),
    };
    let display_name = profile.as_ref().map(|p| p.1.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| app_user.as_ref().map(|u| u.1.clone()).filter(|n| !n.is_empty()))
        .unwrap_or_else(|| sub.clone());
    let username = app_user.as_ref().map(|u| u.0.clone()).filter(|n| !n.is_empty());
    let avatar = profile.as_ref().map(|p| p.2.clone()).filter(|a| !a.is_empty())
        .or_else(|| app_user.as_ref().and_then(|u| u.2.clone()).filter(|a| !a.is_empty()));
    let _ = sqlx::query("UPDATE sessions SET last_seen_at = $1 WHERE token_hash = $2")
        .bind(now()).bind(hash_token(&token)).execute(&state.pool).await;
    Some((CurrentUser {
        sub,
        display_name,
        roles,
        profile_id: profile_id.or_else(|| profile.map(|p| p.0)),
        auth_method,
        username,
        avatar,
    }, csrf_hash))
}

pub async fn auth_middleware(
    State(state): State<AuthState>,
    mut req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let resolved = resolve_session(&state, req.headers()).await;
    let user = resolved.as_ref().map(|(u, _)| u.clone());
    if let Err(status) = authorize(classify(&method, &path), user.as_ref()) {
        let msg = if status == StatusCode::UNAUTHORIZED {
            "login required"
        } else if user.as_ref().is_some_and(|u| !u.has_access()) {
            "You have not been granted access to this application yet"
        } else {
            "insufficient role"
        };
        return (status, Json(serde_json::json!({ "error": msg }))).into_response();
    }
    // CSRF double-submit for cookie-authenticated writes.
    if csrf_required(&method, &path) {
        if let Some((_, csrf_hash)) = &resolved {
            let header_token = req.headers().get("x-csrf-token")
                .and_then(|v| v.to_str().ok()).unwrap_or("");
            let cookie_token = cookie_value(req.headers(), CSRF_COOKIE).unwrap_or_default();
            if header_token.is_empty() || header_token != cookie_token
                || hash_token(header_token) != *csrf_hash
            {
                return (StatusCode::FORBIDDEN,
                    Json(serde_json::json!({ "error": "csrf check failed" }))).into_response();
            }
        }
    }
    if let Some(u) = user {
        req.extensions_mut().insert(u);
    }
    next.run(req).await
}

// ---------- OIDC (Janus mode) ----------

fn rewrite_to_internal(endpoint: &str, issuer: &str, internal: &str) -> String {
    if internal == issuer { return endpoint.to_string(); }
    match endpoint.strip_prefix(issuer) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{internal}{rest}"),
        _ => endpoint.to_string(),
    }
}

async fn discovery(state: &AuthState, force: bool) -> anyhow::Result<Discovery> {
    if !force {
        if let Some(d) = state.discovery.read().await.clone() {
            return Ok(d);
        }
    }
    let url = format!("{}/.well-known/openid-configuration", state.config.internal_url);
    let text = state.http.get(&url).send().await?.error_for_status()?.text().await?;
    let mut disc: Discovery = serde_json::from_str(&text)?;
    anyhow::ensure!(
        disc.issuer.trim_end_matches('/') == state.config.issuer_url,
        "discovery issuer mismatch: Janus says '{}', JANUS_ISSUER_URL is '{}'",
        disc.issuer, state.config.issuer_url
    );
    disc.token_endpoint = rewrite_to_internal(&disc.token_endpoint, &state.config.issuer_url, &state.config.internal_url);
    disc.jwks_uri = rewrite_to_internal(&disc.jwks_uri, &state.config.issuer_url, &state.config.internal_url);
    let jwks_text = state.http.get(&disc.jwks_uri).send().await?.error_for_status()?.text().await?;
    disc.jwks = serde_json::from_str(&jwks_text)?;
    *state.discovery.write().await = Some(disc.clone());
    Ok(disc)
}

async fn verify_with_jwks_refetch<T>(
    state: &AuthState,
    verify: impl Fn(&serde_json::Value) -> anyhow::Result<T>,
) -> Result<T, (bool, anyhow::Error)> {
    let disc = discovery(state, false).await.map_err(|e| (true, e))?;
    match verify(&disc.jwks) {
        Ok(v) => Ok(v),
        Err(first) if first.to_string() == "unknown kid" => {
            let fresh = discovery(state, true).await.map_err(|e| (true, e))?;
            verify(&fresh.jwks).map_err(|_| (false, first))
        }
        Err(e) => Err((false, e)),
    }
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Claims {
    iss: String,
    sub: String,
    aud: String,
    exp: i64,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    sid: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    colour: Option<String>,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

fn verify_signed_claims(token: &str, jwks: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    let parts: Vec<&str> = token.split('.').collect();
    anyhow::ensure!(parts.len() == 3, "malformed JWT");
    let header: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0])?)?;
    anyhow::ensure!(header["alg"] == "EdDSA", "unexpected alg");
    let kid = header["kid"].as_str().unwrap_or("");
    let key = jwks["keys"].as_array()
        .and_then(|keys| keys.iter().find(|k| k["kid"].as_str() == Some(kid)))
        .ok_or_else(|| anyhow::anyhow!("unknown kid"))?;
    anyhow::ensure!(key["kty"] == "OKP" && key["crv"] == "Ed25519", "unexpected key type");
    let x = key["x"].as_str().ok_or_else(|| anyhow::anyhow!("key has no x"))?;
    let key_bytes: [u8; 32] = URL_SAFE_NO_PAD.decode(x)?.try_into()
        .map_err(|_| anyhow::anyhow!("bad key length"))?;
    let verifying = VerifyingKey::from_bytes(&key_bytes)?;
    let sig_bytes: [u8; 64] = URL_SAFE_NO_PAD.decode(parts[2])?.try_into()
        .map_err(|_| anyhow::anyhow!("bad signature length"))?;
    verifying.verify_strict(
        format!("{}.{}", parts[0], parts[1]).as_bytes(),
        &Signature::from_bytes(&sig_bytes),
    )?;
    Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1])?)?)
}

fn check_iss_aud_exp(claims: &serde_json::Value, issuer: &str, audience: &str, at: i64)
    -> anyhow::Result<()>
{
    anyhow::ensure!(
        claims["iss"].as_str().map(|s| s.trim_end_matches('/')) == Some(issuer),
        "issuer mismatch");
    anyhow::ensure!(claims["aud"].as_str() == Some(audience), "audience mismatch");
    anyhow::ensure!(claims["exp"].as_i64().unwrap_or(0) > at, "token expired");
    Ok(())
}

pub fn verify_id_token(token: &str, jwks: &serde_json::Value, issuer: &str,
    audience: &str, nonce: &str, at: i64) -> anyhow::Result<serde_json::Value>
{
    let claims = verify_signed_claims(token, jwks)?;
    check_iss_aud_exp(&claims, issuer, audience, at)?;
    anyhow::ensure!(claims["nonce"].as_str() == Some(nonce), "nonce mismatch");
    anyhow::ensure!(claims["sub"].as_str().is_some_and(|s| !s.is_empty()), "no subject");
    Ok(claims)
}

pub const BACKCHANNEL_LOGOUT_EVENT: &str =
    "http://schemas.openid.net/event/backchannel-logout";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogoutRequest {
    pub sid: Option<String>,
    pub sub: Option<String>,
}

pub fn verify_logout_token(token: &str, jwks: &serde_json::Value, issuer: &str,
    audience: &str, at: i64) -> anyhow::Result<LogoutRequest>
{
    let claims = verify_signed_claims(token, jwks)?;
    check_iss_aud_exp(&claims, issuer, audience, at)?;
    anyhow::ensure!(claims.get("nonce").is_none(), "logout token must not carry a nonce");
    anyhow::ensure!(
        claims["events"].as_object()
            .is_some_and(|e| e.contains_key(BACKCHANNEL_LOGOUT_EVENT)),
        "missing backchannel-logout event");
    let claim = |name: &str| -> anyhow::Result<Option<String>> {
        match claims.get(name) {
            None => Ok(None),
            Some(v) => v.as_str().filter(|s| !s.is_empty())
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| anyhow::anyhow!("{name} is not a non-empty string")),
        }
    };
    let sid = claim("sid")?;
    let sub = claim("sub")?;
    anyhow::ensure!(sid.is_some() || sub.is_some(), "logout token has neither sid nor sub");
    Ok(LogoutRequest { sid, sub })
}

/// Escape reflected input before it lands in an HTML page
/// (Janus `error` param, token-endpoint body, ...). Those strings
/// are attacker-influencable; never interpolate them raw.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn html_error(message: &str) -> Response {
    let message = html_escape(message);
    (StatusCode::BAD_REQUEST, axum::response::Html(format!(
        "<!doctype html><html><head><meta charset=utf-8><title>Login failed</title></head>\
         <body style=\"font-family:system-ui;background:#0b0f16;color:#e2e8f0;padding:3rem\">\
         <h1>Login failed</h1><p>{message}</p><p><a href=\"/\" style=\"color:#f59e0b\">Back to Basecamp</a></p></body></html>"
    ))).into_response()
}

async fn login(State(state): State<AuthState>) -> Response {
    if !state.is_janus() {
        return Redirect::to("/").into_response();
    }
    let disc = match discovery(&state, false).await {
        Ok(d) => d,
        Err(e) => return html_error(&format!("Cannot reach Janus: {e}")),
    };
    let flow_state = random_token();
    let nonce = random_token();
    let verifier = random_token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let t = now();
    let _ = sqlx::query("DELETE FROM auth_flows WHERE expires_at <= $1")
        .bind(t).execute(&state.pool).await;
    if let Err(e) = sqlx::query(
        "INSERT INTO auth_flows (state_hash, nonce, code_verifier, created_at, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    ).bind(hash_token(&flow_state)).bind(&nonce).bind(&verifier).bind(t)
    .bind(t + FLOW_TTL_SECS).execute(&state.pool).await
    {
        return html_error(&format!("Could not start login: {e}"));
    }
    let url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}\
         &code_challenge={}&code_challenge_method=S256",
        disc.authorization_endpoint, pct(&state.config.client_id),
        pct(&state.config.redirect_uri()), pct("openid profile email"),
        pct(&flow_state), pct(&nonce), pct(&challenge),
    );
    Redirect::to(&url).into_response()
}

async fn callback(State(state): State<AuthState>,
    Query(params): Query<HashMap<String, String>>) -> Response
{
    if !state.is_janus() {
        return Redirect::to("/").into_response();
    }
    if let Some(err) = params.get("error") {
        return html_error(&format!("Janus refused the login ({err})."));
    }
    let (Some(code), Some(flow_state)) = (params.get("code"), params.get("state")) else {
        return html_error("Missing code or state.");
    };
    let flow: Option<(String, String, i64)> = sqlx::query_as(
        "DELETE FROM auth_flows WHERE state_hash = $1 RETURNING nonce, code_verifier, expires_at",
    ).bind(hash_token(flow_state)).fetch_optional(&state.pool).await.ok().flatten();
    let Some((nonce, verifier, expires_at)) = flow else {
        return html_error("Login session expired or already used. Try again.");
    };
    if expires_at <= now() {
        return html_error("Login session expired. Try again.");
    }
    let disc = match discovery(&state, false).await {
        Ok(d) => d,
        Err(e) => return html_error(&format!("Cannot reach Janus: {e}")),
    };
    let body = format!("grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
        pct(code), pct(&state.config.redirect_uri()), pct(&verifier));
    let basic = base64::engine::general_purpose::STANDARD.encode(
        format!("{}:{}", state.config.client_id, state.config.client_secret));
    let token_json: serde_json::Value = match state.http.post(&disc.token_endpoint)
        .header(header::AUTHORIZATION, format!("Basic {basic}"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body).send().await
    {
        Ok(r) if r.status().is_success() => match r.text().await {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => return html_error(&format!("Bad token response: {e}")),
            },
            Err(e) => return html_error(&format!("Bad token response: {e}")),
        },
        Ok(r) => {
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            return html_error(&format!("Token exchange failed ({status}): {text}"));
        }
        Err(e) => return html_error(&format!("Cannot reach Janus token endpoint: {e}")),
    };
    let Some(id_token) = token_json["id_token"].as_str() else {
        return html_error("Token response had no id_token.");
    };
    let claims = match verify_with_jwks_refetch(&state, |jwks| {
        verify_id_token(id_token, jwks, &state.config.issuer_url,
            &state.config.client_id, &nonce, now())
    }).await {
        Ok(c) => c,
        Err((_, e)) => return html_error(&format!("ID token rejected: {e}")),
    };
    let claims: Claims = match serde_json::from_value(claims) {
        Ok(c) => c,
        Err(e) => return html_error(&format!("Unusable claims: {e}")),
    };
    let username = claims.preferred_username.clone().unwrap_or_default();
    let display_name = claims.name.clone().filter(|n| !n.is_empty())
        .unwrap_or_else(|| username.clone());
    let roles = normalize_roles(&claims.roles);
    let t = now();
    // Existing local profile, if any. A disabled profile refuses
    // the login outright (the kill switch covers OIDC too, not
    // just PIN), before anything is written or minted.
    let existing: Option<(i64, String, Option<String>, i64)> = match sqlx::query_as(
        "SELECT id, kind, pin_hash, enabled FROM profiles WHERE janus_sub = $1",
    ).bind(&claims.sub).fetch_optional(&state.pool).await {
        Ok(v) => v,
        Err(e) => return html_error(&format!("Could not load your profile: {e}")),
    };
    if let Some((_, _, _, enabled)) = &existing {
        if *enabled == 0 {
            return html_error("This profile is turned off. Ask a parent or administrator.");
        }
    }
    // Upsert errors propagate: never mint a session on top of a
    // failed write (roles/display would silently go stale).
    if let Err(e) = sqlx::query(
        "INSERT INTO app_users (sub, username, display_name, picture, colour, roles_json, \
         first_seen_at, last_login_at, email, email_verified) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT(sub) DO UPDATE SET username = excluded.username, \
           display_name = excluded.display_name, picture = excluded.picture, \
           colour = excluded.colour, roles_json = excluded.roles_json, \
           last_login_at = excluded.last_login_at, \
           email = excluded.email, email_verified = excluded.email_verified",
    ).bind(&claims.sub).bind(&username).bind(&display_name).bind(&claims.picture)
    .bind(claims.colour.clone().unwrap_or_else(|| "#f59e0b".into()))
    .bind(serde_json::json!(roles).to_string()).bind(t).bind(t)
    .bind(claims.email.clone().unwrap_or_default().to_lowercase())
    .bind(if claims.email_verified == Some(true) { 1i64 } else { 0 })
    .execute(&state.pool).await
    {
        return html_error(&format!("Could not record your login: {e}"));
    }
    // Local profile side table. Display name is set only on
    // insert: a parent-set name (create-student) must not be
    // overwritten by whatever Janus sends on the next login.
    // Kind follows the highest-priority current role, with one
    // guard: a student profile carrying a PIN stays `student`
    // even if the account also gains parent/teacher/etc. roles —
    // flipping kind would orphan the PIN login and the child's
    // mastery/coins. (Roles for authorization come from
    // app_users at request time, not from kind.)
    let kind = [ROLE_SITE, ROLE_BOARD, ROLE_SCHOOL, ROLE_CONTENT, ROLE_TEACHER, ROLE_PARENT, ROLE_STUDENT]
        .iter().find(|r| roles.iter().any(|x| x == *r)).copied().unwrap_or(ROLE_STUDENT);
    let profile_id: Option<i64> = match &existing {
        Some((id, existing_kind, pin_hash, _)) => {
            let keep_student = existing_kind == ROLE_STUDENT && pin_hash.is_some();
            if !keep_student && existing_kind != kind {
                if let Err(e) = sqlx::query(
                    "UPDATE profiles SET kind = $1 WHERE id = $2",
                ).bind(kind).bind(id).execute(&state.pool).await {
                    return html_error(&format!("Could not update your profile: {e}"));
                }
            }
            Some(*id)
        }
        None => {
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO profiles (janus_sub, display_name, kind, created_at) \
                 VALUES ($1, $2, $3, $4) RETURNING id",
            ).bind(&claims.sub).bind(&display_name).bind(kind).bind(t)
            .fetch_one(&state.pool).await;
            match inserted {
                Ok(id) => Some(id),
                Err(e) => return html_error(&format!("Could not create your profile: {e}")),
            }
        }
    };
    // Invite auto-claim: pending invites naming this verified
    // email or this username bind now (token claim is the other
    // path, for email mismatch). Best-effort: a claim failure
    // must not block the login itself.
    crate::people::claim_pending_scopes(&state.pool, &claims.sub, &username).await;
    let _ = crate::people::claim_matching_invites(&state.pool, &claims.sub,
        &username, claims.email.as_deref().unwrap_or(""),
        claims.email_verified == Some(true)).await;
    let janus_sid = claims.sid.clone().filter(|s| !s.is_empty());
    let (token, csrf) = match mint_session(&state, &claims.sub, profile_id, "oidc",
        &roles, janus_sid.as_deref()).await
    {
        Ok(v) => v,
        Err(e) => return html_error(&format!("Could not create session: {e}")),
    };
    let mut resp = Redirect::to("/").into_response();
    for c in session_cookies(&state, &token, &csrf, false) {
        resp.headers_mut().append(header::SET_COOKIE, c.parse().unwrap());
    }
    resp
}

async fn logout(State(state): State<AuthState>, headers: HeaderMap) -> Response {
    // Only an OIDC session has a Janus session to end. PIN and
    // demo logouts are local: bouncing a child (or a standalone
    // demo user) through Janus end-session would sign out
    // whoever's Janus session the shared browser holds.
    let mut auth_method = String::new();
    if let Some(token) = cookie_value(&headers, SESSION_COOKIE) {
        let row: Option<String> = sqlx::query_scalar(
            "DELETE FROM sessions WHERE token_hash = $1 RETURNING auth_method",
        ).bind(hash_token(&token)).fetch_optional(&state.pool).await.ok().flatten();
        auth_method = row.unwrap_or_default();
    }
    let target = if state.is_janus() && auth_method == "oidc" {
        match discovery(&state, false).await {
            Ok(disc) => {
                let end = disc.end_session_endpoint
                    .unwrap_or_else(|| format!("{}/logout", state.config.issuer_url));
                format!("{}?client_id={}&post_logout_redirect_uri={}", end,
                    pct(&state.config.client_id),
                    pct(&format!("{}/", state.config.public_url)))
            }
            Err(_) => "/".to_string(),
        }
    } else {
        "/".to_string()
    };
    let mut resp = Json(serde_json::json!({ "ok": true, "redirect": target })).into_response();
    for name in [SESSION_COOKIE, CSRF_COOKIE] {
        resp.headers_mut().append(header::SET_COOKIE,
            set_cookie(name, "", name == SESSION_COOKIE, state.config.cookie_secure, 0)
                .parse().unwrap());
    }
    resp
}

fn form_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

async fn backchannel_logout(State(state): State<AuthState>, body: axum::body::Bytes) -> Response {
    let respond = |status: StatusCode, error: Option<&str>| {
        let body = match error {
            Some(e) => serde_json::json!({ "error": e }),
            None => serde_json::json!({ "ok": true }),
        };
        let mut resp = (status, Json(body)).into_response();
        resp.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        resp
    };
    if !state.is_janus() {
        return respond(StatusCode::NOT_FOUND, Some("not found"));
    }
    let text = String::from_utf8_lossy(&body);
    let token = text.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (form_decode(k)? == "logout_token").then(|| form_decode(v)).flatten()
            .filter(|v| !v.is_empty())
    });
    let Some(token) = token else {
        return respond(StatusCode::BAD_REQUEST, Some("missing logout_token"));
    };
    let request = match verify_with_jwks_refetch(&state, |jwks| {
        verify_logout_token(&token, jwks, &state.config.issuer_url,
            &state.config.client_id, now())
    }).await {
        Ok(r) => r,
        Err((true, _)) => return respond(StatusCode::BAD_GATEWAY, Some("cannot verify logout token")),
        Err((false, _)) => return respond(StatusCode::BAD_REQUEST, Some("invalid logout token")),
    };
    // Delete exactly the sessions named: sid+sub, sid only, or sub only.
    let result = match (&request.sid, &request.sub) {
        (Some(sid), Some(sub)) => sqlx::query(
            "DELETE FROM sessions WHERE janus_sid = $1 AND sub = $2")
            .bind(sid).bind(sub).execute(&state.pool).await,
        (Some(sid), None) => sqlx::query("DELETE FROM sessions WHERE janus_sid = $1")
            .bind(sid).execute(&state.pool).await,
        (None, Some(sub)) => sqlx::query("DELETE FROM sessions WHERE sub = $1")
            .bind(sub).execute(&state.pool).await,
        (None, None) => unreachable!(),
    };
    let deleted = match result {
        Ok(r) => r.rows_affected(),
        Err(_) => return respond(StatusCode::BAD_GATEWAY, Some("could not delete sessions")),
    };
    // A verified logout for this sub also kills the student's
    // PIN sessions: if Janus ended the account's session (grant
    // revoked, password reset, admin action), the low-assurance
    // PIN session on some remembered device must not outlive it.
    // (Sid-only tokens name no sub, so there is nothing to match.)
    let mut pin_deleted = 0u64;
    if let Some(sub) = &request.sub {
        match sqlx::query(
            "DELETE FROM sessions WHERE sub = $1 AND auth_method = 'pin'",
        ).bind(sub).execute(&state.pool).await {
            Ok(r) => pin_deleted = r.rows_affected(),
            Err(_) => return respond(StatusCode::BAD_GATEWAY, Some("could not delete sessions")),
        }
    }
    eprintln!(
        "auth: backchannel logout deleted {deleted} session(s), {pin_deleted} PIN session(s)"
    );
    respond(StatusCode::OK, None)
}

async fn me(State(state): State<AuthState>, req: Request) -> Json<serde_json::Value> {
    let user = req.extensions().get::<CurrentUser>().cloned();
    Json(serde_json::json!({
        "app_name": "Marsairforce's Basecamp",
        "mode": if state.is_janus() { "janus" } else { "standalone" },
        "issuer_url": if state.is_janus() {
            serde_json::Value::String(state.config.issuer_url.clone())
        } else { serde_json::Value::Null },
        "has_access": user.as_ref().is_some_and(|u| u.has_access()),
        "roles": user.as_ref().map(|u| u.roles.clone()).unwrap_or_default(),
        "user": user,
    }))
}

pub fn auth_routes() -> Router<AuthState> {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", post(logout))
        .route("/auth/backchannel-logout", post(backchannel_logout))
        .route("/api/me", get(me))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(roles: &[&str], method: &str) -> CurrentUser {
        CurrentUser {
            sub: "s".into(), display_name: "S".into(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            profile_id: Some(1), auth_method: method.into(),
            username: None, avatar: None,
        }
    }

    #[test]
    fn access_matrix_classification() {
        // Anonymous: kiosk + answer + picker only.
        assert!(authorize(Requirement::Public, None).is_ok());
        assert!(authorize(Requirement::Student, None).is_err());
        // No-grant Janus user: signed in, nothing granted.
        let nog = user(&[], "oidc");
        assert!(authorize(Requirement::AnyRole, Some(&nog)).is_err());
        // PIN session: student surfaces only, even if profile had more.
        let pin = user(&["student", "parent"], "pin");
        assert!(authorize(Requirement::Student, Some(&pin)).is_ok());
        assert!(authorize(Requirement::Parent, Some(&pin)).is_err());
        assert!(authorize(Requirement::Site, Some(&pin)).is_err());
        // Parent/teacher separation.
        let parent = user(&["parent"], "oidc");
        assert!(authorize(Requirement::Parent, Some(&parent)).is_ok());
        assert!(authorize(Requirement::Teacher, Some(&parent)).is_err());
        assert_eq!(classify(&Method::GET, "/api/kiosk/skills"), Requirement::Public);
        assert_eq!(classify(&Method::POST, "/api/set/complete"), Requirement::Student);
        assert_eq!(classify(&Method::GET, "/api/parent/children"), Requirement::Parent);
    }

    #[test]
    fn content_read_write_matrix() {
        let teacher = user(&["teacher"], "oidc");
        let parent = user(&["parent"], "oidc");
        let content = user(&["content_admin"], "oidc");
        let student = user(&["student"], "oidc");
        let pin = user(&["student", "teacher"], "pin");
        // Browse + preview: teacher/parent read.
        for u in [&teacher, &parent, &content] {
            assert!(authorize(classify(&Method::GET, "/api/content/skills"), Some(u)).is_ok());
            assert!(authorize(classify(&Method::POST, "/api/content/skills/x/preview"), Some(u)).is_ok());
        }
        // Writes: content_admin/site only.
        for u in [&teacher, &parent, &student, &pin] {
            assert!(authorize(classify(&Method::POST, "/api/content/skills"), Some(u)).is_err());
            assert!(authorize(classify(&Method::PUT, "/api/content/skills/x"), Some(u)).is_err());
            assert!(authorize(classify(&Method::POST, "/api/content/words"), Some(u)).is_err());
            assert!(authorize(classify(&Method::GET, "/api/content/export"), Some(u)).is_err());
        }
        assert!(authorize(classify(&Method::POST, "/api/content/skills"), Some(&content)).is_ok());
        // Student/PIN never read content either.
        assert!(authorize(classify(&Method::GET, "/api/content/skills"), Some(&student)).is_err());
        assert!(authorize(classify(&Method::GET, "/api/content/skills"), Some(&pin)).is_err());
    }

    #[test]
    fn normalize_roles_no_bare_admin_alias() {
        let roles = normalize_roles(&[
            "admin".into(), "site-admin".into(), "content-admin".into(),
            "student".into(), "parent".into(),
        ]);
        assert_eq!(roles, vec!["admin", "site_admin", "content_admin", "student", "parent"]);
        // "admin" alone grants nothing here.
        assert!(!user(&["admin"], "oidc").has_access());
    }

    #[test]
    fn classify_settings_is_site_only() {
        assert_eq!(classify(&Method::GET, "/api/settings/backend"), Requirement::Site);
        assert_eq!(classify(&Method::POST, "/api/settings/backend/migrate"), Requirement::Site);
        let pin = user(&["student"], "pin");
        assert!(authorize(Requirement::Site, Some(&pin)).is_err());
        let parent = user(&["parent"], "oidc");
        assert!(authorize(classify(&Method::GET, "/api/settings/backend"), Some(&parent)).is_err());
    }

    #[test]
    fn remember_cookie_sign_verify() {
        let v = sign_remember_ids("s3cret", &[3, 1, 2]);
        assert_eq!(verify_remember_value("s3cret", &v), vec![3, 1, 2]);
        // Wrong secret, forged id, unsigned legacy value, garbage.
        assert!(verify_remember_value("other", &v).is_empty());
        assert!(verify_remember_value("s3cret", &v.replacen('3', "9", 1)).is_empty());
        assert!(verify_remember_value("s3cret", "3").is_empty());
        assert!(verify_remember_value("s3cret", "3,1,2").is_empty());
        assert!(verify_remember_value("s3cret", "").is_empty());
        assert!(verify_remember_value("s3cret", "x.y").is_empty());
        // Dedupe + cap on verify.
        let dup = sign_remember_ids("s3cret", &[1, 1, 2, 3, 4, 5, 6]);
        assert_eq!(verify_remember_value("s3cret", &dup), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn html_escape_reflected_input() {
        assert_eq!(
            html_escape("<script>alert(\"x\")</script> & 'y'"),
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;y&#39;"
        );
        assert_eq!(html_escape("plain"), "plain");
    }

    #[test]
    fn logout_csrf_classification() {
        assert!(csrf_required(&Method::POST, "/auth/logout"));
        assert!(!csrf_required(&Method::POST, "/auth/backchannel-logout"));
        assert!(!csrf_required(&Method::GET, "/auth/logout"));
        assert!(csrf_required(&Method::POST, "/api/parent/goals"));
        assert!(!csrf_required(&Method::GET, "/api/parent/children"));
    }

    #[test]
    fn date_roundtrip() {
        assert_eq!(today().len(), 10);
        assert_eq!(day_number("1970-01-01"), 0);
        assert_eq!(day_number("2026-12-23") - day_number("2026-12-22"), 1);
    }
}
