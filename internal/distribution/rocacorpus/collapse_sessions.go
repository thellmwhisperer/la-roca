package rocacorpus

import (
	"context"
	"database/sql"
	"encoding/json"

	"github.com/thellmwhisperer/la-roca/internal/distribution/bundledplugin"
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
		WITH candidates AS (
		  SELECT session_id, substr(session_id, 1, length(session_id) - 1) AS stem,
		    length(session_id) AS id_length, source_agent, started_at, title
		  FROM sessions WHERE length(session_id) > 0
		), siblings AS (
		  SELECT *, COUNT(*) OVER (PARTITION BY stem, id_length, source_agent, started_at, title) AS copies
		  FROM candidates
		), scored AS (
		  SELECT s.*, COUNT(e.id) AS turns,
		    SUM(COALESCE(length(e.human_text), 0) + COALESCE(length(e.agent_text), 0)) AS characters
		  FROM siblings s
		  LEFT JOIN exchanges e ON e.session_id = s.session_id
		  WHERE s.copies > 1
		  GROUP BY s.session_id
		), copies AS (
		  SELECT stem, id_length, source_agent, started_at, title, session_id, turns, FIRST_VALUE(session_id) OVER (
		    PARTITION BY stem, id_length, source_agent, started_at, title ORDER BY turns DESC, characters DESC, session_id
		  ) AS keep_id
		  FROM scored
		)
		SELECT *, MAX(CASE WHEN turns > 0 AND session_id <> keep_id THEN EXISTS (
		  SELECT 1 FROM exchanges e WHERE e.session_id IN (copies.session_id, copies.keep_id)
		  GROUP BY exchange_number, human_text, agent_text
		  HAVING COUNT(*) FILTER (WHERE e.session_id = copies.session_id)
		    <> COUNT(*) FILTER (WHERE e.session_id = copies.keep_id)
		) ELSE 0 END)
		  OVER (PARTITION BY stem, id_length, source_agent, started_at, title) AS differs,
		  session_id <> keep_id AND EXISTS (
		    SELECT 1 FROM exchanges removed WHERE removed.session_id = copies.session_id
		    AND (
		      (removed.human_text <> '' AND NOT EXISTS (
		        SELECT 1 FROM exchanges kept WHERE kept.session_id = copies.keep_id
		          AND instr(CAST(kept.human_text AS BLOB), CAST(removed.human_text AS BLOB)) > 0
		      )) OR
		      (removed.agent_text <> '' AND NOT EXISTS (
		        SELECT 1 FROM exchanges kept WHERE kept.session_id = copies.keep_id
		          AND instr(CAST(kept.agent_text AS BLOB), CAST(removed.agent_text AS BLOB)) > 0
		      ))
		    )
		  ) AS uncontained
		FROM copies`)
	}
	if err == nil {
		err = tx.QueryRowContext(ctx, `SELECT json_object('applied', json(CASE WHEN ? THEN 'true' ELSE 'false' END), 'groups', json_group_array(json(group_report)))
		  FROM (SELECT json_object('stem', stem, 'started_at', started_at, 'title', title,
		    'session_ids', json_group_array(session_id), 'keep', keep_id,
		    'status', CASE WHEN MAX(uncontained) THEN 'uncontained' WHEN differs THEN 'different' ELSE 'collapse' END,
		    'remove', json_group_array(session_id) FILTER (WHERE session_id <> keep_id AND NOT uncontained),
		    'exchanges_to_remove', SUM(CASE WHEN session_id <> keep_id AND NOT uncontained THEN turns ELSE 0 END)) AS group_report
		  FROM (SELECT * FROM sibling_plan ORDER BY session_id)
		  GROUP BY stem, id_length, source_agent, started_at, title
		  ORDER BY stem, started_at, title, id_length, source_agent)`,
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
		SELECT session_id AS old_id, keep_id AS new_id FROM sibling_plan
		WHERE session_id <> keep_id AND NOT uncontained`)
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
