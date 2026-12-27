-- Migration 010: tombstone fields for boards and schools
-- (Travis, 2026-12-26: name/slug, description, address, phone,
-- email, website — parity between board and school). Slug is
-- unique (boards globally, schools within their board), auto-
-- derived from name when blank; existing rows (OCDSB, Default
-- School Board/School) backfill at startup in
-- ensure_default_taxonomy, so slug starts '' here and the
-- partial unique index only bites once a slug is set.
ALTER TABLE school_boards ADD COLUMN slug TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN city TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN address TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN phone TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN email TEXT NOT NULL DEFAULT '';
ALTER TABLE school_boards ADD COLUMN website TEXT NOT NULL DEFAULT '';
ALTER TABLE schools ADD COLUMN slug TEXT NOT NULL DEFAULT '';
ALTER TABLE schools ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE schools ADD COLUMN phone TEXT NOT NULL DEFAULT '';
ALTER TABLE schools ADD COLUMN email TEXT NOT NULL DEFAULT '';
ALTER TABLE schools ADD COLUMN website TEXT NOT NULL DEFAULT '';
CREATE UNIQUE INDEX school_boards_slug_unique ON school_boards(slug) WHERE slug <> '';
CREATE UNIQUE INDEX schools_board_slug_unique ON schools(board_id, slug) WHERE slug <> '';
