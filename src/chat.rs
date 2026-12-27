//! Practice chat ("dad chat"): adult-initiated 1:1 typing/reading
//! practice inside Basecamp's walled garden. NOT a chat app:
//! no directory, no student initiation, no external contacts,
//! and NO persistence — rooms live in memory only and vanish
//! on hangup/decline/expiry. Nothing is written to the database
//! (not even metadata; duration/WPM summary is computed live
//! and shown at hangup, then gone).

use crate::{err, AppState};
use crate::auth::{self, CurrentUser};
use axum::{
    extract::{Extension, Path, State, ws::{Message, WebSocket, WebSocketUpgrade}},
    http::StatusCode,
    response::Response,
    Json,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

const MAX_LINE: usize = 500;
const RING_SECS: i64 = 120;
const MAX_ROOM_SECS: i64 = 2 * 60 * 60;

#[derive(Clone, Debug)]
pub struct Participant {
    pub key: String, // "sub:<sub>" adult, "student:<profile_id>"
    pub sub: String,
    pub profile_id: Option<i64>,
    pub name: String,
    pub avatar: String,
    pub is_student: bool,
}

#[derive(Clone, PartialEq, Debug)]
enum RoomState { Ringing, Active, Ended }

struct Room {
    id: String,
    participants: [Participant; 2],
    initiator_key: String,
    supervisor_key: Option<String>, // teacher who paired two students
    state: RoomState,
    created_at: i64,
    answered_at: i64,
    tx: broadcast::Sender<String>,
    compose: HashMap<String, String>,
    chars: HashMap<String, usize>,
    answered_by: Vec<String>,
}

#[derive(Clone, Default)]
pub struct ChatState {
    rooms: Arc<Mutex<HashMap<String, Room>>>,
}

impl ChatState {
    fn prune(&self) {
        let now = auth::now();
        self.rooms.lock().unwrap().retain(|_, r| {
            r.state != RoomState::Ended
                && !(r.state == RoomState::Ringing && now - r.created_at > RING_SECS)
                && now - r.created_at < MAX_ROOM_SECS
        });
    }
}

fn participant_key(user: &CurrentUser) -> String {
    if user.is_pin() {
        format!("student:{}", user.profile_id.unwrap_or(0))
    } else {
        format!("sub:{}", user.sub)
    }
}

fn matches(p: &Participant, user: &CurrentUser) -> bool {
    if user.is_pin() {
        p.profile_id.is_some() && p.profile_id == user.profile_id
    } else {
        // Adult participant by sub; student participant also
        // matches their own Janus login (not just PIN).
        p.sub == user.sub && !p.sub.is_empty()
    }
}

fn room_json(r: &Room, user: &CurrentUser) -> serde_json::Value {
    let me = r.participants.iter().find(|p| matches(p, user));
    let other = r.participants.iter().find(|p| !matches(p, user));
    serde_json::json!({
        "id": r.id,
        "state": match r.state { RoomState::Ringing => "ringing", RoomState::Active => "active", RoomState::Ended => "ended" },
        "me": me.map(|p| serde_json::json!({"key": p.key, "name": p.name, "avatar": p.avatar, "is_student": p.is_student})),
        "other": other.map(|p| serde_json::json!({"key": p.key, "name": p.name, "avatar": p.avatar, "is_student": p.is_student})),
        "i_initiated": me.map(|p| p.key == r.initiator_key).unwrap_or(false),
        "i_supervise": r.supervisor_key.as_deref() == Some(participant_key(user).as_str()),
        "created_at": r.created_at,
        "persisted": false,
    })
}

async fn student_participant(st: &AppState, student_id: i64)
    -> Result<Participant, (StatusCode, Json<serde_json::Value>)>
{
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT janus_sub, display_name, avatar FROM profiles \
         WHERE id = $1 AND kind = 'student' AND enabled = 1",
    ).bind(student_id).fetch_optional(&st.pool).await.ok().flatten();
    let (sub, name, avatar) = row.ok_or_else(|| err(StatusCode::NOT_FOUND, "student not found"))?;
    Ok(Participant {
        key: format!("student:{student_id}"), sub,
        profile_id: Some(student_id), name, avatar, is_student: true,
    })
}

