-- Subjects are data, not hardcoded math/language.
-- Skills reference subject slug + strand name; strands live
-- under subjects. Music is its own subject by family request
-- Subject/strand seed rows are inserted at startup
-- (idempotent), not here: the migration wizard copies
-- subjects into a freshly migrated target and must not
-- collide with migration-seeded rows.
-- (Ontario files it under The Arts — noted in its description).
CREATE TABLE subjects (
    slug TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    icon TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    sort INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE strands (
    subject_slug TEXT NOT NULL,
    name TEXT NOT NULL,
    sort INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (subject_slug, name)
);
-- Daily plan subjects are parent-chosen, not math+language
-- forever. Legacy goals columns stay as the math/language
-- mirror for older clients.
CREATE TABLE goal_subjects (
    student_id INTEGER NOT NULL,
    subject TEXT NOT NULL,
    minutes INTEGER NOT NULL DEFAULT 15,
    PRIMARY KEY (student_id, subject)
);
INSERT INTO goal_subjects (student_id, subject, minutes) SELECT student_id, 'mathematics', minutes_math FROM goals ON CONFLICT(student_id, subject) DO NOTHING;
INSERT INTO goal_subjects (student_id, subject, minutes) SELECT student_id, 'language', minutes_language FROM goals ON CONFLICT(student_id, subject) DO NOTHING;
