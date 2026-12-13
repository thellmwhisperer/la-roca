CREATE TEMP TABLE exchange_collapse_map AS
SELECT removed.id AS old_id,
  COALESCE(MIN(CASE WHEN kept.human_text IS removed.human_text AND kept.agent_text IS removed.agent_text
      AND kept.exchange_number IS removed.exchange_number THEN kept.id END),
    MIN(CASE WHEN kept.human_text IS removed.human_text AND kept.agent_text IS removed.agent_text THEN kept.id END),
    MIN(CASE WHEN kept.exchange_number IS removed.exchange_number THEN kept.id END), MIN(kept.id)) AS new_id
FROM exchanges removed JOIN session_collapse_map sessions ON sessions.old_id = removed.session_id
LEFT JOIN exchanges kept ON kept.session_id = sessions.new_id
  AND (COALESCE(removed.human_text, '') = ''
    OR instr(CAST(kept.human_text AS BLOB), CAST(removed.human_text AS BLOB)) > 0)
  AND (COALESCE(removed.agent_text, '') = ''
    OR instr(CAST(kept.agent_text AS BLOB), CAST(removed.agent_text AS BLOB)) > 0)
WHERE removed.id IN (SELECT canonical_id FROM exchange_id_remaps)
GROUP BY removed.id;
