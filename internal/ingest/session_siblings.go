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

func reconcileSessionSiblings(ctx context.Context, tx *sql.Tx, sessions []parsers.Session, liveIDs map[string]bool) error {
	type identity struct{ Agent, Start, Title, Machine string }
	sources := make(map[string]identity, len(sessions))
	exchanges := make(map[string][]parsers.Exchange, len(sessions))
	for _, session := range sessions {
		// A cursor tail proves the ID is live but only supplies the new text.
		start := session.StartedAt
		if session.Incremental {
			start = ""
		}
		sources[session.ID] = identity{session.SourceAgent, start, session.Title, session.Machine}
		exchanges[session.ID] = session.Exchanges
	}
	identities, _ := json.Marshal(sources)
	rows, err := queryRows(ctx, tx, siblingCandidates, string(identities))

	// The saved exchanges and the current source must both contain the old text.
	// An ambiguous turn can be held by the writer, or old text can still be stored
	// under the source ID after the reader has stopped reporting it.
	replacements, rejected := map[string]string{}, map[string]bool{}
	for _, candidate := range rows {
		orphan, source := candidate.text("orphan"), candidate.text("source")
		human, agent := candidate.text("human_text"), candidate.text("agent_text")
		if liveIDs[orphan] || human != "" && !slices.ContainsFunc(exchanges[source], func(exchange parsers.Exchange) bool {
			return strings.Contains(exchange.HumanText, human)
		}) || agent != "" && !slices.ContainsFunc(exchanges[source], func(exchange parsers.Exchange) bool {
			return strings.Contains(exchange.AgentText, agent)
		}) {
			rejected[orphan] = true
		}
		replacements[orphan] = source
	}
	for orphan := range rejected {
		delete(replacements, orphan)
	}
	if err != nil || len(replacements) == 0 {
		return err
	}

	plan, _ := json.Marshal(replacements)
	if err = exactdedup.RecordSessionRemaps(ctx, tx, string(plan)); err == nil {
		_, err = tx.ExecContext(ctx, foldSessionSiblings, string(plan))
	}
	return err
}

// Hermes labels are synthetic. The fold checks tool uses and thinking blocks separately.
const siblingAgentText = `CASE WHEN siblings.source_agent = 'hermes'
	AND old.agent_text IN ('[tool use]', '[thinking only]') THEN ''
	ELSE COALESCE(old.agent_text, '') END`

const siblingCandidates = `
	WITH sources AS MATERIALIZED (
	  SELECT key AS id, substr(key, 1, length(key) - 1) AS stem,
	    json_extract(value, '$.Agent') AS agent, json_extract(value, '$.Start') AS started_at,
	    json_extract(value, '$.Title') AS title, json_extract(value, '$.Machine') AS machine
	  FROM json_each(?)
	), siblings AS (
	  SELECT old.session_id AS orphan, sources.id AS source, old.source_agent,
	    count(*) OVER (PARTITION BY old.session_id) AS possible_sources
	  FROM sources CROSS JOIN sessions old
	  WHERE sources.stem <> '' AND sources.started_at <> ''
	    AND old.session_id > sources.stem AND old.session_id <= sources.stem || char(1114111)
	    AND length(old.session_id) = length(sources.id)
	    AND (old.source_agent = sources.agent OR
	         (old.source_agent IN ('claude', 'claude-code') AND sources.agent IN ('claude', 'claude-code')))
	    AND old.started_at = sources.started_at
	    AND (sources.agent = 'hermes' OR sources.title = '' OR COALESCE(old.title, '') = '' OR old.title = sources.title)
	    AND EXISTS (SELECT 1 FROM sessions kept WHERE kept.session_id = sources.id)
	    AND NOT EXISTS (SELECT 1 FROM sources live WHERE live.id = old.session_id)
	    AND NOT (old.source_agent = 'pi' AND CASE WHEN json_valid(old.metadata) THEN
	      old.session_id IN ('pi:' || COALESCE(json_extract(old.metadata, '$.native_session_id'), ''),
	        sources.machine || '/pi:' || COALESCE(json_extract(old.metadata, '$.native_session_id'), ''))
	      ELSE 0 END)
	)
	SELECT siblings.orphan, siblings.source, old.human_text, ` + siblingAgentText + ` AS agent_text
	FROM siblings LEFT JOIN exchanges old ON old.session_id = siblings.orphan
	WHERE siblings.possible_sources = 1
	  AND NOT EXISTS (
	    SELECT 1 FROM exchanges old WHERE old.session_id = siblings.orphan
	    AND (NOT EXISTS (
	      SELECT 1 FROM exchanges kept WHERE kept.session_id = siblings.source
	      AND (COALESCE(old.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0)
	    ) OR (` + siblingAgentText + ` <> '' AND NOT EXISTS (
	      SELECT 1 FROM exchanges kept WHERE kept.session_id = siblings.source
	      AND instr(CAST(kept.agent_text AS BLOB), CAST(old.agent_text AS BLOB)) > 0
	    )))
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

const foldSessionSiblings = `
	UPDATE memories SET source_session = plan.value
	FROM json_each(?1) plan WHERE source_session = plan.key;
	-- An older exchange may pair a prompt and answer that now occupy two rows.
	-- Prefer the answer in that case, or the prompt for an unanswered exchange.
	UPDATE exchange_id_remaps SET canonical_id = (
	  SELECT kept.id FROM exchanges old
	  JOIN json_each(?1) plan ON plan.key = old.session_id
	  JOIN sessions siblings ON siblings.session_id = old.session_id
	  JOIN exchanges kept ON kept.session_id = plan.value
	  WHERE old.id = exchange_id_remaps.canonical_id
	    AND (` + siblingAgentText + ` = '' OR instr(CAST(kept.agent_text AS BLOB), CAST(old.agent_text AS BLOB)) > 0)
	    AND (` + siblingAgentText + ` <> '' OR COALESCE(old.human_text, '') = ''
	      OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0)
	  ORDER BY (kept.human_text IS old.human_text AND kept.agent_text IS old.agent_text) DESC,
	    (COALESCE(old.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0) DESC,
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
