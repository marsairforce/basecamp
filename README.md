# Marsairforce's Basecamp

Ontario curriculum practice, kindergarten to grade 12 — a fleet app
(Rust axum/sqlx + SvelteKit, SQLite first with a PostgreSQL
backend wizard, behind Janus) built around
one idea: **return to base, cement the foundations, climb again.**
When a skill keeps failing, Basecamp walks back down the prerequisite
graph and offers the missing foundation, without ever telling the
student "this is grade 2 work."

![Basecamp landing page: kiosk mode, student PIN login, and parent/teacher login cards on the dark fleet theme with campfire-amber accent](docs/screenshot.png)

The standalone kiosk is Math Capers reborn (Travis's first program,
grade 4, on a retired TRS-80): pick topic, level and question count,
play, get a session score, nothing saved. Janus mode adds profiles,
per-skill mastery, a daily plan that cannot be clock-punched, gentle
streaks, trail-marker badges, and **capers** — a coin currency earned
at the frontier and spent in a parent-defined reward store.

Design decisions and the full discussion live in the goal workspace;
recurring fleet patterns are recorded in [PATTERNS.md](PATTERNS.md).

## Quick start (standalone / demo)

    cp .env.template .env
    cargo run                # API on 127.0.0.1:3000, seeds on first run
    cd web && npm ci && npm run dev   # http://localhost:5173

Or Docker: `docker compose up --build` → http://localhost:8083

Standalone mode seeds demo accounts so every login is visible:

| Login | How |
|---|---|
| Kiosk | "Kiosk — just play" card, no login |
| Student | Demo Student, PIN `1234` |
| Parent / Teacher | Demo buttons on the landing page |
| Content admin / Site admin | Demo buttons on the landing page |
| Board admin / School admin | Demo buttons (scoped to the seeded default board/school) |

## Janus mode

### Register Basecamp in Janus (once)

Janus → Admin → Applications → New application:

- Display name: `Marsairforce's Basecamp`
- Client ID (slug, immutable): `basecamp`
- Client type: **confidential** (Basecamp holds a secret)
- Owner: yourself. The Janus application *owner* only manages the
  registration; it grants nothing inside Basecamp. In-app power comes
  from role grants below, and even the Janus superuser needs a grant.
- **Untick all five boilerplate roles** (`login`/`read`/`edit`/`admin`/`api`)
  — Basecamp uses its own seven roles and none of the boilerplate.
  (There is deliberately no `admin` alias; the powerful role is
  `site_admin`.)
- Redirect URI (exact): `http://localhost:8083/auth/callback`
- Post-logout redirect URI (exact, trailing slash): `http://localhost:8083/`
- Back-channel logout URI: Janus calls this server-to-server, so it is
  **not** the browser URL. Janus in Docker:
  `http://host.docker.internal:8083/auth/backchannel-logout`
  (the Janus container must resolve `host.docker.internal`, and the
  host firewall must accept its subnet on 8083). Janus as a host
  process only: `http://localhost:8083/auth/backchannel-logout`.
- Save and copy the client secret now — shown once. Regenerating it
  kills the old secret immediately; update `.env` and restart
  Basecamp in the same sitting. Never commit it.

Then Applications → Basecamp → Roles: add seven, identifier / display
name, seat class `app` (the custom-role default — verify it):
`student` / Student, `parent` / Parent, `teacher` / Teacher,
`content_admin` / Content admin, `site_admin` / Site admin,
`board_admin` / Board admin, `school_admin` / School admin.
(Existing registrations: add the two new admin roles; nothing else
changes. The grant says the role — local scope rows, assigned by
site admin in Settings → Schools, say which board/school it covers.)
Identifiers are exact, underscores included; they ride in the token.
Seat caps are unlimited unless a superuser sets them; then each
granted user consumes one app seat, students included.

Then Admin → Access → Basecamp: grant yourself `site_admin` (and
`parent` if you will use the parent view). Grant changes take effect
at the user's **next login** — log out and back in after granting.
A Janus user with no Basecamp role is stopped by Janus with a
"not granted yet" page; a user granted only unrecognized roles lands
on Basecamp's no-access page, which links back here and to Janus.

