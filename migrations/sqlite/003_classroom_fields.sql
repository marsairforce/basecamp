-- Migration 003: classroom detail fields (teacher levels UI).
-- Description, Google Classroom link, floor, room number —
-- all optional, empty string = not set.

ALTER TABLE classrooms ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN google_classroom_url TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN floor TEXT NOT NULL DEFAULT '';
ALTER TABLE classrooms ADD COLUMN room_number TEXT NOT NULL DEFAULT '';
