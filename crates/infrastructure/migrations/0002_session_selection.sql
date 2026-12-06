-- Migration 2: the selection anchor of each session tab (M2-06). NULL means a
-- collapsed selection at the cursor. Non-destructive: columns are only added.
ALTER TABLE session_tab ADD COLUMN anchor_line INTEGER CHECK (anchor_line IS NULL OR anchor_line >= 0);
ALTER TABLE session_tab ADD COLUMN anchor_character INTEGER CHECK (anchor_character IS NULL OR anchor_character >= 0);
