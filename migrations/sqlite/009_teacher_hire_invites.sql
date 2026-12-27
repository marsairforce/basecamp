-- Migration 009: teacher hire invites carry the school joined
-- on claim (school admin hires a teacher into their school).
ALTER TABLE invites ADD COLUMN school_id INTEGER REFERENCES schools(id);
