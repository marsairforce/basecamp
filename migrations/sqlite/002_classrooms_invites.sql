-- Migration 002: classrooms + invites (teacher/parent workflows).
-- A classroom belongs to one teacher; students join many classrooms.
-- An invite is a pending association: role intent + optional
-- student/classroom intent, claimed on first Janus login by
-- verified-email match, username match, or the unguessable token
-- in the invite link. Basecamp cannot grant Janus roles (no
-- provisioning API in Janus yet); claiming applies the local
-- association, the Janus grant stays an admin step.

ALTER TABLE app_users ADD COLUMN email TEXT NOT NULL DEFAULT '';
ALTER TABLE app_users ADD COLUMN email_verified INTEGER NOT NULL DEFAULT 0;

CREATE TABLE classrooms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    teacher_sub TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE classroom_students (
    classroom_id INTEGER NOT NULL REFERENCES classrooms(id),
    student_id INTEGER NOT NULL REFERENCES profiles(id),
    PRIMARY KEY (classroom_id, student_id)
);

CREATE TABLE invites (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    token_hash TEXT NOT NULL UNIQUE,
    role_intent TEXT NOT NULL, -- parent|student|teacher
    email TEXT NOT NULL DEFAULT '',
    username TEXT NOT NULL DEFAULT '',
    display_name TEXT NOT NULL DEFAULT '',
    student_id INTEGER REFERENCES profiles(id),
    classroom_id INTEGER REFERENCES classrooms(id),
    inviter_sub TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending', -- pending|claimed|revoked
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    claimed_sub TEXT NOT NULL DEFAULT '',
    claimed_at INTEGER NOT NULL DEFAULT 0
);
