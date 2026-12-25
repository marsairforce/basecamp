-- Migration 006: classroom lifecycle.
-- A classroom (R4A in 2026-2027) can be marked complete/closed
-- at year end: read-only (no new roster/assignments), history
-- and student ledgers intact, reopenable by teacher/site admin.

ALTER TABLE classrooms ADD COLUMN status TEXT NOT NULL DEFAULT 'active';
ALTER TABLE classrooms ADD COLUMN closed_at INTEGER NOT NULL DEFAULT 0;