async fn adult_can_reach(st: &AppState, user: &CurrentUser, student_id: i64) -> bool {
    if user.has(auth::ROLE_SITE) { return true; }
    if user.has(auth::ROLE_PARENT) {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM parent_links WHERE parent_sub = $1 AND student_id = $2",
        ).bind(&user.sub).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
        if n > 0 { return true; }
    }
    if user.has(auth::ROLE_TEACHER) {
        let n: i64 = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM teacher_links WHERE teacher_sub = $1 AND student_id = $2) \
             + (SELECT COUNT(*) FROM classroom_students cs JOIN classrooms c ON c.id = cs.classroom_id \
                WHERE c.teacher_sub = $1 AND cs.student_id = $2)",
        ).bind(&user.sub).bind(student_id).fetch_one(&st.pool).await.unwrap_or(0);
        if n > 0 { return true; }
    }
    false
}

fn make_room(st: &AppState, a: Participant, b: Participant,
             initiator_key: String, supervisor_key: Option<String>) -> String {
    st.chat.prune();
    let id = auth::random_token()[..16].to_string();
    let (tx, _) = broadcast::channel(256);
    let room = Room {
        id: id.clone(), participants: [a, b], initiator_key, supervisor_key,
        state: RoomState::Ringing, created_at: auth::now(), answered_at: 0,
        tx, compose: HashMap::new(), chars: HashMap::new(), answered_by: Vec::new(),
    };
    st.chat.rooms.lock().unwrap().insert(id.clone(), room);
    id
}

#[derive(Deserialize)]
pub struct StartReq { student_id: i64 }

pub async fn start(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                   Json(req): Json<StartReq>) -> crate::ApiResult {
    if user.is_pin() || !(user.has(auth::ROLE_PARENT) || user.has(auth::ROLE_TEACHER)
        || user.has(auth::ROLE_SITE)) {
        return Err(err(StatusCode::FORBIDDEN, "only a parent or teacher can start a practice chat"));
    }
    if !adult_can_reach(&st, &user, req.student_id).await {
        return Err(err(StatusCode::FORBIDDEN, "that student is not linked to you"));
    }
    let student = student_participant(&st, req.student_id).await?;
    let adult = Participant {
        key: participant_key(&user), sub: user.sub.clone(), profile_id: None,
        name: user.display_name.clone(),
        avatar: user.avatar.clone().unwrap_or_else(|| "🧑".into()), is_student: false,
    };
    let id = make_room(&st, adult, student, participant_key(&user), None);
    let rooms = st.chat.rooms.lock().unwrap();
    Ok(Json(room_json(rooms.get(&id).unwrap(), &user)))
}

#[derive(Deserialize)]
pub struct PairReq { classroom_id: i64, student_a: i64, student_b: i64 }

pub async fn pair(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                  Json(req): Json<PairReq>) -> crate::ApiResult {
    if user.is_pin() || !(user.has(auth::ROLE_TEACHER) || user.has(auth::ROLE_SITE)) {
        return Err(err(StatusCode::FORBIDDEN, "only a teacher can pair two students"));
    }
    if req.student_a == req.student_b {
        return Err(err(StatusCode::BAD_REQUEST, "pick two different students"));
    }
    let owner: Option<String> = sqlx::query_scalar(
        "SELECT teacher_sub FROM classrooms WHERE id = $1 AND status = 'active'",
    ).bind(req.classroom_id).fetch_optional(&st.pool).await.ok().flatten();
    match owner {
        Some(t) if t == user.sub || user.has(auth::ROLE_SITE) => {}
        _ => return Err(err(StatusCode::FORBIDDEN, "that is not your active classroom")),
    }
    for sid in [req.student_a, req.student_b] {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM classroom_students WHERE classroom_id = $1 AND student_id = $2",
        ).bind(req.classroom_id).bind(sid).fetch_one(&st.pool).await.unwrap_or(0);
        if n == 0 {
            return Err(err(StatusCode::FORBIDDEN, "both students must be in that classroom"));
        }
    }
    let a = student_participant(&st, req.student_a).await?;
    let b = student_participant(&st, req.student_b).await?;
    let id = make_room(&st, a, b, participant_key(&user), Some(participant_key(&user)));
    let rooms = st.chat.rooms.lock().unwrap();
    Ok(Json(room_json(rooms.get(&id).unwrap(), &user)))
}

