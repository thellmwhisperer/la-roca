UPDATE memories SET supersedes =
(SELECT new_id FROM memory_collapse_map WHERE old_id = supersedes)
WHERE supersedes IN (SELECT old_id FROM memory_collapse_map);
DELETE FROM memories WHERE id IN (SELECT old_id FROM memory_collapse_map);
UPDATE memories SET source_session =
(SELECT new_id FROM session_collapse_map WHERE old_id = source_session)
WHERE source_session IN (SELECT old_id FROM session_collapse_map);