### .env for Janus mode (Docker, Janus published on host port 8085)

    AUTH_MODE=janus
    JANUS_ISSUER_URL=http://localhost:8085
    JANUS_INTERNAL_URL=http://host.docker.internal:8085
    JANUS_CLIENT_ID=basecamp
    JANUS_CLIENT_SECRET=<secret shown once at registration>
    PUBLIC_URL=http://localhost:8083
    COOKIE_SECURE=0

`JANUS_ISSUER_URL` must match Janus's own `ISSUER_URL` exactly — it
is what browsers see and what the ID token's `iss` must equal.
`JANUS_INTERNAL_URL` is where the Basecamp api container reaches
Janus server-to-server (`localhost` inside the container is itself);
omit it only if the issuer is directly reachable from the container.
`PUBLIC_URL` is Basecamp's browser-visible base; redirect and
post-logout URIs are built from it and must match registration
verbatim. Set `COOKIE_SECURE=1` when `PUBLIC_URL` is https.
Then `docker compose up --build` and use "Log in with Janus".

### Students and the PIN

Create the Janus user (Admin → Users), grant them `student` in
Access, and have them sign in to Basecamp once through Janus — that
first login records them locally. Then, signed in as a parent (or
teacher), create/link the student profile: Basecamp offers a picker
of granted-but-unlinked students, with manual `sub` entry as
fallback; set their PIN there. Creating the profile on the child's
device remembers it in the signed profile picker, so their first PIN
login works on that device.

The PIN is **app-local**, hashed on the local profile keyed by the
Janus `sub`, never a Janus credential. A PIN session reaches student
surfaces only, whatever roles the profile holds. PIN login fails
closed in Janus mode: no local record with the `student` role, no
session — demo/local profiles cannot PIN-login in Janus mode.

Revocation, honestly: back-channel logout (the student's own Janus
logout, or an admin revoking their Janus session) kills their PIN
sessions too. But Janus has no client-authenticated grant-status API
yet, so revoking the `student` grant in Janus does **not** by itself
stop PIN minting — the kill switches are disabling the profile
(site admin → Settings → Profiles) or resetting the PIN (parent),
both of which also delete live PIN sessions. A Janus grant-status
endpoint is the named future fix.

**Unverified against a live Janus**: the OIDC client follows the
Bandscope fleet pattern and was audited against it, but no live
Janus was available in the build environment. First real login is
the test; the checklist above is written to make it a formality.

## Classrooms, parents, and invites

Two workflows:

- **Teacher**: levels with breadcrumbs — Teacher (classroom list)
  → classroom (description, Google Classroom link, floor, room
  number, student roster) → student (details, parents, bank-ledger report card, coverage summary). Add
  student opens an add/edit view with Student | Parent left tabs:
  pick a waiting Janus student, create a profile (Janus account
  linked later from Edit student → Janus account; the PIN starts
  working once linked and granted `student`), or invite by
  Janus username or email; then add the parent the same three
  ways. When the parent logs in, their child is already there.
  Levels are hash deep-links (`#teacher/classroom/3/student/7`).
- **Ledger**: assigned skills (teacher/parent, pending rows visible
  before attempt) and self/plan sets share one chronological
  report-card table — who assigned, dates, time, score. It belongs
  to the student across classrooms/years; deleting a classroom
  never deletes history.
- **School years**: Settings → School years (site admin) sets up
  years like `2026-2027` (seeded); classrooms pick a year, the
  teacher list filters by year and splits Current classes /
  Previous classes (closed = complete, read-only, reopenable).
- **Parent**: Parent view → add a child by picking a waiting Janus
  student, or invite by username/email. No teacher needed, and no
  school either — parent/homeschool children are never forced into
  a fake institution.
- **Multi-class**: a student can sit in several classrooms with
  different teachers. Each teacher assigns their own skills; the
  student's Recommended shelf, the parent view, and the ledger all
  show every assignment labelled by teacher / classroom / school.
