package ingest

import (
	"context"
	"database/sql"

	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

// Follow explicit metadata links to the current CLI id. A cycle has no leaf;
// an ancestor with competing leaves has no unambiguous surviving session.
const desktopRewindPairs = `
	WITH RECURSIVE links(parent, child) AS (
		SELECT (CASE WHEN substr(s.session_id, 1, length(s.machine) + 1) = s.machine || '/'
			THEN s.machine || '/' ELSE '' END) || ancestor.key, s.session_id
		FROM sessions s, json_each(CASE WHEN json_valid(s.metadata) THEN s.metadata END, '$.desktop_rewind_parents') ancestor
		WHERE s.source_agent = 'claude-desktop'
	), lineage(parent, child) AS (
		SELECT parent, child FROM links
		UNION
		SELECT lineage.parent, links.child FROM lineage JOIN links ON links.parent = lineage.child
	)
	SELECT lineage.parent, MIN(lineage.child) AS child,
		json_array(p.source_agent, p.project, p.started_at, p.ended_at,
			p.duration_minutes, p.title, p.metadata, p.source_surface, p.machine) AS payload
	FROM lineage JOIN sessions p ON p.session_id = lineage.parent
	WHERE p.source_agent IN ('claude', 'claude-desktop')
		AND lineage.child NOT IN (SELECT parent FROM links)
	GROUP BY lineage.parent
	HAVING COUNT(*) = 1 AND EXISTS (SELECT 1 FROM exchanges WHERE session_id = lineage.child)
	ORDER BY lineage.parent`

func reconcileDesktopRewinds(ctx context.Context, db Database) error {
	pairs, err := queryRows(ctx, db.SQL(), desktopRewindPairs)
	if err == nil && len(pairs) > 0 {
		err = db.Write(ctx, func(tx *sql.Tx) error {
			pairs, err := queryRows(ctx, tx, desktopRewindPairs)
			w := &writer{tx: tx}
			for i := 0; err == nil && i < len(pairs); i++ {
				err = w.foldDesktopRewind(ctx, pairs[i])
			}
			return err
		})
	}
	return err
}

func (w *writer) foldDesktopRewind(ctx context.Context, pair row) error {
	parent, child := pair.text("parent"), pair.text("child")
	args := []any{sql.Named("parent", parent), sql.Named("child", child),
		sql.Named("payload", framedDigest(pair.text("payload"))),
		sql.Named("digest", framedDigest(parent, child, pair.text("payload")))}
	_, err := w.tx.ExecContext(ctx, desktopRewindPlan, args...)
	references := []struct{ table, update string }{
		{"exchange_id_remaps", `UPDATE exchange_id_remaps SET canonical_id = (
			SELECT keep_id FROM rewind_turns WHERE old_id = canonical_id)
			WHERE canonical_id IN (SELECT old_id FROM rewind_turns WHERE keep_id IS NOT NULL)`},
		{"thinking_block_id_remaps", `UPDATE thinking_block_id_remaps SET canonical_id = (
			SELECT MIN(c.id) FROM thinking_blocks p JOIN thinking_blocks c
			ON c.session_id = $child AND c.full_text IS p.full_text
				AND c.exchange_number IS (SELECT new_number FROM rewind_turns WHERE old_number IS p.exchange_number)
			WHERE p.id = canonical_id)
			WHERE canonical_id IN (SELECT id FROM thinking_blocks WHERE session_id = $parent)`},
	}
	for i := 0; err == nil && i < len(references); i++ {
		reference := references[i]
		var present bool
		present, err = w.tableExists(ctx, reference.table)
		if present && err == nil {
			_, err = w.tx.ExecContext(ctx, reference.update, args...)
		}
	}
	if err == nil {
		_, err = w.tx.ExecContext(ctx, desktopRewindFinish, args...)
	}
	return err
}

// Copy matches are paired one for one so a repeated turn within a transcript
// keeps its multiplicity. The surviving rows retain their original timestamps.
const desktopRewindPlan = `
	CREATE TEMP TABLE rewind_turns AS
	WITH turns AS (
		SELECT id, session_id, exchange_number, human_text, agent_text, human_timestamp,
			CASE WHEN human_timestamp IS NULL THEN agent_timestamp END AS fallback_timestamp,
			row_number() OVER (PARTITION BY session_id, human_text, agent_text, human_timestamp,
				CASE WHEN human_timestamp IS NULL THEN agent_timestamp END
				ORDER BY exchange_number, id) AS occurrence
		FROM exchanges WHERE session_id IN ($parent, $child)
	)
	SELECT p.id AS old_id, p.exchange_number AS old_number, c.id AS keep_id,
		COALESCE(c.exchange_number,
			(SELECT COALESCE(MAX(exchange_number), 0) FROM exchanges WHERE session_id = $child)
			+ SUM(c.id IS NULL) OVER (ORDER BY p.exchange_number, p.id)) AS new_number
	FROM turns p LEFT JOIN turns c ON c.session_id = $child
		AND c.human_text IS p.human_text AND c.agent_text IS p.agent_text
		AND c.human_timestamp IS p.human_timestamp AND c.fallback_timestamp IS p.fallback_timestamp
		AND c.occurrence = p.occurrence
	WHERE p.session_id = $parent;

	UPDATE OR IGNORE thinking_blocks AS p SET session_id = $child,
		exchange_number = (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
	WHERE session_id = $parent;
`

// The audit tables use the existing session-remap schema, including on homes
// where standalone exact dedup has never populated the ledger.
const desktopRewindFinish = `
	CREATE TABLE IF NOT EXISTS dedup_runs (
		run_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, started_at TEXT NOT NULL, committed_at TEXT
	);
	CREATE TABLE IF NOT EXISTS session_id_remaps (
		old_id TEXT PRIMARY KEY, canonical_id TEXT NOT NULL REFERENCES sessions(session_id),
		dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		mapped_at TEXT NOT NULL DEFAULT (datetime('now'))
	);
	INSERT OR IGNORE INTO dedup_runs VALUES (
		'desktop-rewind/' || $digest, $digest, datetime('now'), datetime('now')
	);
	UPDATE session_id_remaps SET canonical_id = $child WHERE canonical_id = $parent;
	INSERT INTO session_id_remaps (old_id, canonical_id, dedup_run_id, payload_sha256)
	VALUES ($parent, $child, 'desktop-rewind/' || $digest, $payload)
	ON CONFLICT(old_id) DO UPDATE SET canonical_id = excluded.canonical_id;

	UPDATE sessions AS c SET metadata = json_patch(c.metadata, json_object(
		'desktop_rewind_parents', json_patch(
			COALESCE((SELECT json_extract(metadata, '$.desktop_rewind_parents')
				FROM sessions WHERE session_id = $parent AND json_valid(metadata)), '{}'),
			json_object(CASE WHEN substr($parent, 1, length(c.machine) + 1) = c.machine || '/'
				THEN substr($parent, length(c.machine) + 2) ELSE $parent END, json('true'))),
		'desktop_rewind_tail', COALESCE(json_extract(c.metadata, '$.desktop_rewind_tail'),
			(SELECT MIN(new_number) FROM rewind_turns WHERE keep_id IS NULL))))
	WHERE c.session_id = $child;

	DELETE FROM tool_uses AS p WHERE p.session_id = $parent AND EXISTS (
		SELECT 1 FROM tool_uses c
		WHERE c.session_id = $child
			AND c.exchange_number IS (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
			AND c.tool_name IS p.tool_name AND c.tool_params_summary IS p.tool_params_summary
			AND c.had_error IS p.had_error AND c.error_message IS p.error_message AND c.initiative_type IS p.initiative_type
	);
	UPDATE tool_uses AS p SET session_id = $child,
		exchange_number = (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
	WHERE session_id = $parent;
	DELETE FROM thinking_blocks WHERE session_id = $parent;
	DELETE FROM exchanges WHERE id IN (SELECT old_id FROM rewind_turns WHERE keep_id IS NOT NULL);
	UPDATE exchanges AS p SET session_id = $child,
		exchange_number = (SELECT new_number FROM rewind_turns WHERE old_id = p.id)
	WHERE session_id = $parent;
	UPDATE memories SET source_session = $child WHERE source_session = $parent;
	DELETE FROM sessions WHERE session_id = $parent;
	DROP TABLE rewind_turns;
`

// Keep the active transcript's numbers available when it grows. The archived
// turns sit after it, and move as a group with their tool and thinking records.
func (w *writer) reserveDesktopNumbers(ctx context.Context, session parsers.Session, metadata string) (int, error) {
	var start int
	err := w.tx.QueryRowContext(ctx, `SELECT COALESCE(
		json_extract(CASE WHEN json_valid(?) THEN ? END, '$.desktop_rewind_tail'), 0)`,
		metadata, metadata).Scan(&start)
	last := session.Exchanges[len(session.Exchanges)-1].Number
	if err == nil && start > 0 && last >= start {
		tables := []string{"exchanges", "tool_uses", "thinking_blocks"}
		for i := 0; err == nil && i < len(tables); i++ {
			table := tables[i]
			// Temporary negative numbers avoid uniqueness collisions during the shift.
			_, err = w.tx.ExecContext(ctx, "UPDATE "+table+`
				SET exchange_number = -exchange_number WHERE session_id = $session AND exchange_number >= $start;
				UPDATE `+table+`
				SET exchange_number = $shift - exchange_number WHERE session_id = $session AND exchange_number <= -$start`,
				sql.Named("session", session.ID), sql.Named("start", start), sql.Named("shift", last-start+1))
		}
		if err == nil {
			start = last + 1
			err = w.patchMetadata(ctx, session.ID, map[string]any{"desktop_rewind_tail": start})
		}
	}
	return start, err
}
