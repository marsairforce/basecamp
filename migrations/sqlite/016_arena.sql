-- Trail Check (arena diagnostic) runs: one row per completed
-- adaptive check. Level is a grade-decimal estimate with a
-- confidence band. No coins, no mastery writes — assessment
-- history only, so growth over time can be charted.
CREATE TABLE arena_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    subject TEXT NOT NULL,
    level DOUBLE PRECISION NOT NULL,
    band_low DOUBLE PRECISION NOT NULL,
    band_high DOUBLE PRECISION NOT NULL,
    items INTEGER NOT NULL,
    correct INTEGER NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER NOT NULL,
    detail_json TEXT NOT NULL DEFAULT '[]'
);
