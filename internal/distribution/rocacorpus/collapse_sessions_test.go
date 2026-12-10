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

func TestCollapseSessionsApplyKeepsUncontainedCopies(t *testing.T) {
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
		wantCopies          int
	}{
		{strings.Repeat("a", 35), "answer", 1},
		{strings.Repeat("b", 35), "answer with more text missing from the kept exchange", 2},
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
		if copies != group.wantCopies || exchanges != group.wantCopies+1 {
			t.Errorf("group %s has %d sessions and %d exchanges, want %d and %d", group.stem, copies, exchanges, group.wantCopies, group.wantCopies+1)
		}
	}
}

func TestCollapseSessionsApplyMatchesTextAcrossNumbers(t *testing.T) {
	db, path := openCorpusDB(t)
	defer db.Close()
	groups := []struct {
		stem, question               string
		wantCopies, wantRemovedTurns int
	}{
		{strings.Repeat("a", 35), "question", 1, 0},
		{strings.Repeat("b", 35), "missing human line", 2, 2},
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
		if copies != group.wantCopies || keptTurns != 3 || removedTurns != group.wantRemovedTurns {
			t.Errorf("group %s has %d sessions and %d+%d exchanges, want %d sessions and 3+%d exchanges",
				group.stem, copies, keptTurns, removedTurns, group.wantCopies, group.wantRemovedTurns)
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
