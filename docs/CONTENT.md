# Content model: templates, skills, subjects, curriculum

How Basecamp content works, for the person adding to it.

## Template = code, skill = data

A **template** is a kind of question, defined in code
(`src/engine.rs`, the `templates()` registry). It has:

- a **slug** (e.g. `choice-add`) and a **display name**
  ("Addition (choice)"),
- a **version** (semver-ish, e.g. `1.0.0`),
- an **activity type** — how the student answers: `choice`
  buttons, `entry-number`, `entry-word` typing, `match`
  tap-to-pair, `number-line` slider,
- a **generator** (`op`) — how fresh questions are made, and
- a **parameter schema**: typed fields with labels, defaults,
  ranges and help text.

A **skill** is one template instance plus curriculum metadata:
name, subject, strand, nominal grade (adults only — never in
student payloads), expectation tag, prerequisites, parameter
values, and the **template slug + version it was authored
against**.

Adding a skill is a form (Content → Skills → New skill; the
parameter fields are generated from the template's schema, and
the server validates against that same schema). Adding a new
template *kind* is a code change: a registry entry plus a
generator arm. That asymmetry is deliberate — data is cheap and
safe, new question mechanics deserve review.

Question generation is fresh-random per set (seeded by the
system RNG, not reproducible per student), and **preview uses
the exact same generator** students get, with answers revealed
for the adult. If preview looks wrong, the set is wrong.

## Template version lifecycle (WordPress-plugin-like)

- Every registry entry carries a version; today everything is
  `1.0.0`.
- When generator behaviour or a parameter's meaning changes,
  bump the version: patch for wording, minor for compatible
  additions, major for changed meaning.
- Skills record the version they were authored against.
  Saving a skill re-stamps it to the current version.
- A skill authored against an older version **keeps working**
  and is flagged **needs review** in Content (skill list,
  detail, and the Templates tab's per-version counts). Nothing
  breaks silently; a human re-checks the preview and re-saves.
- The Templates tab is a read-only registry view: slug, name,
  version, activity, parameter schema, skills using it (per
  version), and an example preview.

## Subjects and strands are data

Subjects are records (slug, name, icon, description, sort)
with strands under them — Content → Subjects. Seeded Ontario
subjects: Mathematics, Language, Science and Technology,
Social Studies, Health and Physical Education, The Arts, and
**Music as its own subject** (Ontario files music under The
Arts; a grade-4 musician in the house outranks taxonomy).
Kiosk subject picker, assign/coverage filters and the skill
form all derive from these records, not hardcoded
math/language.

The daily plan is parent-chosen subjects with per-subject
minute targets (Parent → Daily goals). Balancing is
per-subject weighted credit, so three or four plan subjects
need no special case; the default remains mathematics +
language, 15 + 15.

Grades and levels span **1–12** everywhere (kiosk, assign
filter, content, words). Seed skills include a grade 8→9
bridge (MTH1W / ENG1W / SNC1W / AMI1O tags) so the grade 9
student in the house can be bothered too. Secondary strands
differ from elementary; tags say so honestly, and generators
are limited to existing templates (e.g. one-step equations ride
the number-bond generator; science/music starter skills ride
vocabulary matching, whose pool mixes all vocab words — a
known limitation until generators take a word-pool parameter).

## Curriculum reference

Content → Curriculum holds published reference entries:
jurisdiction, subject, grade range, strand, expectation code
where known, **distilled bullet points in our own words**
(never copied curriculum text), and official source links at
the bottom. Education is provincial in Canada, so jurisdiction
is a field and the tab opens with a **province/territory
picker** (remembered per device; Ontario seeded, other
provinces show an honest "no reference entries yet").

Entries whose code/source we have not checked against the
official document are flagged **unverified** — the flag is the
honest state, not a defect to hide. Skills link to curriculum
entries; a skill's detail shows the jurisdiction of its linked
entries. Teacher/parent read, content_admin write.

## Access

Teacher and parent read + preview (assigning blind is how
wrong-level sets happen); `content_admin` and `site_admin`
write; student/PIN sessions reach none of it. Enforced in the
auth middleware by method + path, not just hidden buttons.
