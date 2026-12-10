//go:build acceptance

package acceptance

import (
	"bytes"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/thellmwhisperer/la-roca/internal/distribution/bundledplugin"
)

type siblingPlan struct {
	Applied bool `json:"applied"`
	Groups  []struct {
		Stem      string   `json:"stem"`
		IDs       []string `json:"session_ids"`
		Keep      string   `json:"keep"`
		Status    string   `json:"status"`
		Remove    []string `json:"remove"`
		Exchanges int      `json:"exchanges_to_remove"`
	} `json:"groups"`
}

func TestCollapseHistoricalSiblingSessions(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home, world := initializedDistributionHome(t, "roca-sibling-collapse-", binary)
	corpus := filepath.Join(home, ".roca", "plugins", "roca-corpus", "roca-corpus.db")
	id := func(group, suffix string) string { return strings.Repeat(group, 35) + suffix }
	open := func() *sql.DB {
		t.Helper()
		db, err := bundledplugin.OpenDatabase(corpus, false)
		if err != nil {
			t.Fatal(err)
		}
		return db
	}
	execute := func(db *sql.DB, statement string, args ...any) {
		t.Helper()
		if _, err := db.Exec(statement, args...); err != nil {
			t.Fatalf("fixture SQL: %v", err)
		}
	}
	db := open()
	add := func(group, suffix string, start, title any, turns int) {
		t.Helper()
		session := id(group, suffix)
		execute(db, `INSERT INTO sessions(session_id, started_at, title, metadata) VALUES (?, ?, ?, json_object('fixture_sibling', ?))`, session, start, title, session)
		for turn := 1; turn <= turns; turn++ {
			execute(db, `INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
			  VALUES (?, ?, ?, ?)`, session, turn, "sapphire question", "sapphire answer")
		}
		execute(db, `INSERT INTO thinking_blocks(session_id, exchange_number, full_text) VALUES (?, 1, ?)`, session, group)
		execute(db, `INSERT INTO tool_uses(session_id, exchange_number, tool_name) VALUES (?, 1, ?)`, session, group)
	}
	for _, suffix := range []string{"0", "1", "2"} {
		turns := 0
		if suffix == "1" {
			turns = 1
		}
		add("a", suffix, "2026-01-01", "empty shells", turns)
		add("b", suffix, nil, nil, 2)
		execute(db, `UPDATE exchanges SET human_text = NULL, agent_text = '' WHERE session_id = ? AND exchange_number = 2`, id("b", suffix))
	}
	// Give unrelated fixtures distinct starts, except when a test compares those starts.
	add("c", "0", "2026-01-03", "different sizes", 1)
	add("c", "1", "2026-01-03", "different sizes", 4)
	add("c", "2", "2026-01-03", "different sizes", 0)
	for _, group := range []string{"d", "e", "f", "g", "h", "j"} {
		start := fmt.Sprintf("2026-01-%02d", group[0]-'a'+1)
		add(group, "0", start, group, 1)
		add(group, "1", start, group, 1)
	}
	execute(db, `UPDATE exchanges SET human_text = 'different human question' WHERE session_id = ?`, id("d", "1"))
	add("d", "2", "2026-01-04", "d", 0)
	execute(db, `UPDATE exchanges SET agent_text = 'sapphire ans' WHERE session_id = ?`, id("e", "0"))
	execute(db, `UPDATE exchanges SET exchange_number = 2 WHERE session_id = ?`, id("f", "1"))
	execute(db, `UPDATE sessions SET title = 'different title' WHERE session_id = ?`, id("g", "1"))
	execute(db, `UPDATE sessions SET started_at = '2026-01-02' WHERE session_id = ?`, id("h", "1"))
	execute(db, `UPDATE exchanges SET human_text = NULL WHERE session_id = ?`, id("j", "0"))
	execute(db, `UPDATE exchanges SET human_text = '' WHERE session_id = ?`, id("j", "1"))
	add("i", "0", "2026-01-09", "longer answer in shorter copy", 2)
	add("i", "1", "2026-01-09", "longer answer in shorter copy", 1)
	add("i", "2", "2026-01-09", "longer answer in shorter copy", 1)
	execute(db, `UPDATE exchanges SET agent_text = 'sapphire answer with extra text', agent_timestamp = '2026-01-09T10:00:00Z'
		WHERE session_id IN (?, ?)`, id("i", "1"), id("i", "2"))
	execute(db, `UPDATE thinking_blocks SET full_text = ? WHERE session_id IN (?, ?)`, id("i", "2"), id("i", "1"), id("i", "2"))
	execute(db, `UPDATE tool_uses SET tool_name = ? WHERE session_id IN (?, ?)`, id("i", "2"), id("i", "1"), id("i", "2"))
	add("l", "0", "2026-01-12", "renumbered exchanges", 2)
	add("l", "1", "2026-01-12", "renumbered exchanges", 2)
	execute(db, `UPDATE exchanges SET exchange_number = NULL, human_text = '', agent_text = 'sapphire subagent answer continued' WHERE session_id = ? AND exchange_number = 1`, id("l", "0"))
	execute(db, `UPDATE exchanges SET exchange_number = 21, agent_text = 'subagent answer' WHERE session_id = ? AND exchange_number = 1`, id("l", "1"))
	execute(db, `UPDATE exchanges SET exchange_number = NULL WHERE session_id = ? AND exchange_number = 2`, id("l", "1"))
	opencodeStem := "opencode:ses_" + strings.Repeat("a", 25)
	opencodeKept, opencodeRemoved, opencodeOtherAgent := opencodeStem+"0", opencodeStem+"1", opencodeStem+"2"
	execute(db, `INSERT INTO sessions(session_id, source_agent, started_at, title, metadata) VALUES
		(?, 'opencode', '2026-01-01', 'OpenCode siblings', '{"copy":0}'),
		(?, 'opencode', '2026-01-01', 'OpenCode siblings', '{"copy":1}'),
		(?, 'pi', '2026-01-01', 'OpenCode siblings', '{"copy":2}')`, opencodeKept, opencodeRemoved, opencodeOtherAgent)
	execute(db, `INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES
		(?, 1, 'sapphire question', 'sapphire answer'), (?, 1, 'sapphire question', 'sapphire ans')`, opencodeKept, opencodeRemoved)
	execute(db, `INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('short0', '2026-01-01', 'short', '{"copy":0}'), ('short1', '2026-01-01', 'short', '{"copy":1}')`)
	execute(db, `INSERT INTO memories(layer, content, origin, source_session) VALUES ('discovery', 'retained reference', 'agent', ?)`, id("b", "1"))
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	counts := func() [5]int {
		t.Helper()
		db := open()
		defer db.Close()
		var got [5]int
		if err := db.QueryRow(`SELECT (SELECT COUNT(*) FROM sessions), (SELECT COUNT(*) FROM exchanges),
		  (SELECT COUNT(*) FROM thinking_blocks), (SELECT COUNT(*) FROM tool_uses), (SELECT COUNT(*) FROM memories)`).
			Scan(&got[0], &got[1], &got[2], &got[3], &got[4]); err != nil {
			t.Fatal(err)
		}
		return got
	}
	run := func(extraEnv []string, args ...string) distributionRun {
		t.Helper()
		return world.runAtInput(home, binary, "", extraEnv, append([]string{"dedup", "sessions", "--json"}, args...)...)
	}
	readPlan := func(result distributionRun) siblingPlan {
		t.Helper()
		var plan siblingPlan
		if err := json.Unmarshal([]byte(result.stdout), &plan); err != nil || result.code != 0 {
			t.Fatalf("plan: %v: %+v", err, result)
		}
		return plan
	}
	doctorWarnings := func() []string {
		t.Helper()
		doctor := world.runAt(home, binary, "doctor", "--json", "--read-only")
		var doc map[string]any
		if err := json.Unmarshal([]byte(doctor.stdout), &doc); err != nil || doctor.code != 0 {
			t.Fatalf("doctor: %v: %+v", err, doctor)
		}
		return duplicateSessionWarnings(doc)
	}
	beforeCounts := counts()
	beforeBytes, err := os.ReadFile(corpus)
	if err != nil {
		t.Fatal(err)
	}
	warnings := doctorWarnings()
	if len(warnings) != 1 || !strings.Contains(warnings[0], "16 extra rows in 11 groups") ||
		!strings.Contains(warnings[0], "Repair: roca dedup sessions") {
		t.Fatalf("doctor before collapse = %q", warnings)
	}
	_, quotedListing, foundListing := strings.Cut(warnings[0], `List sibling candidates: roca exec "`)
	listing, _, closedListing := strings.Cut(quotedListing, `" --db-path `)
	if !foundListing || !closedListing {
		t.Fatalf("doctor candidate command missing: %q", warnings[0])
	}
	candidates := world.runAt(home, binary, "exec", listing, "--json", "--read-only")
	if candidates.code != 0 || !strings.Contains(candidates.stdout, opencodeKept) ||
		!strings.Contains(candidates.stdout, opencodeRemoved) || strings.Contains(candidates.stdout, opencodeOtherAgent) {
		t.Fatalf("doctor candidate command = %+v", candidates)
	}
	plain := world.runAt(home, binary, "dedup", "sessions")
	if plain.code != 0 || !strings.Contains(plain.stdout, "dry-run") || !strings.Contains(plain.stdout, id("b", "1")) || !strings.Contains(plain.stdout, "different") {
		t.Fatalf("human dry-run plan = %+v", plain)
	}
	for _, group := range []string{"c", "e"} {
		if !strings.Contains(plain.stdout, "keep "+id(group, "1")+"; remove ["+id(group, "0")) {
			t.Fatalf("human dry-run plan for group %s = %+v", group, plain)
		}
	}
	if !strings.Contains(plain.stdout, strings.Repeat("i", 35)+": uncontained;") {
		t.Fatalf("human dry-run plan for group i = %+v", plain)
	}
	plan := readPlan(run(nil)) // Default target and default dry run.
	if plan.Applied || len(plan.Groups) != 11 {
		t.Fatalf("dry-run plan = %+v", plan)
	}
	for i, group := range plan.Groups {
		switch i {
		case 0:
			if group.Keep != id("a", "1") || !reflect.DeepEqual(group.Remove, []string{id("a", "0"), id("a", "2")}) || group.Exchanges != 0 || group.Status != "collapse" {
				t.Fatalf("empty-shell plan = %+v", group)
			}
		case 1:
			if group.Keep != id("b", "0") || !reflect.DeepEqual(group.Remove, []string{id("b", "1"), id("b", "2")}) || group.Exchanges != 4 || group.Status != "collapse" {
				t.Fatalf("identical-copy plan = %+v", group)
			}
		case 9:
			if group.Stem != opencodeStem || group.Keep != opencodeKept || !reflect.DeepEqual(group.Remove, []string{opencodeRemoved}) || group.Exchanges != 1 || group.Status != "different" {
				t.Fatalf("OpenCode sibling plan = %+v", group)
			}
		case 10:
			if group.Keep != "short0" || !reflect.DeepEqual(group.Remove, []string{"short1"}) || group.Exchanges != 0 || group.Status != "collapse" {
				t.Fatalf("short ID sibling plan = %+v", group)
			}
		default:
			stem := []string{"c", "d", "e", "f", "i", "j", "l"}[i-2]
			kept, removed := "1", "0"
			if stem == "f" || stem == "i" || stem == "j" || stem == "l" {
				kept, removed = "0", "1"
			}
			remove := []string{id(stem, removed)}
			if stem == "c" {
				remove = append(remove, id(stem, "2"))
			}
			status, exchanges := "different", 1
			if stem == "d" {
				status, exchanges = "uncontained", 0
				remove = append(remove, id(stem, "2"))
			}
			if stem == "i" {
				status = "uncontained"
				remove = append(remove, id(stem, "2"))
			}
			if stem == "l" {
				exchanges = 2
			}
			if group.Status != status || group.Keep != id(stem, kept) || !reflect.DeepEqual(group.Remove, remove) || group.Exchanges != exchanges {
				t.Fatalf("different-copy plan = %+v", group)
			}
		}
	}
	readPlan(run(nil, corpus, "--read-only"))
	for _, refusal := range []distributionRun{
		run(nil, corpus, "--apply", "--read-only"),
		run([]string{"ROCA_READ_ONLY=1"}, corpus, "--apply"),
	} {
		if refusal.code == 0 || !strings.Contains(refusal.stderr, "read-only") {
			t.Fatalf("read-only apply refusal = %+v", refusal)
		}
	}
	afterBytes, err := os.ReadFile(corpus)
	if err != nil || !bytes.Equal(beforeBytes, afterBytes) || counts() != beforeCounts {
		t.Fatalf("inspection or refusal changed corpus: %v", err)
	}
	// Failure after child deletion must roll back the entire repair.
	db = open()
	execute(db, `CREATE TRIGGER stop_sibling_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'fixture refused deletion'); END`)
	db.Close()
	failed := run(nil, corpus, "--apply")
	if failed.code == 0 || !strings.Contains(failed.stderr, "fixture refused deletion") || counts() != beforeCounts {
		t.Fatalf("failed apply did not roll back: %+v, counts %v", failed, counts())
	}
	db = open()
	var source string
	if err := db.QueryRow(`SELECT source_session FROM memories`).Scan(&source); err != nil || source != id("b", "1") {
		t.Fatalf("failed apply changed memory reference: %q, %v", source, err)
	}
	execute(db, `DROP TRIGGER stop_sibling_delete`)
	db.Close()
	written := readPlan(run(nil, corpus, "--apply", "--json"))
	if !written.Applied || !reflect.DeepEqual(written.Groups, plan.Groups) {
		t.Fatalf("applied plan differs from dry run: %+v", written)
	}
	wantCounts := beforeCounts
	wantCounts[0] -= 16
	wantCounts[1] -= 12
	wantCounts[2] -= 12
	wantCounts[3] -= 12
	if got := counts(); got != wantCounts {
		t.Fatalf("applied counts = %v, want %v", got, wantCounts)
	}
	db = open()
	if err := db.QueryRow(`SELECT source_session FROM memories`).Scan(&source); err != nil || source != id("b", "0") {
		t.Fatalf("memory lost its surviving parent: %q, %v", source, err)
	}
	for _, table := range []string{"sessions", "exchanges", "thinking_blocks", "tool_uses"} {
		for _, group := range plan.Groups {
			for _, session := range group.Remove {
				var removed int
				if err := db.QueryRow(`SELECT COUNT(*) FROM `+table+` WHERE session_id = ?`, session).Scan(&removed); err != nil || removed != 0 {
					t.Fatalf("removed copy %s remains in %s: %d, %v", session, table, removed, err)
				}
			}
		}
	}
	for _, group := range plan.Groups {
		var kept int
		if err := db.QueryRow(`SELECT COUNT(*) FROM sessions WHERE session_id = ?`, group.Keep).Scan(&kept); err != nil || kept != 1 {
			t.Fatalf("kept session %s = %d, %v", group.Keep, kept, err)
		}
	}
	var turns int
	if err := db.QueryRow(`SELECT COUNT(*) FROM exchanges WHERE session_id = ?`, id("c", "1")).Scan(&turns); err != nil || turns != 4 {
		t.Fatalf("kept prefix group turns = %d, %v", turns, err)
	}
	var agentText string
	if err := db.QueryRow(`SELECT agent_text FROM exchanges WHERE session_id = ?`, id("e", "1")).Scan(&agentText); err != nil || agentText != "sapphire answer" {
		t.Fatalf("kept agent text = %q, %v", agentText, err)
	}
	var copies int
	for _, check := range []struct {
		group      string
		wantCopies int
	}{{"d", 1}, {"l", 1}} {
		first, second := id(check.group, "0"), id(check.group, "1")
		if err := db.QueryRow(`SELECT (SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?)),
			(SELECT COUNT(*) FROM exchanges WHERE session_id IN (?, ?))`, first, second, first, second).Scan(&copies, &turns); err != nil || copies != check.wantCopies || turns != 2 {
			t.Fatalf("group %s has %d copies and %d exchanges, want %d copies and two exchanges: %v", check.group, copies, turns, check.wantCopies, err)
		}
	}
	if err := db.QueryRow(`SELECT COUNT(*) FROM exchanges WHERE session_id = ? AND human_text = 'different human question'`, id("d", "1")).Scan(&turns); err != nil || turns != 1 {
		t.Fatalf("exchanges still holding the missing human line = %d, want one: %v", turns, err)
	}
	if err := db.QueryRow(`SELECT COUNT(*) FROM exchanges WHERE session_id = ? AND human_text = 'sapphire question'`, id("d", "1")).Scan(&turns); err != nil || turns != 1 {
		t.Fatalf("exchanges holding the moved human line = %d, want one: %v", turns, err)
	}
	if err := db.QueryRow(`SELECT COUNT(*) FROM sessions WHERE session_id IN (?, ?, ?)`, id("i", "0"), id("i", "1"), id("i", "2")).Scan(&copies); err != nil || copies != 1 {
		t.Fatalf("uncontained group has %d copies, want one: %v", copies, err)
	}
	var agentTime string
	if err := db.QueryRow(`SELECT group_concat(agent_text, '|' ORDER BY exchange_number), MAX(agent_timestamp)
		FROM exchanges WHERE session_id = ?`, id("i", "0")).Scan(&agentText, &agentTime); err != nil ||
		agentText != "sapphire answer|sapphire answer|sapphire answer with extra text" || agentTime != "2026-01-09T10:00:00Z" {
		t.Fatalf("uncontained agent texts = %q, timestamp = %q: %v", agentText, agentTime, err)
	}
	for _, table := range []string{"thinking_blocks", "tool_uses"} {
		if err := db.QueryRow(`SELECT COUNT(*) FROM `+table+` child JOIN exchanges e USING (session_id, exchange_number)
			WHERE e.session_id = ? AND e.agent_text = 'sapphire answer with extra text'`, id("i", "0")).Scan(&turns); err != nil || turns != 1 {
			t.Fatalf("moved exchange has %d rows in %s, want one: %v", turns, table, err)
		}
	}
	if err := db.QueryRow(`SELECT COUNT(*) FROM session_id_remaps WHERE old_id IN (?, ?) AND canonical_id = ?`, id("i", "1"), id("i", "2"), id("i", "0")).Scan(&copies); err != nil || copies != 2 {
		t.Fatalf("uncontained group has %d remapped copies, want two: %v", copies, err)
	}
	var indexed int
	if err := db.QueryRow(`SELECT COUNT(*) FROM exchanges_fts WHERE exchanges_fts MATCH 'sapphire'`).Scan(&indexed); err != nil || indexed != wantCounts[1]-1 {
		t.Fatalf("exchange FTS = %d, want %d: %v", indexed, wantCounts[1]-1, err)
	}
	db.Close()
	query := world.runAt(home, binary, "exec", "SELECT COUNT(*) AS n FROM plugin_roca_corpus.exchanges", "--json", "--read-only")
	if query.code != 0 || !strings.Contains(query.stdout, fmt.Sprintf(`"n": %d`, wantCounts[1])) {
		t.Fatalf("served exchange count = %+v", query)
	}
	if warnings := doctorWarnings(); len(warnings) != 0 {
		t.Fatalf("doctor after collapse = %q", warnings)
	}
	repeated := readPlan(run(nil, "--apply"))
	if !repeated.Applied || len(repeated.Groups) != 0 || counts() != wantCounts {
		t.Fatalf("repeat apply = %+v, counts %v", repeated, counts())
	}
	plain = world.runAt(home, binary, "dedup", "sessions", "--apply")
	if plain.code != 0 || !strings.Contains(plain.stdout, "applied") || counts() != wantCounts {
		t.Fatalf("human apply plan = %+v", plain)
	}
	// Identical all-empty groups keep their lowest session ID.
	db = open()
	add("k", "0", "2026-01-01", "all empty", 0)
	add("k", "1", "2026-01-01", "all empty", 0)
	db.Close()
	emptyCounts := counts()
	withEmpty := readPlan(run(nil, "--apply"))
	last := withEmpty.Groups[len(withEmpty.Groups)-1]
	wantEmptyCounts := emptyCounts
	wantEmptyCounts[0]--
	wantEmptyCounts[2]--
	wantEmptyCounts[3]--
	if last.Keep != id("k", "0") || last.Status != "collapse" || !reflect.DeepEqual(last.Remove, []string{id("k", "1")}) || counts() != wantEmptyCounts {
		t.Fatalf("all-empty group collapse = %+v, counts %v", last, counts())
	}
	for _, args := range [][]string{
		{filepath.Join(home, "missing.db")},
		{filepath.Join(home, "missing.db"), "--apply"},
		{filepath.Join(home, ".roca", "plugins", "roca-ops", "roca-ops.db")},
	} {
		if failed := run(nil, args...); failed.code == 0 {
			t.Fatalf("invalid corpus accepted: %+v", failed)
		}
	}
	if _, err := os.Stat(filepath.Join(home, "missing.db")); !os.IsNotExist(err) {
		t.Fatalf("refusal created a missing corpus: %v", err)
	}

	db = open()
	execute(db, `INSERT INTO sessions(session_id, source_agent, started_at, title, metadata) VALUES
		('original-copy', 'claude', '2026-07-30T21:22:20.769Z', 'Old title', '{"fixture":1}'),
		('original-copz', 'claude', '2026-07-30T21:22:20.769Z', 'Old title', '{"fixture":2}'),
		('original-copq', 'claude', '2026-07-30T21:22:20.769Z', 'Old title', '{"fixture":3}'),
		('resumed-session', 'claude', '2026-07-30T21:22:20.769Z', 'New title', '{}'),
		('other-agent', 'pi', '2026-07-30T21:22:20.769Z', 'Old title', '{}'),
		('separate-fork', 'claude', '2026-07-30T21:22:20.769Z', 'Independent fork', '{}');
		INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES
		('original-copy', 7, 'first question', 'first answer'),
		('original-copq', 7, 'extra line', 'extra reply'),
		('resumed-session', 1, 'prefix first question', ''),
		('resumed-session', 2, '', 'prefix first answer'),
		('resumed-session', 3, 'next question', 'next answer'),
		('other-agent', 1, 'first question', 'first answer'),
		('separate-fork', 1, 'first question', 'unique reply')`)
	db.Close()
	if warnings := doctorWarnings(); len(warnings) != 1 || !strings.Contains(warnings[0], "3 extra rows in 1 group") {
		t.Fatalf("doctor count before cross-ID collapse = %q", warnings)
	}
	wantCrossIDCounts := counts()
	wantCrossIDCounts[0] -= 3
	wantCrossIDCounts[1]--
	result := world.runAt(home, binary, "dedup", "sessions", "--apply")
	if result.code != 0 {
		t.Fatalf("cross-ID collapse: %+v", result)
	}
	if got := counts(); got != wantCrossIDCounts {
		t.Fatalf("cross-ID collapse counts = %v, want %v", got, wantCrossIDCounts)
	}
	if warnings := doctorWarnings(); len(warnings) != 0 {
		t.Fatalf("doctor after cross-ID collapse = %q", warnings)
	}
	db = open()
	defer db.Close()
	var sessions, texts, canonicalIDs string
	err = db.QueryRow(`SELECT
		(SELECT group_concat(session_id, ' ' ORDER BY session_id) FROM sessions WHERE started_at = '2026-07-30T21:22:20.769Z'),
		(SELECT group_concat(human_text || '/' || agent_text, '|' ORDER BY exchange_number) FROM exchanges WHERE session_id = 'resumed-session'),
		(SELECT group_concat(canonical_id, ' ' ORDER BY old_id) FROM session_id_remaps WHERE old_id IN ('original-copy', 'original-copz', 'original-copq'))`).Scan(&sessions, &texts, &canonicalIDs)
	if err != nil || sessions != "other-agent resumed-session separate-fork" ||
		texts != "prefix first question/|/prefix first answer|next question/next answer|extra line/extra reply" || canonicalIDs != "resumed-session resumed-session resumed-session" {
		t.Fatalf("cross-ID collapse kept %q with texts %q and remaps to %q: %v", sessions, texts, canonicalIDs, err)
	}

	add("p", "0", "2026-01-16", "contained copies with distinct children", 1)
	add("p", "1", "2026-01-16", "contained copies with distinct children", 1)
	copyID := id("p", "1")
	execute(db, `UPDATE tool_uses SET tool_params_summary = 'sample.txt' WHERE session_id = ?`, copyID)
	execute(db, `INSERT INTO thinking_blocks(session_id, exchange_number, full_text)
		VALUES (?, 1, 'thinking only the copy holds')`, copyID)
	if result := world.runAt(home, binary, "dedup", "sessions", "--apply"); result.code != 0 {
		t.Fatalf("contained copy collapse: %+v", result)
	}
	var tools, thinking int
	if err := db.QueryRow(`SELECT
		(SELECT COUNT(*) FROM tool_uses WHERE session_id = ? AND tool_name = 'p' AND tool_params_summary = 'sample.txt'),
		(SELECT COUNT(*) FROM thinking_blocks WHERE session_id = ? AND full_text = 'thinking only the copy holds')`,
		copyID, copyID).Scan(&tools, &thinking); err != nil || tools != 1 || thinking != 1 {
		t.Fatalf("contained copy has %d calls with params and %d extra thinking blocks, want one of each: %v", tools, thinking, err)
	}
}

