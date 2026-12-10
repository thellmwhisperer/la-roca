package rocacorpus_test

import (
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/thellmwhisperer/la-roca/internal/distribution/bundledplugin"
	"github.com/thellmwhisperer/la-roca/internal/distribution/rocacorpus"
)

func TestCollapseSessionsAnyIdLength(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	stem := "opencode:ses_" + strings.Repeat("a", 25)
	kept, removed, otherAgent := stem+"0", stem+"1", stem+"2"
	if _, err := db.Exec(`INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":0}'),
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":1}'),
		(?, 'pi', '2026-01-01', 'siblings', '{"copy":2}'),
		(?, 'opencode', '2026-01-01', 'siblings', '{"copy":3}')`, kept, removed, otherAgent, stem); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		(?, 1, 'full question', 'full answer'), (?, 1, 'question', 'answer')`, kept, removed); err != nil {
		t.Fatal(err)
	}
	report, err := rocacorpus.CollapseSessions(t.Context(), path, true)
	if err != nil {
		t.Fatal(err)
	}
	if !report.Applied || len(report.Groups) != 1 {
		t.Fatalf("collapse report = %+v, want one applied sibling group", report)
	}
	group := report.Groups[0]
	if group.Keep != kept || !slices.Equal(group.IDs, []string{kept, removed}) || !slices.Equal(group.Remove, []string{removed}) {
		t.Fatalf("sibling group = %+v, want only the two 39-character OpenCode IDs", group)
	}
	var remaining string
	if err := db.QueryRow(`SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions`).Scan(&remaining); err != nil {
		t.Fatal(err)
	}
	if want := strings.Join([]string{stem, kept, otherAgent}, " "); remaining != want {
		t.Fatalf("remaining sessions = %q, want %q", remaining, want)
	}
}

func TestCollapseSessionsMergesUncontainedCopies(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text, human_timestamp, agent_timestamp) VALUES
		('sibling0', 1, 'shared question', 'shared answer', '2026-01-01T10:00:00Z', '2026-01-01T10:00:01Z'),
		('sibling0', 2, 'kept question', 'kept answer', '2026-01-01T10:01:00Z', '2026-01-01T10:01:01Z'),
		('sibling1', 1, 'shared question', 'shared answer', '2026-01-01T10:00:00Z', '2026-01-01T10:00:01Z'),
		('sibling1', 2, 'extra topic', 'extra reply', '2026-01-01T10:02:00Z', '2026-01-01T10:02:01Z')`); err != nil {
		t.Fatal(err)
	}
	if _, err := rocacorpus.CollapseSessions(t.Context(), path, true); err != nil {
		t.Fatal(err)
	}
	var sessions, texts, humanTime, agentTime, canonicalID string
	if err := db.QueryRow(`SELECT group_concat(session_id ORDER BY session_id) FROM sessions`).Scan(&sessions); err != nil || sessions != "sibling0" {
		t.Fatalf("sessions = %q, want sibling0: %v", sessions, err)
	}
	if err := db.QueryRow(`SELECT group_concat(human_text || '/' || agent_text, '|' ORDER BY exchange_number)
		FROM exchanges WHERE session_id = 'sibling0'`).Scan(&texts); err != nil || texts != "shared question/shared answer|kept question/kept answer|extra topic/extra reply" {
		t.Fatalf("merged texts = %q: %v", texts, err)
	}
	if err := db.QueryRow(`SELECT human_timestamp, agent_timestamp FROM exchanges
		WHERE session_id = 'sibling0' AND human_text = 'extra topic'`).Scan(&humanTime, &agentTime); err != nil ||
		humanTime != "2026-01-01T10:02:00Z" || agentTime != "2026-01-01T10:02:01Z" {
		t.Fatalf("moved timestamps = %q, %q: %v", humanTime, agentTime, err)
	}
	if err := db.QueryRow(`SELECT canonical_id FROM session_id_remaps WHERE old_id = 'sibling1'`).Scan(&canonicalID); err != nil || canonicalID != "sibling0" {
		t.Fatalf("session remap = %q, want sibling0: %v", canonicalID, err)
	}
}

