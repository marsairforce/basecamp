-- Migration 005: school years.
-- Site admin sets up years (label like 2026-2027, start/end
-- dates); every classroom belongs to one year. Existing
-- classrooms migrate to the seeded 2026-2027 (seeded at app
-- startup, not here, so a wizard target schema stays empty). Assignment ledger
-- rows snapshot the school-year label as context — the ledger
-- itself belongs to the student across years.

CREATE TABLE school_years (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    label TEXT NOT NULL UNIQUE,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

ALTER TABLE classrooms ADD COLUMN school_year_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recommendations ADD COLUMN school_year_label TEXT NOT NULL DEFAULT '';
