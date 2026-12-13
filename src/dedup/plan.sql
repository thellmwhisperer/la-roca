CREATE TEMP TABLE sibling_plan AS
WITH RECURSIVE candidates AS (
  SELECT session_id, substr(session_id, 1, length(session_id) - 1) AS stem,
    length(session_id) AS id_length, source_agent, started_at, title
  FROM sessions WHERE length(session_id) > 0
), siblings AS (
  SELECT *, COUNT(*) OVER (PARTITION BY stem, id_length, source_agent, started_at, title) AS copies,
    source_agent <> '' AND started_at <> ''
      AND MIN(stem) OVER start_group <> MAX(stem) OVER start_group AS compare_unrelated
  FROM candidates
  WINDOW start_group AS (PARTITION BY source_agent, started_at)
), scored AS (
  SELECT s.*, COUNT(e.id) AS turns,
    SUM(COALESCE(length(e.human_text), 0) + COALESCE(length(e.agent_text), 0)) AS characters,
    MAX(e.human_text <> '' OR e.agent_text <> '') AS has_text
  FROM siblings s
  LEFT JOIN exchanges e ON e.session_id = s.session_id
  WHERE s.copies > 1 OR s.compare_unrelated
  GROUP BY s.session_id
), ranked AS (
  SELECT *, FIRST_VALUE(session_id) OVER (
    PARTITION BY stem, id_length, source_agent, started_at, title ORDER BY turns DESC, characters DESC, session_id
  ) AS sibling_keep, ROW_NUMBER() OVER (
    PARTITION BY source_agent, started_at ORDER BY turns DESC, characters DESC, session_id
  ) AS rank
  FROM scored
), pairs AS (
  SELECT session_id, sibling_keep AS keep_id, 0 AS cross_id FROM ranked
  WHERE session_id <> sibling_keep
  UNION ALL
  SELECT copy.session_id, kept.session_id, 1 FROM ranked copy JOIN ranked kept
    ON copy.source_agent = kept.source_agent AND copy.started_at = kept.started_at
    AND kept.rank < copy.rank AND copy.stem <> kept.stem
  WHERE copy.compare_unrelated AND copy.has_text
), compared AS MATERIALIZED (
  SELECT pairs.*, EXISTS (
    SELECT 1 FROM exchanges removed WHERE removed.session_id = pairs.session_id
    AND (
      (removed.human_text <> '' AND NOT EXISTS (
        SELECT 1 FROM exchanges e WHERE e.session_id = pairs.keep_id
          AND instr(CAST(e.human_text AS BLOB), CAST(removed.human_text AS BLOB)) > 0
      )) OR
      (removed.agent_text <> '' AND NOT EXISTS (
        SELECT 1 FROM exchanges e WHERE e.session_id = pairs.keep_id
          AND instr(CAST(e.agent_text AS BLOB), CAST(removed.agent_text AS BLOB)) > 0
      ))
    )
  ) AS uncontained
  FROM pairs
), preferred AS (
  SELECT compared.*, ROW_NUMBER() OVER (
    PARTITION BY compared.session_id ORDER BY uncontained, cross_id, kept.rank
  ) AS preference
  FROM compared JOIN ranked kept ON kept.session_id = compared.keep_id WHERE NOT cross_id OR NOT uncontained
), links AS (
  SELECT session_id, keep_id, cross_id, uncontained FROM preferred WHERE preference = 1
), paths AS (
  -- Each link goes to a higher ranked copy. Follow it to a session that survives.
  SELECT * FROM links
  UNION ALL
  SELECT paths.session_id, links.keep_id, paths.cross_id OR links.cross_id, paths.uncontained OR links.uncontained
  FROM paths JOIN links ON links.session_id = paths.keep_id
), removals AS (
  SELECT * FROM paths WHERE keep_id NOT IN (SELECT session_id FROM links)
), copies AS (
  SELECT copy.session_id, copy.turns, COALESCE(removed.cross_id, 0) AS cross_id,
    COALESCE(removed.keep_id, copy.session_id) AS keep_id,
    COALESCE(removed.uncontained, 0) AS uncontained
  FROM ranked copy
  LEFT JOIN removals removed ON removed.session_id = copy.session_id
  WHERE copy.copies > 1 OR removed.keep_id IS NOT NULL OR copy.session_id IN (SELECT keep_id FROM removals)
)
SELECT copies.*, kept.stem, kept.id_length, kept.source_agent, kept.started_at, kept.title,
  MAX(CASE WHEN copies.turns > 0 AND copies.session_id <> keep_id THEN EXISTS (
    SELECT 1 FROM exchanges e WHERE e.session_id IN (copies.session_id, copies.keep_id)
    GROUP BY exchange_number, human_text, agent_text
    HAVING COUNT(*) FILTER (WHERE e.session_id = copies.session_id)
      <> COUNT(*) FILTER (WHERE e.session_id = copies.keep_id)
  ) ELSE 0 END) OVER (PARTITION BY keep_id) AS differs, 0 AS whole
