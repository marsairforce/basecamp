-- Migration 007: school boards, schools, scoped admin roles.
-- Taxonomy: school board -> school -> classroom (school year +
-- teacher + school; board derived via school, never duplicated
-- on the classroom). Teacher membership is many-to-many with a
-- primary flag. board_admin / school_admin scope is a local
-- side table keyed by Janus sub (the role itself is a Janus
-- grant; the scope rows say which board/school it covers).
-- Parent/homeschool children need no school: nothing here is
-- required on profiles. Ledger rows snapshot school/board
-- names as context; the record stays the student's.

CREATE TABLE school_boards (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE schools (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    board_id INTEGER NOT NULL REFERENCES school_boards(id),
    name TEXT NOT NULL,
    city TEXT NOT NULL DEFAULT '',
    address TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

CREATE TABLE teacher_schools (
    teacher_sub TEXT NOT NULL,
    school_id INTEGER NOT NULL REFERENCES schools(id),
    is_primary INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (teacher_sub, school_id)
);

CREATE TABLE board_admin_boards (
    sub TEXT NOT NULL,
    board_id INTEGER NOT NULL REFERENCES school_boards(id),
    PRIMARY KEY (sub, board_id)
);

CREATE TABLE school_admin_schools (
    sub TEXT NOT NULL,
    school_id INTEGER NOT NULL REFERENCES schools(id),
    PRIMARY KEY (sub, school_id)
);

ALTER TABLE classrooms ADD COLUMN school_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recommendations ADD COLUMN school_name TEXT NOT NULL DEFAULT '';
ALTER TABLE recommendations ADD COLUMN board_name TEXT NOT NULL DEFAULT '';
