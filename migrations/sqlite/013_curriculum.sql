-- Published curriculum reference: distilled own-words bullets
-- + official source links, by jurisdiction (education is
-- provincial in Canada; Ontario seeded, field ready for others).
-- Seed rows inserted at startup, not here (wizard copy).
CREATE TABLE curriculum_entries (
    id INTEGER PRIMARY KEY,
    jurisdiction TEXT NOT NULL DEFAULT 'Ontario',
    subject TEXT NOT NULL,
    grade_min INTEGER NOT NULL DEFAULT 1,
    grade_max INTEGER NOT NULL DEFAULT 12,
    strand TEXT NOT NULL DEFAULT '',
    code TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL,
    bullets TEXT NOT NULL DEFAULT '',
    source_url TEXT NOT NULL DEFAULT '',
    source_verified INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE skill_curriculum (
    skill_slug TEXT NOT NULL,
    entry_id INTEGER NOT NULL,
    PRIMARY KEY (skill_slug, entry_id)
);
