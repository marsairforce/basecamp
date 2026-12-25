-- Migration 004: bank-ledger report card.
-- Assignments record who sent them (teacher|parent) and link to
-- the completed set that fulfilled them; completed sets record
-- their source (teacher|parent|plan|self; '' = pre-ledger row,
-- source genuinely unknown and shown as such).

ALTER TABLE recommendations ADD COLUMN source TEXT NOT NULL DEFAULT '';
ALTER TABLE recommendations ADD COLUMN done_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recommendations ADD COLUMN set_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recommendations ADD COLUMN classroom_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recommendations ADD COLUMN classroom_name TEXT NOT NULL DEFAULT '';
ALTER TABLE sets_completed ADD COLUMN source TEXT NOT NULL DEFAULT '';
ALTER TABLE sets_completed ADD COLUMN recommendation_id INTEGER NOT NULL DEFAULT 0;

-- Backfill assignment source where the link tables prove it.
UPDATE recommendations SET source = 'teacher'
 WHERE source = '' AND EXISTS (
   SELECT 1 FROM teacher_links
    WHERE teacher_links.teacher_sub = recommendations.by_sub
      AND teacher_links.student_id = recommendations.student_id);
UPDATE recommendations SET source = 'parent'
 WHERE source = '' AND EXISTS (
   SELECT 1 FROM parent_links
    WHERE parent_links.parent_sub = recommendations.by_sub
      AND parent_links.student_id = recommendations.student_id);

-- The ledger attaches to the STUDENT, not the classroom: rows
-- above snapshot the assigning classroom/teacher as context, and
-- roster removal / classroom deletion never touch attempts,
-- sets_completed, or recommendations (see PATTERNS.md).