/// Ringing/active rooms for the caller (incoming call poll).
pub async fn incoming(State(st): State<AppState>, Extension(user): Extension<CurrentUser>)
    -> crate::ApiResult
{
    st.chat.prune();
    let rooms = st.chat.rooms.lock().unwrap();
    let list: Vec<_> = rooms.values()
        .filter(|r| r.participants.iter().any(|p| matches(p, &user))
            || r.supervisor_key.as_deref() == Some(participant_key(&user).as_str()))
        .map(|r| room_json(r, &user)).collect();
    Ok(Json(serde_json::json!({ "rooms": list })))
}

fn summary(r: &Room) -> serde_json::Value {
    let secs = if r.answered_at > 0 { (auth::now() - r.answered_at).max(1) } else { 0 };
    let per: Vec<_> = r.participants.iter().map(|p| {
        let chars = *r.chars.get(&p.key).unwrap_or(&0) as f64;
        let wpm = if secs > 0 { (chars / 5.0) / (secs as f64 / 60.0) } else { 0.0 };
        serde_json::json!({"key": p.key, "name": p.name, "is_student": p.is_student,
            "chars": chars as i64, "wpm": (wpm * 10.0).round() / 10.0})
    }).collect();
    serde_json::json!({"duration_secs": secs, "participants": per, "persisted": false})
}

fn broadcast(r: &Room, v: serde_json::Value) {
    let _ = r.tx.send(v.to_string());
}

#[derive(Deserialize)]
pub struct ActionReq { action: String } // answer|decline|hangup

pub async fn action(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                    Path(id): Path<String>, Json(req): Json<ActionReq>) -> crate::ApiResult {
    st.chat.prune();
    let mut rooms = st.chat.rooms.lock().unwrap();
    let r = rooms.get_mut(&id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "practice chat not found (it may have ended)"))?;
    let me = r.participants.iter().find(|p| matches(p, &user)).cloned();
    let supervises = r.supervisor_key.as_deref() == Some(participant_key(&user).as_str());
    if me.is_none() && !supervises {
        return Err(err(StatusCode::FORBIDDEN, "you are not in this practice chat"));
    }
    match req.action.as_str() {
        "answer" => {
            let me = me.ok_or_else(|| err(StatusCode::FORBIDDEN, "supervisor cannot answer"))?;
            if !r.answered_by.contains(&me.key) { r.answered_by.push(me.key.clone()); }
            // Adult-initiated: student answering activates. Paired:
            // both students answer. Initiator counts as present.
            let needed: Vec<&Participant> = r.participants.iter()
                .filter(|p| p.key != r.initiator_key).collect();
            if needed.iter().all(|p| r.answered_by.contains(&p.key)) {
                r.state = RoomState::Active;
                if r.answered_at == 0 { r.answered_at = auth::now(); }
            }
            broadcast(r, serde_json::json!({"kind":"state","state":
                if r.state == RoomState::Active {"active"} else {"ringing"},
                "by": me.key}));
        }
        "decline" | "hangup" => {
            let s = summary(r);
            broadcast(r, serde_json::json!({"kind":"ended","reason":req.action,"summary":s}));
            r.state = RoomState::Ended;
            r.compose.clear();
            let out = serde_json::json!({"ok": true, "summary": s});
            rooms.remove(&id); // ephemeral: gone, nothing persisted
            return Ok(Json(out));
        }
        _ => return Err(err(StatusCode::BAD_REQUEST, "unknown action")),
    }
    Ok(Json(room_json(r, &user)))
}

/// WebSocket: live keystroke stream. Client sends
/// {"kind":"key","text":"a"} / {"kind":"backspace"} /
/// {"kind":"line","text":"..."} (Enter commits). Server relays
/// with sender key + current compose snapshot.
pub async fn ws(State(st): State<AppState>, Extension(user): Extension<CurrentUser>,
                Path(id): Path<String>, upgrade: WebSocketUpgrade) -> Response {
    st.chat.prune();
    let (rx, me_key) = {
        let rooms = st.chat.rooms.lock().unwrap();
        match rooms.get(&id) {
            Some(r) => match r.participants.iter().find(|p| matches(p, &user)) {
                Some(p) => (r.tx.subscribe(), p.key.clone()),
                None => return err(StatusCode::FORBIDDEN, "you are not in this practice chat").into_response(),
            },
            None => return err(StatusCode::NOT_FOUND, "practice chat not found").into_response(),
        }
    };
    let chat = st.chat.clone();
    upgrade.on_upgrade(move |socket| handle_ws(socket, chat, id, me_key, rx))
}

