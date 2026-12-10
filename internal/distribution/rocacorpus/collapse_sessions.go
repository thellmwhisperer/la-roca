package rocacorpus

import (
	"context"
	"database/sql"
	"encoding/json"

	"github.com/thellmwhisperer/la-roca/internal/distribution/bundledplugin"
	"github.com/thellmwhisperer/la-roca/internal/store/exactdedup"
)

type SessionCollapseReport struct {
	Applied bool                   `json:"applied"`
	Groups  []SessionCollapseGroup `json:"groups"`
}

type SessionCollapseGroup struct {
	Stem      string   `json:"stem"`
	StartedAt *string  `json:"started_at"`
	Title     *string  `json:"title"`
	IDs       []string `json:"session_ids"`
	Keep      string   `json:"keep"`
	Status    string   `json:"status"`
	Remove    []string `json:"remove"`
	Exchanges int      `json:"exchanges_to_remove"`
}

// CollapseSessions compares only current exchanges. Archive and vector data are
// outside this repair; ordinary DELETE triggers maintain the current FTS data.
func CollapseSessions(ctx context.Context, path string, apply bool) (SessionCollapseReport, error) {
	var result SessionCollapseReport
	db, err := bundledplugin.OpenDatabase(path, !apply)
	if err != nil {
		return result, err
	}
	defer db.Close()
	if err := ensureCorpusOwned(ctx, db); err != nil {
		return result, err
	}
	tx, err := db.BeginTx(ctx, nil)
	var report string
	if err == nil {
		defer tx.Rollback()
		// The temporary plan and all deletes share one snapshot. A concurrent writer
		// cannot change a copy between comparison and deletion without failing the write.
		_, err = tx.ExecContext(ctx, `CREATE TEMP TABLE sibling_plan AS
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

		UPDATE sibling_plan SET whole = 1 WHERE uncontained AND session_id <> keep_id AND (EXISTS (
		  SELECT tool_name, tool_params_summary, had_error, error_message, initiative_type
		  FROM tool_uses child WHERE child.session_id = sibling_plan.session_id AND NOT EXISTS (
		    SELECT 1 FROM session_exchange_moves moves
		    WHERE moves.session_id = child.session_id AND moves.exchange_number = child.exchange_number)
		  EXCEPT
		  SELECT tool_name, tool_params_summary, had_error, error_message, initiative_type
		  FROM tool_uses WHERE session_id = sibling_plan.keep_id
		  EXCEPT
		  SELECT moved.tool_name, moved.tool_params_summary, moved.had_error, moved.error_message, moved.initiative_type
		  FROM session_exchange_moves moves JOIN tool_uses moved
		    ON moved.session_id = moves.session_id AND moved.exchange_number = moves.exchange_number
		  WHERE moves.keep_id = sibling_plan.keep_id
		) OR EXISTS (
		  SELECT full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
		  FROM thinking_blocks child WHERE child.session_id = sibling_plan.session_id AND NOT EXISTS (
		    SELECT 1 FROM session_exchange_moves moves
		    WHERE moves.session_id = child.session_id AND moves.exchange_number = child.exchange_number)
		  EXCEPT
		  SELECT full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
		  FROM thinking_blocks WHERE session_id = sibling_plan.keep_id
		  EXCEPT
		  SELECT moved.full_text, moved.position_in_session, moved.depth, moved.caution_ratio, moved.word_count, moved.is_after_compaction
		  FROM session_exchange_moves moves JOIN thinking_blocks moved
		    ON moved.session_id = moves.session_id AND moved.exchange_number = moves.exchange_number
		  WHERE moves.keep_id = sibling_plan.keep_id
		));
		DELETE FROM session_exchange_moves WHERE session_id IN (SELECT session_id FROM sibling_plan WHERE whole)`)
	}
	if err == nil {
		err = tx.QueryRowContext(ctx, `SELECT json_object('applied', json(CASE WHEN ? THEN 'true' ELSE 'false' END), 'groups', json_group_array(json(group_report)))
		  FROM (SELECT json_object('stem', stem, 'started_at', started_at, 'title', title,
		    'session_ids', json_group_array(session_id), 'keep', keep_id,
		    'status', CASE WHEN MAX(uncontained) THEN 'uncontained' WHEN differs THEN 'different' ELSE 'collapse' END,
		    'remove', json_group_array(session_id) FILTER (WHERE session_id <> keep_id AND NOT whole),
		    'exchanges_to_remove', SUM(CASE WHEN session_id <> keep_id AND NOT whole THEN turns ELSE 0 END)
		      - (SELECT COUNT(*) FROM session_exchange_moves moves WHERE moves.keep_id = plan.keep_id)) AS group_report
		  FROM (SELECT * FROM sibling_plan ORDER BY session_id) plan
		  GROUP BY keep_id ORDER BY stem, started_at, title, id_length, source_agent)`,
			apply).Scan(&report)
	}
	if err == nil {
		err = json.Unmarshal([]byte(report), &result)
	}
	if err == nil && apply {
		err = collapseSessionData(ctx, tx)
	}
	if err == nil {
		err = tx.Commit()
	}
	return result, err
}

