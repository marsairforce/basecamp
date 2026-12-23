-- Marsairforce's Basecamp, migration 001.
-- Identity model (fleet pattern): Janus owns identity; this app owns a
-- local profile side table keyed by the Janus `sub`. The student PIN
-- lives on the local profile, never in Janus.

CREATE TABLE app_users (
    sub TEXT PRIMARY KEY,
    username TEXT NOT NULL DEFAULT '',
    display_name TEXT NOT NULL DEFAULT '',
    picture TEXT,
    colour TEXT NOT NULL DEFAULT '#f59e0b',
    roles_json TEXT NOT NULL DEFAULT '[]',
    first_seen_at INTEGER NOT NULL,
    last_login_at INTEGER NOT NULL
);

CREATE TABLE profiles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    janus_sub TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    avatar TEXT NOT NULL DEFAULT '🏕️',
    kind TEXT NOT NULL DEFAULT 'student', -- student|parent|teacher|content_admin|site_admin
    pin_hash TEXT,
    pin_failures INTEGER NOT NULL DEFAULT 0,
    pin_locked_until INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    sub TEXT NOT NULL,
    profile_id INTEGER,
    auth_method TEXT NOT NULL DEFAULT 'oidc', -- oidc|pin|demo
    roles_json TEXT NOT NULL DEFAULT '[]',
    csrf_hash TEXT NOT NULL,
    janus_sid TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL
);

CREATE TABLE auth_flows (
    state_hash TEXT PRIMARY KEY,
    nonce TEXT NOT NULL,
    code_verifier TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE TABLE parent_links (
    parent_sub TEXT NOT NULL,
    student_id INTEGER NOT NULL REFERENCES profiles(id),
    PRIMARY KEY (parent_sub, student_id)
);

CREATE TABLE teacher_links (
    teacher_sub TEXT NOT NULL,
    student_id INTEGER NOT NULL REFERENCES profiles(id),
    class_name TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (teacher_sub, student_id)
);

-- Content: seed CSV + gitignored -user.csv overlay, DB is working store.
CREATE TABLE skills (
    slug TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    subject TEXT NOT NULL,        -- mathematics|language
    strand TEXT NOT NULL,
    grade INTEGER NOT NULL,       -- nominal Ontario grade; never shown to students
    expectation TEXT NOT NULL,    -- Ontario strand/expectation tag
    template TEXT NOT NULL,       -- choice|entry-number|entry-word|match|number-line
    params_json TEXT NOT NULL DEFAULT '{}',
    prereqs TEXT NOT NULL DEFAULT '', -- comma-separated slugs
    source TEXT NOT NULL DEFAULT 'seed', -- seed|user
    deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE words (
    word TEXT PRIMARY KEY,
    level INTEGER NOT NULL DEFAULT 1,
    kind TEXT NOT NULL DEFAULT 'sight', -- sight|vocab
    hint TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT 'seed',
    deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE attempts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    template TEXT NOT NULL,
    first_try_correct INTEGER NOT NULL,
    final_correct INTEGER NOT NULL,
    hints INTEGER NOT NULL DEFAULT 0,
    ms INTEGER NOT NULL DEFAULT 0,
    misconception TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

CREATE TABLE mastery (
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'unseen', -- unseen|introduced|practising|shaky|solid|review
    attempts INTEGER NOT NULL DEFAULT 0,
    first_correct INTEGER NOT NULL DEFAULT 0,
    best_accuracy REAL NOT NULL DEFAULT 0,
    last_at INTEGER NOT NULL DEFAULT 0,
    solid_at INTEGER NOT NULL DEFAULT 0,
    review_due INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (student_id, skill)
);

CREATE TABLE sets_completed (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    subject TEXT NOT NULL,
    items INTEGER NOT NULL,
    accuracy REAL NOT NULL,
    avg_ms INTEGER NOT NULL,
    coins INTEGER NOT NULL DEFAULT 0,
    credit_minutes REAL NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    day TEXT NOT NULL
);

CREATE TABLE badges (
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    awarded_at INTEGER NOT NULL,
    PRIMARY KEY (student_id, skill)
);

CREATE TABLE goals (
    student_id INTEGER PRIMARY KEY,
    minutes_math INTEGER NOT NULL DEFAULT 15,
    minutes_language INTEGER NOT NULL DEFAULT 15,
    days_per_week INTEGER NOT NULL DEFAULT 5
);

CREATE TABLE recommendations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    by_sub TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    done INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE rewards (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_sub TEXT NOT NULL,
    student_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    price INTEGER NOT NULL,
    stock INTEGER NOT NULL DEFAULT -1, -- -1 unlimited
    cooldown_days INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);

CREATE TABLE redemptions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    reward_id INTEGER NOT NULL,
    student_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    price INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending', -- pending|fulfilled|refunded
    created_at INTEGER NOT NULL,
    decided_at INTEGER NOT NULL DEFAULT 0
);

-- Immutable coin ledger: balance is always SUM(delta), never a stored
-- number that can drift from its history.
CREATE TABLE ledger (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id INTEGER NOT NULL,
    delta INTEGER NOT NULL,
    reason TEXT NOT NULL,
    ref TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

CREATE TABLE module_best (
    student_id INTEGER NOT NULL,
    skill TEXT NOT NULL,
    best_accuracy REAL NOT NULL DEFAULT 0,
    best_avg_ms INTEGER NOT NULL DEFAULT 0,
    coins_paid INTEGER NOT NULL DEFAULT 0,
    speed_bonus_paid INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (student_id, skill)
);

CREATE TABLE plan_days (
    student_id INTEGER NOT NULL,
    day TEXT NOT NULL,
    completed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (student_id, day)
);

CREATE TABLE notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sub TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    read_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
