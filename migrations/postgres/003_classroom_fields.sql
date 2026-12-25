-- PostgreSQL dialect of ../sqlite/003_classroom_fields.sql
-- (same version, same columns).

ALTER TABLE classrooms ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN google_classroom_url TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN floor TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN room_number TEXT NOT NULL DEFAULT '';
