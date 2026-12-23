# Patterns journal — Basecamp

Dated entries, same format as the sibling apps. Evidence for a future
shared framework, not a framework now.

## 2026-12-23 — App-local PIN on a Janus-keyed profile

**Pattern.** A Janus user maps to a local profile side table keyed by
`sub` (fleet user model). The student PIN lives on that local profile
(Argon2id hash, failure lockout, rate limit), never in Janus. PIN
login mints a local session tagged `auth_method=pin` with roles
forced to `[student]`; the auth middleware classification refuses PIN
sessions on parent/teacher/content/site surfaces regardless of what
roles the profile holds. Assurance is enforced in one place, not by
hiding buttons. Remembered-device cookie gates the profile picker.

**Divergence / gaps.** Bandscope/Periodic Lab have no PIN concept.
Revocation: back-channel logout deletes live sessions and PIN login
checks the locally recorded Janus roles, but live server-to-server
revalidation of the student grant at PIN login is not wired (no Janus
user-status API consumed yet), and provisioning a Janus user from
inside the app is link-by-sub only. Both flagged in README.

## 2026-12-23 — Signed item tokens, stateless kiosk

**Pattern.** Generated activity items carry the answer inside an
HMAC-style signed token (SHA-256 over payload + server secret), so
grading is stateless and the standalone kiosk persists literally
nothing — no set-session rows. Persistent play posts results to
`/api/set/complete`, where telemetry, mastery, coins and credit are
computed server-side. Client-reported per-item results are trusted
(family app); the token stops answer-reading/forging, not result
fabrication. Revisit if the app ever faces untrusted students.

## 2026-12-23 — Coin pool paid against best result

**Pattern.** Anti-farming economy: each skill has a coin pool
(20, or 10 once solid) paid out against the student's best accuracy;
repeats pay only the improvement delta. Speed bonus is small, capped,
and only at maintained-or-better accuracy, so rushing never pays.
Goal credit mirrors it: frontier work full credit, solid repeats 30%
with a per-subject daily cap. Balance is always `SUM(ledger.delta)`;
redemption deducts into pending, parent fulfils or refunds (refund is
a new ledger row, never an edit).

## 2026-12-23 — Stack boilerplate, copied deliberately

Rust axum + sqlx/SQLite, embedded migrations, SvelteKit static SPA,
hand-written CSS, dark fleet theme with per-app accent (campfire
amber), two-target Dockerfile (api + nginx web proxying `/api` and
`/auth`), docker-compose with pinned subnet/gateway for
`host.docker.internal`, vite dev proxy, user chip top-right with
notification bell, list→edit management tables, distinct title +
favicon. Seed CSV + gitignored `-user.csv` overlay, first-run-only
seeding, deliberate Reload/Export. Same as Bandscope/Periodic Lab;
divergence: SQLite only in slice one (SQL kept portable), single-page
frontend with role views instead of per-route pages.

## 2026-12-23 — Student never sees grade labels

Skill rows carry nominal Ontario grade + expectation for
parent/teacher analytics; student-facing payloads strip both fields
server-side (`skill_json(for_student)`), so the UI cannot leak them.
Backfill is framed as "strengthen the ground under it", never
demotion.