- **Assign picker**: teacher and parent assign/recommend pickers
  filter by subject and level range, defaulting to the student's
  frontier level ±1 (nominal grade is adult-only, never in student
  payloads). It is a UI filter, not a rule — "show all levels"
  keeps foundations backfill one click away.

### School boards, schools, admin roles

Taxonomy: **school board → school → classroom** (school year +
teacher + school; the board is derived via the school, never
stored twice). The view switcher names each admin surface:
**Board admin** → School boards (New school on a board row) |
Schools (edit schools, appoint school admins in the board) |
School holidays; **School admin** → My school & teachers (hire a
teacher: pick a known user, or invite by Janus username/email —
claiming joins them to the school) | Classrooms | School
holidays; **Settings** is site admin's everything view (profiles,
boards, schools, holidays, school years, database). Site admin
creates boards and assigns board scope in Settings → Schools;
board admins assign school-admin scope inside their own board
only. Teachers belong to school(s) many-to-many with a primary
flag and pick the school when creating a classroom. A seeded Default School Board / Default
School adopts pre-taxonomy classrooms so they keep working.
Ledger rows snapshot school/board names as context; the record
still belongs to the student across schools and years.

### School holidays and days left

Board admin / School admin / Settings → School holidays:
closures by school year — date or
range, name, kind (stat holiday / PA day / seasonal closure /
other). Scope: province-wide (seeded Ontario holidays for
2026-2027 as editable records, verified against Ontario Ministry
school-year calendars; boards on modified calendars adjust them),
board-wide (where PA days live — board-specific, deliberately not
seeded), or a school override. Site/board/school admins edit
within their scope; teacher/parent/student read. **School days
left** (weekdays minus closures, counting today if it is a school
day, with the year's total) shows in student, parent, and teacher
views.

An **invite** is a pending association (role + student/classroom,
or school for a teacher hire),
good for 14 days, single-use, revocable by the inviter. It claims
automatically on the invitee's first Janus login when their
*verified* email or their username matches, or via the invite link
(`/?invite=…`) — the link also covers an email mismatch, so treat
it like a password. Student invites create the student profile (and
PIN) immediately; PIN login stays fail-closed until the student has
claimed and holds the Janus `student` role.

**Janus reality today** (checked 2026-12-24): Janus has no
self-signup yet (Phase 2 design only — `SIGNUP_ENABLED` is a
reserved flag), no provisioning/grant API, and app API keys are
user credentials for introspection only; no write API accepts them.
So Basecamp cannot create the Janus account or grant the role:
an admin creates the user in Janus and grants `student`/`parent`/
`teacher` there; the invite claim then applies the association.
Basecamp also sends no email (no SMTP path) — copy the invite link
and send it yourself.

**Janus gap / proposed permission**: a scoped grant-role API would
close the loop — an app API key scoped `grant:own-roles` that may
grant only its own application's non-admin roles (never
`site_admin`/`content_admin`), seat-cap respected, fully audited,
ideally only fulfilling a pending invite the app created. Basecamp's
claim path already has the plug-in point (`grant_role_via_janus` in
`src/people.rs`, currently returns `"manual"`). Teacher self-signup
with site-admin verification likewise waits on Janus Phase 2 signup;
today a teacher is pre-created and granted in Janus.

## How it works

- **Skills, not grades.** Each skill node has a slug, subject/strand,
  Ontario expectation tag, nominal grade (parent/teacher views only),
  prerequisites, and an activity template. Seed content covers grades
  1–4 Mathematics and Language Foundations, a grade 8→9 bridge
  (MTH1W/ENG1W/SNC1W/AMI1O), and starter Science/Music skills.
  Subjects are data (Content → Subjects; Music is its own subject),
  templates are versioned code, and Content → Curriculum holds
  distilled per-province reference entries with official links.
  Full model: [docs/CONTENT.md](docs/CONTENT.md).
- **Activity engine.** Template + parameters → fresh generated items:
  choice buttons, free-entry number, sight-word typing (hide-and-type,
  exact-case option), match-two-columns (tap-to-pair), number-line
  placement. Answers travel in signed tokens; wrong answers teach
  (worked step, one retry, move on).
