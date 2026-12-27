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

## 2026-12-24 — PostgreSQL backend + Settings wizard (Bandscope shape)

**Pattern.** `src/db.rs` + `src/backend.rs` adapted from Bandscope
(Janus Phase 1.5 lineage): sqlx Any driver, one `Pool` type,
`DATABASE_URL` picks SQLite/Postgres, `BASECAMP_DB_SCHEMA` a
dedicated schema in a shared database (search_path pinned per
connection, blank = public pinned, never `"$user",public`).
Migrations in `migrations/{sqlite,postgres}/` at identical
versions; the SQLite file is untouched so existing checksums
hold. Wizard contract as siblings: app never writes `.env`,
target credentials live for one request and are scrubbed from
errors/logs, source read fully before any wipe, same-database
guard normalizes host/port/schema aliases (localhost /
127.0.0.1 / host.docker.internal, omitted :5432, blank vs
public), non-empty target refused without typed WIPE, FK-order
copy with row-count verification, maintenance-mode write pause,
attempt rate limiting, CLI twin (`test-db`/`migrate-db`).
Sessions/auth_flows excluded (ephemeral credential state);
profiles including PIN hashes and settings including the
item-signing secret migrate, so PIN login and in-flight item
tokens survive the move.

**Portable-SQL audit findings.** Placeholders `?` → `$n`
everywhere (SQLite tolerates, Postgres requires). `INSERT OR
IGNORE` → `ON CONFLICT (…) DO NOTHING`. Two-arg `MAX(a,b)` is
SQLite-only → `CASE WHEN`, target table qualified for Postgres
DO UPDATE ambiguity. `SUM(BIGINT)`/`AVG` return numeric in
Postgres, which the Any driver cannot decode → `CAST(… AS
BIGINT/DOUBLE PRECISION)` in SQL. `ledger.ref` quoted. Booleans
stay 0/1 BIGINTs, timestamps unix seconds, `day` stays TEXT —
no type translation in the copy. A test parses both migration
files and the TableSpec list and fails if shapes drift.

**Divergences.** (1) Test-connect runs the real probe —
schema existence/USAGE/CREATE, can-create-schema privilege,
target table list, non-empty reason — not just `SELECT 1`, and
returns warnings to the wizard; Bandscope's only connects.
(2) Wizard handlers gate themselves (`site_admin`, never PIN)
because auth::classify has no `/api/settings/` rule yet and
AnyRole would admit a PIN session; a Site rule there is welcome
defense in depth. (3) Single-page frontend: Settings is a view
with left tabs (Profiles / Database backend) and hash
deep-links, not a route. (4) `DbConfig` has no Debug derive —
the URL carries a password.

## 2026-12-24 — Janus-wiring audit: PIN/revocation model as implemented

**Pattern.** PIN login in Janus mode now fails closed: the
profile's sub must have a local `app_users` record (refreshed at
the student's own Janus login) containing the `student` role —
no record, no grant, or a `demo-`/`local-` sub all refuse.
OIDC sessions take roles from that same local record at request
time; PIN sessions are forced to `[student]` and never inherit
the account's Janus roles; demo sessions never resolve in Janus
mode. The remembered-device cookie is a signed list (up to 5
profile ids, HMAC with the item secret, HttpOnly) extended by
PIN login, create-student and PIN reset; an unsigned/forged
cookie is an empty picker in Janus mode (standalone keeps
offering its demo students). Create-student upserts on
`janus_sub` (existing student profile updated, non-student a
clean 409) with a picker of granted-but-unlinked Janus
students; teacher PIN reset matches parent. Back-channel
logout also deletes the sub's PIN sessions. Disabling a
profile is the kill switch for PIN and OIDC alike (callback
refuses, live sessions stop resolving); PIN reset kills PIN
sessions. Logout only bounces OIDC sessions to Janus
end-session (with `client_id`), and `POST /auth/logout` is
CSRF-checked (back-channel exempt, it carries its own signed
token). `/api/settings/` is site-admin in `classify` now —
defense in depth behind the wizard's own gate, superseding
divergence (2) in the entry above. A bare `admin` role is not
aliased to `site_admin`; only `site-admin`/`content-admin`
spellings normalize.