func TestCollapseSessionsMergesIdenticalUncontainedCopiesInOneApply(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}'), ('sibling2', 'topic', '{"copy":2}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling0', 2, 'kept question', 'kept answer'),
		('sibling0', 3, 'last question', 'last answer'),
		('sibling1', 1, 'shared question', 'shared answer'),
		('sibling1', 2, 'extra topic', 'extra reply'),
		('sibling2', 1, 'shared question', 'shared answer'),
		('sibling2', 2, 'extra topic', 'extra reply');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling0', 1, 'shared thinking'), ('sibling1', 1, 'shared thinking'), ('sibling2', 1, 'shared thinking');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name) VALUES
		('sibling1', 2, 'extra tool'), ('sibling2', 2, 'extra tool')`); err != nil {
		t.Fatal(err)
	}
	if _, err := rocacorpus.CollapseSessions(t.Context(), path, true); err != nil {
		t.Fatal(err)
	}
	var sessions, texts, tools, thinking, remaps string
	if err := db.QueryRow(`SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling0'),
		(SELECT group_concat(e.human_text || ':' || t.tool_name) FROM tool_uses t
		  JOIN exchanges e ON e.session_id = t.session_id AND e.exchange_number = t.exchange_number),
		(SELECT group_concat(session_id || ':' || full_text) FROM thinking_blocks),
		(SELECT group_concat(old_id || '>' || canonical_id, ' ' ORDER BY old_id) FROM session_id_remaps)`).
		Scan(&sessions, &texts, &tools, &thinking, &remaps); err != nil {
		t.Fatal(err)
	}
	if sessions != "sibling0" || texts != "shared question|kept question|last question|extra topic" ||
		tools != "extra topic:extra tool" || thinking != "sibling0:shared thinking" || remaps != "sibling1>sibling0 sibling2>sibling0" {
		t.Fatalf("sessions %q, texts %q, tools %q, thinking %q, remaps %q: want both copies merged into sibling0",
			sessions, texts, tools, thinking, remaps)
	}
}

func TestCollapseSessionsKeepsUncontainedCopyWithStrandedThinking(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, title, metadata)
		VALUES ('sibling0', 'topic', '{"copy":0}'), ('sibling1', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling0', 2, 'kept question', 'kept answer'),
		('sibling1', 1, 'shared question', 'shared answer'),
		('sibling1', 2, 'extra topic', 'extra reply');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling1', 1, 'thinking only the copy holds')`); err != nil {
		t.Fatal(err)
	}
	report, err := rocacorpus.CollapseSessions(t.Context(), path, true)
	if err != nil {
		t.Fatal(err)
	}
	if len(report.Groups) != 1 || report.Groups[0].Status != "uncontained" || len(report.Groups[0].Remove) != 0 || report.Groups[0].Exchanges != 0 {
		t.Fatalf("collapse report = %+v, want one uncontained group removing nothing", report)
	}
	var sessions, copyTexts, keptTexts, thinking string
	var remaps int
	if err := db.QueryRow(`SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling1'),
		(SELECT group_concat(human_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'sibling0'),
		(SELECT group_concat(session_id || ':' || exchange_number || ':' || full_text) FROM thinking_blocks),
		(SELECT COUNT(*) FROM sqlite_master WHERE name = 'session_id_remaps')`).Scan(&sessions, &copyTexts, &keptTexts, &thinking, &remaps); err != nil {
		t.Fatal(err)
	}
	if sessions != "sibling0 sibling1" || copyTexts != "shared question|extra topic" || keptTexts != "shared question|kept question" ||
		thinking != "sibling1:1:thinking only the copy holds" || remaps != 0 {
		t.Fatalf("sessions %q, copy %q, kept %q, thinking %q, remaps %d: want the copy kept whole", sessions, copyTexts, keptTexts, thinking, remaps)
	}
}

