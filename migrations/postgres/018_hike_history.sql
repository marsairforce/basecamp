-- Completed hike history: correct count, skills touched,
-- jars completed during the hike, goal reached flag.
ALTER TABLE backpack_sessions ADD COLUMN correct INTEGER NOT NULL DEFAULT 0;
ALTER TABLE backpack_sessions ADD COLUMN touched_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE backpack_sessions ADD COLUMN completed_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE backpack_sessions ADD COLUMN goal_reached INTEGER NOT NULL DEFAULT 0;
