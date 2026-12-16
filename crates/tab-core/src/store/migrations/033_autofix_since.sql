-- General PR comments have no resolved state. Only deliver new discussion.
ALTER TABLE autofix ADD COLUMN enabled_at TEXT;
UPDATE autofix SET enabled_at = COALESCE(checked_at, active_at);