**Honest limits.** Janus exposes no grant-status API yet, so
revoking the student grant in Janus does **not** by itself
reach PIN minting: PIN login checks the locally recorded
grant, which only refreshes when the student next signs in
through Janus. Until a grant-status API exists, the levers
that actually stop PIN access are: disable the profile, reset
the PIN, or end the student's own Janus session so
back-channel logout kills the PIN sessions. Provisioning a
Janus user from inside Basecamp is still link-by-sub/picker
only.

## 2026-12-25 — Portable CI, pipeline lives in the repo

**Pattern candidate (fleet).** CI/SBOM/CVE/lint logic lives in
repo-local `scripts/` + `Makefile`; Jenkins/Gogs/GitHub Actions are
thin interchangeable callers, never the home of the pipeline.
SBOM is CycloneDX (syft > cargo-cyclonedx/cyclonedx-npm > bundled
lockfile inventory), generated not committed. CVE scan uses
whichever portable scanner is installed (osv-scanner/trivy/grype/
cargo-audit+npm audit) and fails loudly when none is. Renovate
(self-hostable) over Dependabot (GitHub-locked). See docs/CI.md.
## 2026-12-24 — Invites are pending associations, not accounts

Classrooms + invites: the invite row carries role intent and
student/classroom intent, claimed by verified-email match, username
match, or token link (single-use, 14-day expiry, revocable).
Unverified email never auto-claims. Student invites create the
placeholder profile (`invite-…` sub) up front so PIN/roster exist;
claim rebinds it to the real sub, deleting the auto-created login
profile. "Create profile" in Janus mode is the same shape without
the invite (`local-student-…` placeholder, PIN fail-closed) and
binds later via Edit student → Janus account
(`POST /api/people/link-student`, shared `bind_student_sub`);
creating the tombstone must never be blocked on Janus account
provisioning (Bowser bug, 2026-12-25). Janus cannot grant roles for us yet (API keys are
introspection credentials; no provisioning API; signup is Phase 2
design), so claim applies the association and reports
`janus_grant: "manual"` — the seam is `grant_role_via_janus`.

## 2026-12-25 — Bank-ledger report card belongs to the student

**Pattern.** Student detail (teacher + parent) is one chronological
ledger table derived from recorded rows: assignments
(`recommendations`, source teacher|parent, assigning classroom
snapshotted as context) merged with the completed set that
fulfilled them, pending assignments visible before attempt, and
self/plan sets as their own rows (who, assigned, attempted, time,
score). The ledger attaches to the **student**, across classrooms
and years — next year's class inherits the report. Roster removal
and classroom deletion delete membership only, never attempts,
sets, or assignments. Coverage demotes to summary counts by
subject + subject/state filter with unseen hidden by default;
mastery state stays visible without the full skill menu.
Pre-ledger rows keep unknown source/score as `—`, never fabricated.

## 2026-12-25 — School years and closed classrooms

**Pattern.** Site admin sets up school years in Settings
(label `2026-2027`, start/end dates; seeded once at startup, not
in a migration, so wizard targets stay empty). Every classroom
belongs to a year (picker required, list shows/filters year,
existing classrooms adopted into the seeded year). A classroom
can be marked complete/closed at year end: read-only (no roster
changes, edits, invites, or new assignments), reopenable, listed
under Previous classes while Current classes is the default tab.
Closing/deleting a classroom never touches student history —
the ledger follows the student, with classroom + school year
snapshotted on assignment rows as context.

## Taxonomy and scoped admins (2026-12-25)

- Board → school → classroom; board derived via school, never
  duplicated on the classroom. Student record/ledger stays
  student-owned across schools/years; taxonomy is context
  snapshot on ledger rows.
