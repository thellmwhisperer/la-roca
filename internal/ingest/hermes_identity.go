package ingest

import (
	"context"
	"database/sql"
	"encoding/json"
	"slices"
	"strings"

	"github.com/thellmwhisperer/la-roca/internal/store/exactdedup"
	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

func reconcileHermesSiblings(ctx context.Context, tx *sql.Tx, sessions []parsers.Session) error {
	starts := make(map[string]string, len(sessions))
	exchanges := make(map[string][]parsers.Exchange, len(sessions))
	for _, session := range sessions {
		starts[session.ID] = session.StartedAt
		exchanges[session.ID] = session.Exchanges
	}
	identities, _ := json.Marshal(starts)
	rows, err := queryRows(ctx, tx, hermesSiblingCandidates, string(identities))

	// The saved exchanges and the current source must both contain the old text.
	// An ambiguous turn can be held by the writer, or old text can still be stored
	// under the source ID after Hermes has stopped reporting it.
	replacements, uncontained := map[string]string{}, map[string]bool{}
	for _, candidate := range rows {
		orphan, source := candidate.text("orphan"), candidate.text("source")
		human, agent := candidate.text("human_text"), candidate.text("agent_text")
		if human != "" && !slices.ContainsFunc(exchanges[source], func(exchange parsers.Exchange) bool {
			return strings.Contains(exchange.HumanText, human)
		}) || agent != "" && !slices.ContainsFunc(exchanges[source], func(exchange parsers.Exchange) bool {
			return strings.Contains(exchange.AgentText, agent)
		}) {
			uncontained[orphan] = true
		}
		replacements[orphan] = source
	}
	for orphan := range uncontained {
		delete(replacements, orphan)
	}
	if err != nil || len(replacements) == 0 {
		return err
	}

	plan, _ := json.Marshal(replacements)
	if err = exactdedup.RecordSessionRemaps(ctx, tx, string(plan)); err == nil {
		_, err = tx.ExecContext(ctx, foldHermesSiblings, string(plan))
	}
	return err
}

const hermesSiblingCandidates = `
	WITH sources AS MATERIALIZED (
	  SELECT key AS id, value AS started_at, substr(key, 1, length(key) - 1) AS stem FROM json_each(?)
	), siblings AS (
	  SELECT old.session_id AS orphan, sources.id AS source,
	    count(*) OVER (PARTITION BY old.session_id) AS possible_sources
	  FROM sources CROSS JOIN sessions old
	  WHERE sources.stem <> '' AND sources.started_at <> ''
	    AND old.session_id > sources.stem AND old.session_id <= sources.stem || char(1114111)
	    AND length(old.session_id) = length(sources.id)
	    AND old.source_agent = 'hermes' AND old.started_at = sources.started_at
	    AND NOT EXISTS (SELECT 1 FROM sources live WHERE live.id = old.session_id)
	)
	SELECT siblings.orphan, siblings.source, old.human_text, old.agent_text
	FROM siblings LEFT JOIN exchanges old ON old.session_id = siblings.orphan
	WHERE siblings.possible_sources = 1
	  AND NOT EXISTS (
	    SELECT 1 FROM exchanges stale WHERE stale.session_id = siblings.orphan
	    AND NOT EXISTS (
	      SELECT 1 FROM exchanges kept WHERE kept.session_id = siblings.source
	      AND (COALESCE(stale.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(stale.human_text AS BLOB)) > 0)
	      AND (COALESCE(stale.agent_text, '') = '' OR instr(CAST(kept.agent_text AS BLOB), CAST(stale.agent_text AS BLOB)) > 0)
	    )
	  )
	  AND NOT EXISTS (
	    SELECT exchange_number, tool_name, tool_params_summary, had_error, error_message, initiative_type
	    FROM tool_uses WHERE session_id = siblings.orphan
	    EXCEPT
	    SELECT exchange_number, tool_name, tool_params_summary, had_error, error_message, initiative_type
	    FROM tool_uses WHERE session_id = siblings.source
	  )
	  AND NOT EXISTS (
	    SELECT exchange_number, full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
	    FROM thinking_blocks WHERE session_id = siblings.orphan
	    EXCEPT
	    SELECT exchange_number, full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
	    FROM thinking_blocks WHERE session_id = siblings.source
	  )`

const foldHermesSiblings = `
	UPDATE memories SET source_session = plan.value
	FROM json_each(?1) plan WHERE source_session = plan.key;
	UPDATE exchange_id_remaps SET canonical_id = (
	  SELECT kept.id FROM exchanges old
	  JOIN json_each(?1) plan ON plan.key = old.session_id
	  JOIN exchanges kept ON kept.session_id = plan.value
	  WHERE old.id = exchange_id_remaps.canonical_id
	    AND (COALESCE(old.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0)
	    AND (COALESCE(old.agent_text, '') = '' OR instr(CAST(kept.agent_text AS BLOB), CAST(old.agent_text AS BLOB)) > 0)
	  ORDER BY (kept.human_text IS old.human_text AND kept.agent_text IS old.agent_text) DESC,
	    (kept.exchange_number IS old.exchange_number) DESC, kept.id LIMIT 1)
	WHERE canonical_id IN (SELECT id FROM exchanges WHERE session_id IN (SELECT key FROM json_each(?1)));
	UPDATE thinking_block_id_remaps SET canonical_id = (
	  SELECT MIN(kept.id) FROM thinking_blocks old
	  JOIN json_each(?1) plan ON plan.key = old.session_id
	  JOIN thinking_blocks kept ON kept.session_id = plan.value
	    AND kept.exchange_number IS old.exchange_number AND kept.full_text IS old.full_text
	  WHERE old.id = thinking_block_id_remaps.canonical_id)
	WHERE canonical_id IN (SELECT id FROM thinking_blocks WHERE session_id IN (SELECT key FROM json_each(?1)));
	DELETE FROM tool_uses WHERE session_id IN (SELECT key FROM json_each(?1));
	DELETE FROM thinking_blocks WHERE session_id IN (SELECT key FROM json_each(?1));
	DELETE FROM exchanges WHERE session_id IN (SELECT key FROM json_each(?1));
	DELETE FROM sessions WHERE session_id IN (SELECT key FROM json_each(?1))`