func TestCollapseSessionsKeepsContainedCopyWithStrandedChildren(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary) VALUES
		('sibling0', 1, 'read', NULL), ('sibling0', 1, 'grep', NULL),
		('sibling1', 1, 'read', 'first.txt'), ('sibling1', 1, 'grep', 'second.txt');
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text) VALUES
		('sibling0', 1, 'shared thinking'), ('sibling1', 1, 'shared thinking'),
		('sibling1', 1, 'thinking only the copy holds')`); err != nil {
		t.Fatal(err)
	}
	report, err := rocacorpus.CollapseSessions(t.Context(), path, true)
	if err != nil {
		t.Fatalf("apply contained-copy collapse: %v", err)
	}
	var tools, thinking string
	if err := db.QueryRow(`SELECT
		(SELECT COALESCE(group_concat(tool_name || ':' || tool_params_summary, '|' ORDER BY tool_params_summary), '')
		 FROM tool_uses WHERE session_id = 'sibling1'),
		(SELECT COALESCE(group_concat(full_text, '|' ORDER BY full_text), '') FROM thinking_blocks WHERE session_id = 'sibling1')`).
		Scan(&tools, &thinking); err != nil {
		t.Fatal(err)
	}
	if tools != "read:first.txt|grep:second.txt" || thinking != "shared thinking|thinking only the copy holds" {
		t.Fatalf("contained copy has tools %q and thinking %q, want both calls with params and both thinking blocks", tools, thinking)
	}
	if !report.Applied || len(report.Groups) != 1 || report.Groups[0].Status != "collapse" || len(report.Groups[0].Remove) != 0 {
		t.Fatalf("collapse report = %+v, want one applied contained group removing nothing", report)
	}
}

func TestCollapseSessionsKeepsContainedCopyWithToolTheKeptSessionLacks(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary, error_message) VALUES
		('sibling1', 1, 'bash', NULL, 'permission denied')`); err != nil {
		t.Fatal(err)
	}
	report, err := rocacorpus.CollapseSessions(t.Context(), path, true)
	if err != nil {
		t.Fatalf("apply contained-copy collapse: %v", err)
	}
	var sessions, tools string
	if err := db.QueryRow(`SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT COALESCE(group_concat(session_id || ':' || tool_name || ':' || error_message, '|'), '') FROM tool_uses)`).
		Scan(&sessions, &tools); err != nil {
		t.Fatal(err)
	}
	if sessions != "sibling0 sibling1" || tools != "sibling1:bash:permission denied" {
		t.Fatalf("sessions %q, tools %q: want sibling1 kept whole with its bash call", sessions, tools)
	}
	if !report.Applied || len(report.Groups) != 1 || len(report.Groups[0].Remove) != 0 {
		t.Fatalf("collapse report = %+v, want one applied group removing nothing", report)
	}
}