- Scoped admin roles: Janus grant = role, local side table keyed
  by sub = scope. No scope rows, no reach. Scope can name a
  pending username, claimed at first login. Site admin assigns
  scope; scoped admins cannot widen their own reach.
- Closures calendar: province-wide seeded records (editable,
  source-labelled) + board entries (PA days) + school overrides.
  Days-left is a pure function (weekdays − closure weekdays,
  overlaps once) with unit tests; counting today if a school day.
- Assign picker level filter is UI-only with a show-all override;
  nominal grade is adult-only and never enters student payloads.

## Admin surfaces are named places (2026-12-26)

- A role the switcher does not name is a role the user cannot
  find: Board admin and School admin are switcher views with
  breadcrumbs and left tabs (boards/schools/holidays;
  school+teachers/classrooms/holidays), not hidden Settings
  tabs. Settings stays site-admin everything. Site admin sees
  all surfaces.
- Board admin creates schools in their board and appoints
  school admins there; school admin hires teachers into their
  school (known user joins now, username/email invite carries
  school intent and claiming joins). Server scope checks remain
  the enforcement; hiding buttons is only discoverability.
- Table headers and row cells are one contract — adding a
  column means adding its cell in the same commit (teacher
  classroom list shipped 7 headers over 5 cells once).

## Board/school tombstone fields (2026-12-26)

- Boards and schools share one tombstone block: name, slug,
  description, city, address, phone, email, website. Slug is
  lowercase-hyphen, unique (boards globally, schools within
  their board), auto-derived from name when blank (derived
  collisions get -2/-3; explicit collisions are a 409).
  Pre-existing rows backfill at startup, idempotently, so a
  hand-created board (OCDSB) gains `ocdsb` on first boot.
- Contact validation is light and honest: email shape, phone
  character set, website domain-or-http(s) with https://
  prepended to bare domains (rendered as a link, so no
  javascript: URLs ever store).

## Levels everywhere, no list+inline-form (2026-12-26)