- **Mastery.** Attempt telemetry → per-skill state
  (unseen → practising → shaky/solid), trail-marker badge at solid,
  prerequisite backfill offer when shaky.
- **Daily plan.** Default 30 minutes total (15 math + 15 language),
  parent-chosen plan subjects with per-subject minute targets. Credit is weighted:
  frontier work counts fully, solid repeats count 30% up to a daily
  cap — easy-farming stops counting. Gentle streak with a forgiven
  rest day.
- **Capers.** Each skill has a coin pool paid against the student's
  best accuracy; repeats pay only the improvement delta. Speed pays a
  small capped bonus only at maintained accuracy. Plan completion,
  badges and streak milestones pay too. The store is parent-priced;
  redeeming notifies the parent ("time to pay up"), who fulfils or
  refunds. Every movement is an immutable ledger row.

## Content seed + overlay

`data/skills.csv` and `data/words.csv` are the bundled seed. Drop a
gitignored `data/skills-user.csv` / `data/words-user.csv` beside them
to override rows by slug/word (`_deleted=1` tombstones). Seeding runs
only on first boot against an empty database; after that the DB is
the working store and the content-admin screen's Reload/Export move
files deliberately.

## Database backend (SQLite / PostgreSQL)

SQLite is the starting point; PostgreSQL is a first-class backend,
chosen by `DATABASE_URL` (`sqlite://…` or `postgres://…`), with
`BASECAMP_DB_SCHEMA` naming a dedicated schema inside a shared
Postgres database (e.g. database `app_dev`, schema `basecamp`;
blank = `public`, pinned as `search_path` on every connection).
Migrations live in `migrations/sqlite/` and `migrations/postgres/`
with identical versions; keep them in lockstep. All SQL is written
in the portable subset both engines accept (`$n` placeholders,
BIGINT/DOUBLE PRECISION, unix-second timestamps, `ON CONFLICT`,
`RETURNING`); first-run-only seeding works the same on both.

**Moving backends:** site admin → Settings → Database backend
(`#settings/database`). Test connect runs the same schema probe
Migrate runs (catalog values cast to text for the sqlx Any driver)
and reports the target's schema state and non-empty warnings
before anything is written. Migrate reads the whole source first,
pauses writes (maintenance mode), refuses a non-empty target
unless you type WIPE, copies every durable table in FK order,
verifies row counts, and prints the `DATABASE_URL` (plus
`BASECAMP_DB_SCHEMA`) lines to put in your environment — Basecamp
never writes `.env` itself. Sessions and auth flows do not
migrate (everyone logs in again); student PINs do. The old
database is untouched and remains the fallback. CLI twin, same
code: `basecamp test-db|migrate-db --to <url> [--schema <name>]
[--wipe] [--verbose]` (stop the server first).

Prerequisites on the Postgres server: database and user already
exist; least privilege is an admin pre-creating the schema owned
by the app user (`CREATE SCHEMA basecamp AUTHORIZATION basecamp;`)
so the app user needs only CONNECT on the database;
`pg_hba.conf`/`listen_addresses` must accept the container's
bridge address, and the host firewall must allow the compose
bridge subnet `172.23.0.0/24` to port 5432
(`host.docker.internal` reaches Postgres on the host).

## Layout

    src/main.rs    routes + handlers + CLI verbs
    src/auth.rs    Janus OIDC, student PIN, demo logins, access matrix
    src/engine.rs  item generation/grading, coin/mastery/streak rules (+ tests)
    src/seed.rs    seed CSV + user overlay lifecycle
    src/db.rs      backend selection (DATABASE_URL + BASECAMP_DB_SCHEMA)
    src/backend.rs Settings database-backend wizard + migration engine
    web/           SvelteKit SPA (static, dark fleet theme, amber accent)
    data/          seed CSVs
    migrations/    SQLite + PostgreSQL migrations (lockstep)

## Verify

    cargo test
    cd web && npm run check && npm run build