use axum::response::IntoResponse;

async fn handle_ws(socket: WebSocket, chat: ChatState, id: String, me_key: String,
                   mut rx: broadcast::Receiver<String>) {
    let (mut sink, mut stream) = socket.split();
    let mut events: u64 = 0;
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(Message::Text(text))) = incoming else { break };
                events += 1;
                if events > 20_000 { break; } // crude flood cap
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
                let kind = v["kind"].as_str().unwrap_or("");
                let body = v["text"].as_str().unwrap_or("");
                let mut rooms = chat.rooms.lock().unwrap();
                let Some(r) = rooms.get_mut(&id) else { break };
                if r.state != RoomState::Active { continue; }
                let compose = r.compose.entry(me_key.clone()).or_default();
                match kind {
                    "key" => {
                        let ch: String = body.chars().take(1).collect();
                        if ch.is_empty() || compose.chars().count() >= MAX_LINE { continue; }
                        compose.push_str(&ch);
                        *r.chars.entry(me_key.clone()).or_default() += 1;
                    }
                    "backspace" => { compose.pop(); }
                    "line" => {
                        let line: String = body.chars().take(MAX_LINE).collect();
                        if line.trim().is_empty() { continue; }
                        *r.chars.entry(me_key.clone()).or_default() += 0; // keys already counted
                        compose.clear();
                        broadcast(r, serde_json::json!({"kind":"line","from":me_key,"text":line}));
                        continue;
                    }
                    _ => continue,
                }
                let snapshot = r.compose.get(&me_key).cloned().unwrap_or_default();
                broadcast(r, serde_json::json!({"kind":"compose","from":me_key,"text":snapshot}));
            }
            outgoing = rx.recv() => {
                match outgoing {
                    Ok(msg) => { if sink.send(Message::Text(msg.into())).await.is_err() { break; } }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(sub: &str, pin: bool, profile: Option<i64>) -> CurrentUser {
        CurrentUser { sub: sub.into(), display_name: sub.into(),
            roles: vec!["student".into()], profile_id: profile,
            auth_method: if pin { "pin".into() } else { "oidc".into() },
            username: None, avatar: None }
    }

    #[test]
    fn pin_matches_only_own_student_profile() {
        let p = Participant { key: "student:7".into(), sub: "kid-sub".into(),
            profile_id: Some(7), name: "Kid".into(), avatar: "🦊".into(), is_student: true };
        assert!(matches(&p, &user("kid-sub", true, Some(7))));
        assert!(!matches(&p, &user("other-sub", true, Some(8))));
        assert!(matches(&p, &user("kid-sub", false, Some(7))), "own Janus login too");
        assert!(!matches(&p, &user("dad-sub", false, None)));
    }

    #[test]
    fn rooms_are_ephemeral_and_prune() {
        let chat = ChatState::default();
        let (tx, _) = broadcast::channel(4);
        let mk = |state: RoomState, created: i64| Room {
            id: "x".into(),
            participants: [
                Participant { key: "sub:dad".into(), sub: "dad".into(), profile_id: None,
                    name: "Dad".into(), avatar: "🧑".into(), is_student: false },
                Participant { key: "student:7".into(), sub: "kid".into(), profile_id: Some(7),
                    name: "Kid".into(), avatar: "🦊".into(), is_student: true },
            ],
            initiator_key: "sub:dad".into(), supervisor_key: None, state,
            created_at: created, answered_at: 0, tx: tx.clone(),
            compose: HashMap::new(), chars: HashMap::new(), answered_by: Vec::new(),
        };
        chat.rooms.lock().unwrap().insert("old-ring".into(),
            mk(RoomState::Ringing, auth::now() - RING_SECS - 1));
        chat.rooms.lock().unwrap().insert("live".into(),
            mk(RoomState::Active, auth::now()));
        chat.prune();
        let rooms = chat.rooms.lock().unwrap();
        assert!(!rooms.contains_key("old-ring"), "unanswered ring expires");
        assert!(rooms.contains_key("live"));
    }
}