- Every management surface is list table → read-only detail
  (tombstone fields first, related records below, one Edit
  action) → edit screen; New is its own screen; save/cancel
  return to detail/list; breadcrumbs carry the path and the
  hash carries the level (#board-admin/schools/3/edit,
  #teacher/classroom/3/edit) so back button and deep links
  work. Applies to boards, schools, closures, school years,
  profiles, classrooms, content skills/words, reward store,
  add-a-child, hire-teacher and admin-scope assignment.
- Deliberately left inline (actions/settings, not record
  CRUD): parent daily goals + recommend + reset PIN on the
  child dashboard, assign-a-set on student detail, database
  backend wizard, invite tables (creation lives in the
  add-person levels), student play flows untouched.

## Content: templates, subjects, curriculum (2026-12-26)

- Template = code (slug, name, version, activity type,
  generator, typed parameter schema in `engine::templates`);
  skill = data (template instance + curriculum metadata +
  authored template version). UI forms generate from the
  schema; server validates against it. Adding a skill is a
  form, adding a template kind is code. Generator changes
  bump the version; old skills keep working, flag
  needs-review. Preview uses the student generator with
  answers revealed. Full model: docs/CONTENT.md.
- Subjects/strands are records, not hardcoded math/language;
  Music is its own subject (Ontario: under The Arts). Kiosk,
  filters, skill form derive from records. Daily plan
  subjects are parent-chosen per-subject minute targets.
  Grades/levels 1–12 everywhere.
- Curriculum reference entries by jurisdiction (province
  picker, Ontario seeded): distilled own-words bullets,
  official links, unverified codes flagged honestly. Skills
  link to entries. Teacher/parent read + preview,
  content_admin/site_admin write, PIN none — middleware
  enforced by method+path.
- Skills table: sortable columns, default prerequisite-
  topological flat order, foldable tree under primary
  prerequisite (multi-parent skills appear once).


Typing template (`typing`): hangman blanks, green/red keystroke feedback, home-row → sentences, accuracy/WPM scoring, optional hint keyboard and synthesized typewriter sound (mutable, low volume). Physical keyboard recommended. For a full course we link out to Typing Jungle (https://www.edclub.com/library/typing-jungle) instead of copying it.

## Campfire (practice chat + boards) — pheme junkpile absorbed

Travis's junkpile "pheme" was 1:1 real-time chat + a solid
vBulletin-style forum (not PHP). Both absorbed into Basecamp as
**Campfire**: gather round.

- **Campfire chat** ("dad chat"): adult-initiated 1:1 typing/
  reading practice, walled garden. Parent only own children,
  teacher own roster or pairs two students in own classroom,
  students never initiate, no directory, no external contacts.
  Incoming-call answer/decline, hang up either side. Split
  panels (other top, me bottom), live character-at-a-time
  streaming over WebSocket, Enter commits the line.
  **Ephemeral**: rooms in memory only, nothing persisted — not
  even metadata; duration/WPM summary shown at hangup, then gone.
- **Campfire boards**: persisted class discussion forum, one
  board per classroom, teacher-created/moderated (pin/lock/
  delete, flags). Students own class only, parents own child's
  class. Markdown-lite, HTML escaped. Migration 015, wizard
  copies forum tables (chat has no tables to copy).

## Trail Check + frontier defaults (2026-12-26)

- Trail Check is the arena diagnostic: 18 adaptive items per
  subject, staircase up/down with shrinking step at reversals,
  level estimate (grade decimal) + confidence band stored per
  run (`arena_runs`, migration 016), line chart over time for
  student (growth framing, no grade label) and parent/teacher
  (grade estimate named). No coins, arena never writes
  mastery. Run state is a signed token bound to the student;
  only completed runs persist.
- Latest Trail Check level per subject sets the frontier
  estimate: daily plan fills up to 3 frontier sets per goal
  subject nearest that level (round-robin, Recommended shelf
  excluded — assigned work stays distinct), and Pick anything
  defaults to frontier-appropriate skills (unlocked, near the
  level, or solid for review) in a big-row table
  Skill | Subject | State | Best | Start, sortable, subject/
  state/search filters, Show more reveals everything.

## Backpack hiking + jars (2026-12-26)

- "Just work at something for half an hour": child packs sets
  (assigned/plan/frontier defaults; parent configures subjects
  via plan subjects and max weighted minutes in Daily goals,
  0 = off), enters the path, mixed questions across packed
  skills in any order. Trail progress is weighted frontier
  minutes earned by answering (1.5/item, solid repeats 30%) —
  idle clock time earns nothing, so no clock-watching and no
  sit-in-the-app-and-succeed (the Kindle earn-first failure).
- Each skill has a jar: a set of 10 partially filled
  (`set_jars`, migration 017). Partial progress persists across
  hikes/days; almost-done jars surface on student home as
  low-hanging fruit ("7/10 · 3 to go!" + Finish it). Filling a
  jar runs the exact normal set-completion semantics
  (`complete_set_inner`): mastery, improvement-only coins,
  credit, badge, ledger/recommendation linkage. A normal set
  is a jar filled in one sitting and consumes any open jar.
  Coins only on jar completion, never per question.
- Completed hikes are tracked (`backpack_sessions` + migration
  018): date, weighted trail minutes vs goal, questions
  answered/correct, skills touched, jars completed, goal
  reached. Student hike log on home; parent/teacher hike log in
  the ledger/report-card area; totals + 14-day trail-minutes
  chart. Hike streak = consecutive hike days with one forgiven
  rest day (same gentle rule as plan streak), current + best.
- Streak milestones 5/10/15/30 days (migration 019): badge +
  caper bonus 25/50/75/150, once per milestone per streak run
  (run = its first hike day) so repeats cannot farm; a new run
  after a break can earn again. Parent notified; celebration on
  the end-of-hike summary.
