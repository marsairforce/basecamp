-- Hike streak milestones: once per milestone per streak run
-- (run identified by its first hike day), not farmable.
CREATE TABLE hike_streak_milestones (
    student_id INTEGER NOT NULL,
    run_start_day INTEGER NOT NULL,
    milestone INTEGER NOT NULL,
    capers INTEGER NOT NULL,
    awarded_at INTEGER NOT NULL,
    PRIMARY KEY (student_id, run_start_day, milestone)
);