FROM copies JOIN ranked kept ON kept.session_id = copies.keep_id;

CREATE TEMP TABLE session_exchange_moves AS
WITH sources AS MATERIALIZED (
  SELECT e.id, e.session_id, e.exchange_number, e.human_text, e.agent_text, plan.keep_id,
    plan.session_id = plan.keep_id AS kept
  FROM sibling_plan plan JOIN exchanges e ON e.session_id = plan.session_id
  WHERE plan.uncontained OR (plan.session_id = plan.keep_id
    AND plan.keep_id IN (SELECT keep_id FROM sibling_plan WHERE uncontained))
)
SELECT id, session_id, keep_id, exchange_number,
  CASE WHEN exchange_number IS NOT NULL THEN MAX(
    COALESCE((SELECT MAX(exchange_number) FROM exchanges WHERE session_id = removed.keep_id), 0),
    COALESCE((SELECT MAX(exchange_number) FROM thinking_blocks WHERE session_id = removed.keep_id), 0),
    COALESCE((SELECT MAX(exchange_number) FROM tool_uses WHERE session_id = removed.keep_id), 0)
  ) + DENSE_RANK() OVER (PARTITION BY keep_id ORDER BY session_id, exchange_number) END AS new_number
FROM sources removed
-- An earlier copy can supply a text too. Its text is either moved or
-- already contained in the kept session or an earlier copy in turn.
WHERE NOT removed.kept AND (
  (removed.human_text <> '' AND NOT EXISTS (
    SELECT 1 FROM sources e WHERE e.keep_id = removed.keep_id AND (e.kept OR e.session_id < removed.session_id)
      AND instr(CAST(e.human_text AS BLOB), CAST(removed.human_text AS BLOB)) > 0
  )) OR
  (removed.agent_text <> '' AND NOT EXISTS (
    SELECT 1 FROM sources e WHERE e.keep_id = removed.keep_id AND (e.kept OR e.session_id < removed.session_id)
      AND instr(CAST(e.agent_text AS BLOB), CAST(removed.agent_text AS BLOB)) > 0
  ))
);

UPDATE sibling_plan SET whole = 1 WHERE session_id <> keep_id AND (EXISTS (
  SELECT tool_name, tool_params_summary
  FROM tool_uses child WHERE child.session_id = sibling_plan.session_id AND NOT EXISTS (
    SELECT 1 FROM session_exchange_moves moves
    WHERE moves.session_id = child.session_id AND moves.exchange_number = child.exchange_number)
  EXCEPT
  SELECT tool_name, tool_params_summary
  FROM tool_uses WHERE session_id = sibling_plan.keep_id
  EXCEPT
  SELECT tool_name, NULL
  FROM tool_uses WHERE session_id = sibling_plan.keep_id
  EXCEPT
  SELECT moved.tool_name, moved.tool_params_summary
  FROM session_exchange_moves moves JOIN tool_uses moved
    ON moved.session_id = moves.session_id AND moved.exchange_number = moves.exchange_number
  WHERE moves.keep_id = sibling_plan.keep_id
  EXCEPT
  SELECT moved.tool_name, NULL
  FROM session_exchange_moves moves JOIN tool_uses moved
    ON moved.session_id = moves.session_id AND moved.exchange_number = moves.exchange_number
  WHERE moves.keep_id = sibling_plan.keep_id
) OR EXISTS (
  SELECT full_text
  FROM thinking_blocks child WHERE child.session_id = sibling_plan.session_id AND child.full_text IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM session_exchange_moves moves
    WHERE moves.session_id = child.session_id AND moves.exchange_number = child.exchange_number)
  EXCEPT
  SELECT full_text
  FROM thinking_blocks WHERE session_id = sibling_plan.keep_id
  EXCEPT
  SELECT moved.full_text
  FROM session_exchange_moves moves JOIN thinking_blocks moved
    ON moved.session_id = moves.session_id AND moved.exchange_number = moves.exchange_number
  WHERE moves.keep_id = sibling_plan.keep_id
));
DELETE FROM session_exchange_moves WHERE session_id IN (SELECT session_id FROM sibling_plan WHERE whole);