func TestCollapseSessionsRemovesContainedCopyWithPoorerChildren(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, source_agent, started_at, title, metadata) VALUES
		('sibling0', 'pi', '2026-01-01', 'topic', '{"copy":0}'),
		('sibling1', 'pi', '2026-01-01', 'topic', '{"copy":1}');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('sibling0', 1, 'shared question', 'shared answer'),
		('sibling1', 1, 'shared question', 'shared answer');
		INSERT INTO tool_uses (session_id, exchange_number, tool_name, tool_params_summary, had_error) VALUES
		('sibling0', 1, 'read', 'first.txt', 0), ('sibling0', 1, 'grep', 'second.txt', 0),
		('sibling1', 1, 'read', NULL, 1), ('sibling1', 1, 'grep', NULL, 0);
		INSERT INTO thinking_blocks (session_id, exchange_number, full_text, position_in_session) VALUES
		('sibling0', 1, 'shared thinking', 0.25), ('sibling1', 1, 'shared thinking', 0.75)`); err != nil {
		t.Fatal(err)
	}
	report, err := rocacorpus.CollapseSessions(t.Context(), path, true)
	if err != nil {
		t.Fatalf("apply contained-copy collapse: %v", err)
	}
	if !report.Applied || len(report.Groups) != 1 || report.Groups[0].Keep != "sibling0" ||
		len(report.Groups[0].Remove) != 1 || report.Groups[0].Remove[0] != "sibling1" {
		t.Fatalf("collapse report = %+v, want sibling1 removed into sibling0", report)
	}
	var sessions, tools, thinking string
	if err := db.QueryRow(`SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions),
		(SELECT group_concat(session_id || ':' || tool_name || ':' || tool_params_summary, '|' ORDER BY tool_params_summary) FROM tool_uses),
		(SELECT group_concat(session_id || ':' || full_text, '|') FROM thinking_blocks)`).
		Scan(&sessions, &tools, &thinking); err != nil {
		t.Fatal(err)
	}
	if sessions != "sibling0" || tools != "sibling0:read:first.txt|sibling0:grep:second.txt" || thinking != "sibling0:shared thinking" {
		t.Fatalf("sessions %q, tools %q, thinking %q: want only sibling0 with its calls and thinking", sessions, tools, thinking)
	}
}

func TestCollapseSessionsApplyHandlesContainedAndUncontainedCopies(t *testing.T) {
	root := t.TempDir()
	installed, err := rocacorpus.Ensure(filepath.Join(root, "plugins"), root, "v-test")
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(installed.Directory, rocacorpus.DatabaseFilename)
	db, err := bundledplugin.OpenDatabase(path, false)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	groups := []struct {
		stem, shorterAnswer string
		wantExchanges       int
	}{
		{strings.Repeat("a", 35), "answer", 2},
		{strings.Repeat("b", 35), "answer with more text missing from the kept exchange", 3},
	}
	for _, group := range groups {
		kept, shorter := group.stem+"0", group.stem+"1"
		if _, err := db.Exec(`INSERT INTO sessions (session_id, title, metadata)
			VALUES (?, ?, '{"copy":0}'), (?, ?, '{"copy":1}')`, kept, group.stem, shorter, group.stem); err != nil {
			t.Fatal(err)
		}
		if _, err := db.Exec(`INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
			(?, 1, 'question continued', 'answer continued'), (?, 2, 'next question', 'next answer'),
			(?, 1, 'question', ?)`, kept, kept, shorter, group.shorterAnswer); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := rocacorpus.CollapseSessions(t.Context(), path, true); err != nil {
		t.Fatal(err)
	}
	for _, group := range groups {
		kept, shorter := group.stem+"0", group.stem+"1"
		var copies, exchanges int
		if err := db.QueryRow(`SELECT (SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?)),
			(SELECT COUNT(*) FROM exchanges WHERE session_id IN (?, ?))`, kept, shorter, kept, shorter).
			Scan(&copies, &exchanges); err != nil {
			t.Fatal(err)
		}
		if copies != 1 || exchanges != group.wantExchanges {
			t.Errorf("group %s has %d sessions and %d exchanges, want 1 and %d", group.stem, copies, exchanges, group.wantExchanges)
		}
	}
}

func TestCollapseSessionsApplyMatchesTextAcrossNumbers(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	groups := []struct {
		stem, question string
		wantKeptTurns  int
	}{
		{strings.Repeat("a", 35), "question", 3},
		{strings.Repeat("b", 35), "missing human line", 4},
	}
	for _, group := range groups {
		kept, removed := group.stem+"0", group.stem+"1"
		if _, err := db.Exec(`INSERT INTO sessions (session_id, title, metadata)
			VALUES (?, ?, '{"copy":0}'), (?, ?, '{"copy":1}')`, kept, group.stem, removed, group.stem); err != nil {
			t.Fatal(err)
		}
		if _, err := db.Exec(`INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
			(?, 1, 'first question continued', 'first answer'),
			(?, NULL, '', 'preface: subagent answer continued'),
			(?, 2, 'next topic', 'next answer'),
			(?, NULL, ?, 'first answer'),
			(?, 21, '', 'subagent answer')`, kept, kept, kept, removed, group.question, removed); err != nil {
			t.Fatalf("seed renumbered exchanges for group %s: %v", group.stem, err)
		}
	}
	if report, err := rocacorpus.CollapseSessions(t.Context(), path, true); err != nil || !report.Applied {
		t.Fatalf("collapse applied = %t, error = %v", report.Applied, err)
	}
	for _, group := range groups {
		kept, removed := group.stem+"0", group.stem+"1"
		var copies, keptTurns, removedTurns int
		if err := db.QueryRow(`SELECT (SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?)),
			(SELECT COUNT(*) FROM exchanges WHERE session_id = ?),
			(SELECT COUNT(*) FROM exchanges WHERE session_id = ?)`, kept, removed, kept, removed).
			Scan(&copies, &keptTurns, &removedTurns); err != nil {
			t.Fatal(err)
		}
		if copies != 1 || keptTurns != group.wantKeptTurns || removedTurns != 0 {
			t.Errorf("group %s has %d sessions and %d+%d exchanges, want 1 session and %d+0 exchanges",
				group.stem, copies, keptTurns, removedTurns, group.wantKeptTurns)
		}
	}
}

func TestCollapseSessionsContainedAcrossIds(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	if _, err := db.Exec(`INSERT INTO sessions (session_id, source_agent, started_at, title) VALUES
		('original', 'claude-code', '2026-07-30T21:22:20.769Z', 'Old title'),
		('resumed', 'claude-code', '2026-07-30T21:22:20.769Z', 'New title'),
		('unique', 'claude-code', '2026-08-01T21:22:20.769Z', 'Fork'),
		('extended', 'claude-code', '2026-08-01T21:22:20.769Z', 'Continuation'),
		('other-agent', 'pi', '2026-09-01T21:22:20.769Z', 'Old title'),
		('claude-copy', 'claude-code', '2026-09-01T21:22:20.769Z', 'New title');
		INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text) VALUES
		('original', 1, 'question', 'answer'), ('original', 2, NULL, ''),
		('resumed', 1, 'first question', ''), ('resumed', 2, '', 'first answer'),
		('resumed', 3, 'later question', 'later answer'),
		('unique', 1, 'question', 'unique reply'),
		('extended', 1, 'first question', 'first answer'), ('extended', 2, 'next', 'reply'),
		('other-agent', 1, 'question', 'answer'),
		('claude-copy', 1, 'first question', 'first answer'), ('claude-copy', 2, 'next', 'reply')`); err != nil {
		t.Fatal(err)
	}
	if report, err := rocacorpus.CollapseSessions(t.Context(), path, true); err != nil || !report.Applied {
		t.Fatalf("collapse applied = %t, error = %v", report.Applied, err)
	}
	var remaining string
	if err := db.QueryRow(`SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions`).Scan(&remaining); err != nil {
		t.Fatal(err)
	}
	if want := "claude-copy extended other-agent resumed unique"; remaining != want {
		t.Fatalf("remaining sessions = %q, want %q", remaining, want)
	}
	var oldID, canonicalID string
	if err := db.QueryRow(`SELECT old_id, canonical_id FROM session_id_remaps`).Scan(&oldID, &canonicalID); err != nil {
		t.Fatal(err)
	}
	if oldID != "original" || canonicalID != "resumed" {
		t.Fatalf("session remap = %q → %q, want original → resumed", oldID, canonicalID)
	}
}