func collapseSessionData(ctx context.Context, tx *sql.Tx) (err error) {
	_, err = tx.ExecContext(ctx, `CREATE TEMP TABLE session_collapse_map AS
		SELECT session_id AS old_id, keep_id AS new_id, cross_id, uncontained FROM sibling_plan
		WHERE session_id <> keep_id AND NOT whole;
		UPDATE exchanges SET session_id = moves.keep_id, exchange_number = moves.new_number
		FROM session_exchange_moves moves WHERE exchanges.id = moves.id;
		UPDATE thinking_blocks SET session_id = moves.keep_id, exchange_number = moves.new_number
		FROM session_exchange_moves moves WHERE thinking_blocks.session_id = moves.session_id
		  AND thinking_blocks.exchange_number = moves.exchange_number;
		UPDATE tool_uses SET session_id = moves.keep_id, exchange_number = moves.new_number
		FROM session_exchange_moves moves WHERE tool_uses.session_id = moves.session_id
		  AND tool_uses.exchange_number = moves.exchange_number`)
	var sessionRemaps string
	if err == nil {
		err = tx.QueryRowContext(ctx, `SELECT json_group_object(old_id, new_id) FROM session_collapse_map WHERE cross_id OR uncontained`).Scan(&sessionRemaps)
	}
	if err == nil && sessionRemaps != "{}" {
		err = exactdedup.RecordSessionRemaps(ctx, tx, sessionRemaps)
	}
	for _, remap := range []struct{ table, mapping, query string }{
		{"session_id_remaps", "session_collapse_map", ""},
		{"exchange_id_remaps", "exchange_collapse_map", `SELECT removed.id AS old_id,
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
		GROUP BY removed.id`},
		{"thinking_block_id_remaps", "thinking_collapse_map", `SELECT removed.id AS old_id,
		  COALESCE(MIN(CASE WHEN kept.exchange_number IS removed.exchange_number THEN kept.id END), MIN(kept.id)) AS new_id
		FROM thinking_blocks removed JOIN session_collapse_map sessions ON sessions.old_id = removed.session_id
		LEFT JOIN thinking_blocks kept ON kept.session_id = sessions.new_id AND kept.full_text IS removed.full_text
		WHERE removed.id IN (SELECT canonical_id FROM thinking_block_id_remaps)
		GROUP BY removed.id`},
	} {
		if err == nil {
			var present bool
			present, err = tableExists(tx, remap.table)
			if err == nil && present && remap.query != "" {
				_, err = tx.ExecContext(ctx, `CREATE TEMP TABLE `+remap.mapping+` AS `+remap.query)
			}
			if err == nil && present {
				_, err = tx.ExecContext(ctx, `UPDATE `+remap.table+` SET canonical_id =
				(SELECT new_id FROM `+remap.mapping+` WHERE old_id = canonical_id)
				WHERE canonical_id IN (SELECT old_id FROM `+remap.mapping+` WHERE new_id IS NOT NULL);
				DELETE FROM `+remap.table+`
				WHERE canonical_id IN (SELECT old_id FROM `+remap.mapping+` WHERE new_id IS NULL)`)
			}
		}
	}
	var memoriesPresent bool
	if err == nil {
		memoriesPresent, err = tableExists(tx, "memories")
	}
	if err == nil && memoriesPresent {
		var conditions string
		err = tx.QueryRowContext(ctx, `SELECT COALESCE(group_concat(
			' AND duplicate."' || name || '" IS kept."' || name || '"', ''), '')
			FROM pragma_table_info('memories')
			WHERE name NOT IN ('id', 'created_at', 'source_session')`).Scan(&conditions)
		if err == nil {
			_, err = tx.ExecContext(ctx, `CREATE TEMP TABLE memory_collapse_map AS
			SELECT duplicate.id AS old_id, MIN(kept.id) AS new_id FROM memories duplicate
			JOIN session_collapse_map sessions ON duplicate.source_session = sessions.old_id
			JOIN memories kept ON kept.source_session = sessions.new_id`+conditions+`
			GROUP BY duplicate.id`)
		}
		var remapsPresent bool
		if err == nil {
			remapsPresent, err = tableExists(tx, "memory_id_remaps")
		}
		if err == nil && remapsPresent {
			_, err = tx.ExecContext(ctx, `UPDATE memory_id_remaps SET canonical_id =
				(SELECT new_id FROM memory_collapse_map WHERE old_id = canonical_id)
				WHERE canonical_id IN (SELECT old_id FROM memory_collapse_map)`)
		}
		if err == nil {
			_, err = tx.ExecContext(ctx, `UPDATE memories SET supersedes =
			(SELECT new_id FROM memory_collapse_map WHERE old_id = supersedes)
			WHERE supersedes IN (SELECT old_id FROM memory_collapse_map);
			DELETE FROM memories WHERE id IN (SELECT old_id FROM memory_collapse_map);
			UPDATE memories SET source_session =
			(SELECT new_id FROM session_collapse_map WHERE old_id = source_session)
			WHERE source_session IN (SELECT old_id FROM session_collapse_map)`)
		}
	}
	if err == nil {
		_, err = tx.ExecContext(ctx, `DELETE FROM thinking_blocks WHERE session_id IN (`+removableSiblings+`);
			DELETE FROM tool_uses WHERE session_id IN (`+removableSiblings+`);
			DELETE FROM exchanges WHERE session_id IN (`+removableSiblings+`);
			DELETE FROM sessions WHERE session_id IN (`+removableSiblings+`);`)
	}
	return err
}

const removableSiblings = `SELECT old_id FROM session_collapse_map`
