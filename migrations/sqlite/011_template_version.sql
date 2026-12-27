-- Skills record the template version they were authored against
-- (WordPress-plugin-like lifecycle; docs/CONTENT.md). Existing
-- skills were authored against registry v1.
ALTER TABLE skills ADD COLUMN template_version TEXT NOT NULL DEFAULT '1.0.0';
