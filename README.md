# Marsairforce's Basecamp

Ontario curriculum practice, kindergarten to grade 12 — a fleet app
(Rust axum/sqlx + SvelteKit, SQLite first, behind Janus) built around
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

## Janus mode

Register the app in Janus, then set `AUTH_MODE=janus` plus
`JANUS_ISSUER_URL`, `JANUS_CLIENT_SECRET` and `PUBLIC_URL` in `.env`
(see `.env.template` for the exact URIs). Roles to define in Janus:
`student`, `parent`, `teacher`, `content_admin`, `site_admin`.

- Parent/teacher/content/site sign in through Janus (OIDC + PKCE,
  EdDSA ID-token verification, back-channel logout).
- Students sign in with an **app-local PIN** on a local profile keyed
  by their Janus `sub`. The PIN is never a Janus credential; a PIN
  session reaches student surfaces only. A parent creates the student
  profile (linking the Janus `sub` of a user already granted the
  student role) and sets the PIN.
- A Janus user with no Basecamp role sees a plain "not granted yet"
  page, not empty screens.

**Unverified against a live Janus** as of the first slice: the OIDC
client follows the Bandscope fleet pattern, but no live Janus was
available in the build environment. Known gaps: provisioning a Janus
user from inside Basecamp (link-by-sub for now), and live
server-to-server revalidation of the student grant at PIN login
(local role record + back-channel logout cover the common cases).

## How it works

- **Skills, not grades.** Each skill node has a slug, subject/strand,
  Ontario expectation tag, nominal grade (parent/teacher views only),
  prerequisites, and an activity template. Seed content covers grades
  1–4 Mathematics (Number + Financial Literacy) and Language
  Foundations (sight words, word choice, matching, sentences).
- **Activity engine.** Template + parameters → fresh generated items:
  choice buttons, free-entry number, sight-word typing (hide-and-type,
  exact-case option), match-two-columns (tap-to-pair), number-line
  placement. Answers travel in signed tokens; wrong answers teach
  (worked step, one retry, move on).
- **Mastery.** Attempt telemetry → per-skill state
  (unseen → practising → shaky/solid), trail-marker badge at solid,
  prerequisite backfill offer when shaky.
- **Daily plan.** Default 30 minutes total (15 math + 15 language),
  parent-configurable toward 30 per subject. Credit is weighted:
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

## Layout

    src/main.rs    routes + handlers
    src/auth.rs    Janus OIDC, student PIN, demo logins, access matrix
    src/engine.rs  item generation/grading, coin/mastery/streak rules (+ tests)
    src/seed.rs    seed CSV + user overlay lifecycle
    web/           SvelteKit SPA (static, dark fleet theme, amber accent)
    data/          seed CSVs
    migrations/    SQLite migrations

## Verify

    cargo test
    cd web && npm run check && npm run build
