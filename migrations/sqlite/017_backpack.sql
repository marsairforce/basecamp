-- Backpack hiking: mixed-question trail sessions filling
-- per-skill jars. A jar is a set of 10, partially filled;
-- completion runs the normal set-completion semantics.
ALTER TABLE goals ADD COLUMN backpack_minutes INTEGER NOT NULL DEFAULT 30;
CREATE TABLE set_jars (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    subject TEXT NOT NULL,
    target_items INTEGER NOT NULL DEFAULT 10,
    answered INTEGER NOT NULL DEFAULT 0,
    results_json TEXT NOT NULL DEFAULT '[]',
    source TEXT NOT NULL DEFAULT 'self',
    recommendation_id INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'open',
    completed_set_id INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_set_jars_open ON set_jars(student_id, status, skill);
CREATE TABLE backpack_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    goal_minutes INTEGER NOT NULL,
    weighted_minutes DOUBLE PRECISION NOT NULL DEFAULT 0,
    answered INTEGER NOT NULL DEFAULT 0,
    pack_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'active',
    started_at INTEGER NOT NULL,
    ended_at INTEGER NOT NULL DEFAULT 0
);