func TestCollapseSiblingMemoriesAndIdRemaps(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home, world := initializedDistributionHome(t, "roca-sibling-remaps-", binary)
	corpus := filepath.Join(home, ".roca", "plugins", "roca-corpus", "roca-corpus.db")
	stem := strings.Repeat("m", 35)
	kept, removed, shorter, unmatched, renumbered := stem+"0", stem+"1", stem+"2", stem+"3", stem+"4"
	db, err := bundledplugin.OpenDatabase(corpus, false)
	if err != nil {
		t.Fatal(err)
	}
	for _, statement := range []string{
		`INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('` + kept + `', '2026-01-01', 'remaps', '{"copy":0}'), ('` + removed + `', '2026-01-01', 'remaps', '{"copy":1}')`,
		`INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES ('` + kept + `', 1, 'same', 'answer'), ('` + removed + `', 1, 'same', 'answer')`,
		`INSERT INTO thinking_blocks(session_id, exchange_number, full_text) VALUES ('` + kept + `', 1, 'thought'), ('` + removed + `', 1, 'thought')`,
		`INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('` + shorter + `', '2026-01-01', 'remaps', '{"copy":2}')`,
		`INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('` + unmatched + `', '2026-01-01', 'remaps', '{"copy":3}')`,
		`INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES ('` + kept + `', 2, 'next', 'answer'), ('` + removed + `', 2, 'next', 'answer'), ('` + shorter + `', 1, 'same', 'ans')`,
		`INSERT INTO exchanges(session_id, exchange_number, human_text) VALUES ('` + kept + `', 3, 'last'), ('` + removed + `', 3, 'last'), ('` + unmatched + `', 4, 'no counterpart')`,
		`INSERT INTO thinking_blocks(session_id, exchange_number, full_text) VALUES ('` + unmatched + `', 4, 'no counterpart')`,
		`INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('` + renumbered + `', '2026-01-01', 'remaps', '{"copy":4}')`,
		`INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES ('` + renumbered + `', 1, 'next', 'answer')`,
		`INSERT INTO thinking_blocks(session_id, exchange_number, full_text) VALUES ('` + renumbered + `', 2, 'thought')`,
		`INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES ('` + kept + `', 4, 'same', 'answer'), ('` + removed + `', 4, 'same', 'answer')`,
	} {
		if _, err := db.Exec(statement); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := db.Exec(`INSERT INTO memories(layer, content, origin, source_session) VALUES
		('fact', 'same memory', 'agent', ?), ('fact', 'same memory', 'agent', ?), ('fact', 'same memory', 'agent', ?)`, kept, removed, shorter); err != nil {
		t.Fatal(err)
	}
	var keptExchange, removedExchange, keptThinking, removedThinking, keptMemory, removedMemory int64
	var shorterExchange, shorterMemory, unmatchedExchange, unmatchedThinking, keptNext, renumberedExchange, renumberedThinking, keptRepeat, removedRepeat int64
	for query, dest := range map[string]*int64{
		`SELECT id FROM exchanges WHERE session_id = '` + kept + `' AND exchange_number = 1`:      &keptExchange,
		`SELECT id FROM exchanges WHERE session_id = '` + removed + `' AND exchange_number = 1`:   &removedExchange,
		`SELECT id FROM exchanges WHERE session_id = '` + shorter + `' AND exchange_number = 1`:   &shorterExchange,
		`SELECT id FROM exchanges WHERE session_id = '` + unmatched + `' AND exchange_number = 4`: &unmatchedExchange,
		`SELECT id FROM exchanges WHERE session_id = '` + kept + `' AND exchange_number = 2`:      &keptNext,
		`SELECT id FROM exchanges WHERE session_id = '` + renumbered + `'`:                        &renumberedExchange,
		`SELECT id FROM thinking_blocks WHERE session_id = '` + renumbered + `'`:                  &renumberedThinking,
		`SELECT id FROM exchanges WHERE session_id = '` + kept + `' AND exchange_number = 4`:      &keptRepeat,
		`SELECT id FROM exchanges WHERE session_id = '` + removed + `' AND exchange_number = 4`:   &removedRepeat,
		`SELECT id FROM thinking_blocks WHERE session_id = '` + unmatched + `'`:                   &unmatchedThinking,
		`SELECT id FROM thinking_blocks WHERE session_id = '` + kept + `'`:                        &keptThinking,
		`SELECT id FROM thinking_blocks WHERE session_id = '` + removed + `'`:                     &removedThinking,
		`SELECT id FROM memories WHERE source_session = '` + kept + `'`:                           &keptMemory,
		`SELECT id FROM memories WHERE source_session = '` + removed + `'`:                        &removedMemory,
		`SELECT id FROM memories WHERE source_session = '` + shorter + `'`:                        &shorterMemory,
	} {
		if err := db.QueryRow(query).Scan(dest); err != nil {
			t.Fatal(err)
		}
	}
	for _, statement := range []string{
		`CREATE TABLE dedup_runs(run_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, started_at TEXT NOT NULL, committed_at TEXT)`,
		`INSERT INTO dedup_runs VALUES ('run', 'sha', 'now', 'now')`,
		`CREATE TABLE session_id_remaps(old_id TEXT PRIMARY KEY, canonical_id TEXT NOT NULL REFERENCES sessions(session_id), dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL, mapped_at TEXT NOT NULL DEFAULT (datetime('now')))`,
		`CREATE TABLE exchange_id_remaps(old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id), dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL, mapped_at TEXT NOT NULL DEFAULT (datetime('now')))`,
		`CREATE TABLE thinking_block_id_remaps(old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES thinking_blocks(id), dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL, mapped_at TEXT NOT NULL DEFAULT (datetime('now')))`,
		`CREATE TABLE memory_id_remaps(old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES memories(id), dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL, old_created_at TEXT NOT NULL, mapped_at TEXT NOT NULL DEFAULT (datetime('now')))`,
	} {
		if _, err := db.Exec(statement); err != nil {
			t.Fatal(err)
		}
	}
	for statement, args := range map[string][]any{
		`INSERT INTO session_id_remaps VALUES ('old-session', ?, 'run', 'sha', 'now')`:     {removed},
		`INSERT INTO exchange_id_remaps VALUES (9001, ?, 'run', 'sha', 'now')`:             {removedExchange},
		`INSERT INTO thinking_block_id_remaps VALUES (9002, ?, 'run', 'sha', 'now')`:       {removedThinking},
		`INSERT INTO memory_id_remaps VALUES (9003, ?, 'run', 'sha', 'then', 'now')`:       {removedMemory},
		`INSERT INTO session_id_remaps VALUES ('shorter-session', ?, 'run', 'sha', 'now')`: {shorter},
		`INSERT INTO exchange_id_remaps VALUES (9004, ?, 'run', 'sha', 'now')`:             {shorterExchange},
		`INSERT INTO memory_id_remaps VALUES (9005, ?, 'run', 'sha', 'then', 'now')`:       {shorterMemory},
		`INSERT INTO exchange_id_remaps VALUES (9006, ?, 'run', 'sha', 'now')`:             {unmatchedExchange},
		`INSERT INTO thinking_block_id_remaps VALUES (9007, ?, 'run', 'sha', 'now')`:       {unmatchedThinking},
		`INSERT INTO exchange_id_remaps VALUES (9008, ?, 'run', 'sha', 'now')`:             {renumberedExchange},
		`INSERT INTO thinking_block_id_remaps VALUES (9009, ?, 'run', 'sha', 'now')`:       {renumberedThinking},
		`INSERT INTO exchange_id_remaps VALUES (9010, ?, 'run', 'sha', 'now')`:             {removedRepeat},
	} {
		if _, err := db.Exec(statement, args...); err != nil {
			t.Fatal(err)
		}
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	result := world.runAt(home, binary, "dedup", "sessions", "--apply")
	if result.code != 0 {
		t.Fatalf("collapse: %+v", result)
	}
	db, err = bundledplugin.OpenDatabase(corpus, false)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	var memories int
	if err := db.QueryRow(`SELECT COUNT(*) FROM memories WHERE source_session = ?`, kept).Scan(&memories); err != nil || memories != 1 {
		t.Fatalf("kept memories = %d, want one: %v", memories, err)
	}
	checks := []struct {
		query string
		want  any
	}{
		{`SELECT canonical_id FROM session_id_remaps WHERE old_id = 'old-session'`, kept},
		{`SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9001`, keptExchange},
		{`SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9002`, keptThinking},
		{`SELECT canonical_id FROM memory_id_remaps WHERE old_id = 9003`, keptMemory},
		{`SELECT canonical_id FROM session_id_remaps WHERE old_id = 'shorter-session'`, kept},
		{`SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9004`, keptExchange},
		{`SELECT canonical_id FROM memory_id_remaps WHERE old_id = 9005`, keptMemory},
		{`SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9006`, unmatchedExchange},
		{`SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9007`, unmatchedThinking},
		{`SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9008`, keptNext},
		{`SELECT canonical_id FROM thinking_block_id_remaps WHERE old_id = 9009`, keptThinking},
		{`SELECT canonical_id FROM exchange_id_remaps WHERE old_id = 9010`, keptRepeat},
	}
	for _, check := range checks {
		var got any
		if err := db.QueryRow(check.query).Scan(&got); err != nil || fmt.Sprint(got) != fmt.Sprint(check.want) {
			t.Fatalf("%s = %v, want %v: %v", check.query, got, check.want, err)
		}
	}
	rows, err := db.Query(`PRAGMA foreign_key_check`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	if rows.Next() {
		var table string
		var rowid, parent any
		var fk int
		if err := rows.Scan(&table, &rowid, &parent, &fk); err != nil {
			t.Fatal(err)
		}
		t.Fatalf("foreign key violation: %s row %v references %v (fk %d)", table, rowid, parent, fk)
	}
}
