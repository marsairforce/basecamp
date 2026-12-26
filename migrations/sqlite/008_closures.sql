-- Migration 008: school holidays / closures calendar.
-- Academic calendar entries by school year: a date or range,
-- name, kind (stat|pa|seasonal|other). Scope: board_id = 0 and
-- school_id = 0 means every board/school (seeded Ontario
-- provincial holidays); board_id set + school_id = 0 is
-- board-wide (PA days live here); school_id set is a school
-- override/addition. source = 'seeded-ontario' for the editable
-- provincial seed records, '' for admin-entered ones.
-- Days-left = weekdays in the school year minus closure
-- weekdays (overlaps counted once), computed in people.rs.

CREATE TABLE closures (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    school_year_id INTEGER NOT NULL REFERENCES school_years(id),
    board_id INTEGER NOT NULL DEFAULT 0,
    school_id INTEGER NOT NULL DEFAULT 0,
    name TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'other',
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
