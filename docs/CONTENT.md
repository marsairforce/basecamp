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

- Every registry entry carries a version; most are `1.0.0`
  (`choice-count` is `1.0.1`: dots group in rows of ten).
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
picker** (remembered per device, counts per jurisdiction;
all 13 provinces/territories seeded: core subjects x
elementary/secondary bands, official ministry source per
jurisdiction, strand/code detail flagged unverified).
Quebec entries describe the Quebec Education Program
(elementary cycles, Secondary I-V, CEGEP after) in English;
Basecamp stays English-only. Atlantic provinces share
framework roots; Yukon and Northwest Territories adapt
British Columbia's curriculum; Nunavut's made-in-Nunavut
curriculum is rolling out grade by grade, later grades
still Alberta-based until they switch.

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

## Social studies and maps

Social studies teaches through community roles, map
directions/legends, timeline ordering, Canadian
symbols/geography vocabulary, and source/evidence choice
questions (grades 1-9 starter skills). Discussion,
observation and fieldwork expectations are not quiz-shaped;
the app practises the parts that are, and teachers observe
the rest.

Early counting groups in rows of ten (ten-frame style,
five-and-five gap) so tens are visible instead of one long
string: `choice-count` counts dots or a picture set
(watermelon slices, bananas, monkey faces, apples, stars,
dogs, … via the `picture` parameter), and
`choice-picture-add` adds two picture groups. `dice-add`
is the worksheet dice: 1-3 SVG dice with proper pip faces
(d6 default, d10 optional), modes count-total, addition
equation, and missing addend; seeded grades 1-3.
Arithmetic templates take `format: horizontal|vertical`:
vertical stacks operands with place values aligned,
operator at the left, rule line under (long-division
bracket for division), rendered monospace; seeded
grades 2-5. `word-problems` generates story problems
(Canadian names/contexts, loonies/toonies, hockey, arena
hot chocolate) across add/sub/mul/div/money/time, one or
two steps, level 1-6 scaling number size and reading
load, free-entry answer with the unit named in the
prompt; seeded grades 1-6. `sort-columns` drags or
tap-places words/pictures into 2-3 columns (short/long
vowel, noun/verb, adjective/adverb, odd/even,
living/non-living, province/territory) with per-item
scoring; sentence mode sorts a sentence's words into
noun/verb/adjective/adverb/other, grades 2-6.
`punctuation` modes: choose the correct mark, fix the
sentence (capitalization, end mark, commas,
apostrophes), tap where the comma goes; seeded 1-6.

Map template kinds (v1.0.0, simplified own-shape Canada SVG,
no external tiles — hand-drawn recognizable outline with the
Hudson Bay bite, Arctic islands, distinct Atlantic provinces
with PEI visible, Great Lakes hint; place coordinates and
region polygons share one map space): `map-pin` (place a pin on a province,
capital, city or water; distance-tolerance scoring, list
fallback for keyboard), `map-label` (drag or tap-label-then-
region for provinces/capitals, scored per label), and
`map-colour` (tap landform regions - Prairies, Canadian
Shield, Cordillera, Great Lakes-St. Lawrence Lowlands,
Appalachians, Arctic Lowlands, Innuitian Mountains - to
fill them with colour; big targets, satisfying fills, not
the worksheet of dread). `compass` (which direction is one
Canadian city from another: cardinal N/E/S/W, intercardinal
NE/SE/SW/NW with compass-rose figure, or hemisphere /
equator / prime-meridian questions) and `latlong` (read
coordinates off the lat/long grid drawn on the Canada map,
or place a pin at a given lat/long; approximate by design,
Canada is °N/°W) seeded grades 3-9. Future templates:
timeline drag, source-analysis with documents.

Geometry is a template family, not text shoehorned into
choice: `geometry-shape` (drawn SVG shape; name / sides /
properties+transformations), `geometry-measure` (drawn
labelled rectangle; perimeter/area free entry),
`geometry-angle` (drawn angle estimation), and `grid-pin`
(coordinate pin reusing map-pin distance mechanics on a
10x10 grid). All versioned registry entries, previewable
with figures. Future geometry templates: drag-a-vertex,
protractor, construct-a-shape.

Graph/algebra/trig families: `graph-point` (read coordinates
on SVG axes; plotting reuses `grid-pin`), `graph-line`
(y = mx + b equation/slope/intercept from a drawn line),
`algebra-choice`/`algebra-entry` (evaluate, one/two-step
equations, polynomial evaluate/factor, intro vectors and
matrices grades 11-12 honest starter), and `trig-choice`
(unit circle SVG, special sin/cos/tan values, sine graph
amplitude/period, right-triangle ratios; `unit` parameter
degrees or radians, plus degrees<->radians conversion mode).
Seeded grades 7-12.

Computing: new Computer Studies subject; `computing-choice`
(binary/hex conversion, boolean AND/OR/NOT/XOR truth tables,
SVG logic-gate identification AND/OR/NOT/XOR/NAND/NOR) and
`computing-entry` (type the binary/hex conversion), grades
6-10 prerequisite-chained from integer fluency. Octal gets
exactly one chmod-flavoured conversion skill and no strand -
Travis ignores it too.


Typing template (`typing`): hangman blanks, green/red keystroke feedback, home-row → sentences, accuracy/WPM scoring, optional hint keyboard and synthesized typewriter sound (mutable, low volume). Physical keyboard recommended. For a full course we link out to Typing Jungle (https://www.edclub.com/library/typing-jungle) instead of copying it.

Fake inbox template (`email-safety`): pretend emails only — nothing
is sent or received, links render as text with the real destination
shown, never clickable. Modes: `classify` (Real / Scam / Phishing /
Spam, explanation teaches the tells: sender-domain mismatch, urgency,
prizes, password/PIN asks, gift cards, attachments), `reply`
(read a question email, write a short reply; basic normalized
exact/fuzzy grading, number words equal digits — no AI grading), and
`inbox-actions` (open / archive / delete / star / report spam).
Levels 1-4 span grades 3-12, Canadian contexts. Scenarios are
curated in `src/engine.rs`; content_admin authors skills (mode +
level) in Content today, new scenarios are a code/seed change.
