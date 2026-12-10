package ingest

import (
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func TestDesktopRewindMergesIntoOneSession(t *testing.T) {
	const parent = "11111111-aaaa-bbbb-cccc-111111111111"
	const child = "22222222-aaaa-bbbb-cccc-222222222222"
	home := t.TempDir()
	roots := ResolveRoots(Environment{GOOS: "linux", Home: home}, Settings{})
	fixtures := filepath.Join("testdata", "desktop-rewind")
	for _, id := range []string{parent, child} {
		name := id + ".jsonl"
		writeFixture(t, filepath.Join(roots.ClaudeProjects, "demo", name), filepath.Join(fixtures, name))
	}
	metadata := filepath.Join(roots.ClaudeDesktopSessions, "local_rewind.json")
	if err := os.MkdirAll(roots.ClaudeDesktopSessions, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(metadata, []byte(`{"cliSessionId":"`+child+`","title":"The two roads"}`), 0o600); err != nil {
		t.Fatal(err)
	}
	db, before := runIngest(t, roots)
	if before.Errors != 0 || before.After.Sessions != 2 || before.After.Exchanges != 4 {
		t.Fatalf("before reading the rewind link: %+v, errors: %+v", before.After, before.ErrorDetails)
	}

	writeFixture(t, metadata, filepath.Join(fixtures, "local_rewind.json"))
	want := []string{
		"Take the new road.|We reached the new bridge.|2026-12-07T01:02:00Z|2026-12-07T01:02:03Z",
		"Take the old road.|We reached the old bridge.|2026-12-07T01:01:00Z|2026-12-07T01:01:02Z",
		"Where are we?|At the fork.|2026-12-07T01:00:00Z|2026-12-07T01:00:01Z",
	}
	for pass := 1; pass <= 2; pass++ {
		result := runIngestOn(t, db, roots)
		if result.Errors != 0 {
			t.Fatalf("ingest %d: %+v", pass, result.ErrorDetails)
		}
		if ids := queryColumn(t, db.SQL(), "SELECT session_id FROM sessions"); !slices.Equal(ids, []string{child}) {
			t.Fatalf("ingest %d sessions = %v, want [%s]", pass, ids, child)
		}
		if turns := queryColumn(t, db.SQL(), `SELECT human_text || '|' || agent_text || '|' ||
			human_timestamp || '|' || agent_timestamp FROM exchanges
			WHERE session_id = '`+child+`' ORDER BY human_timestamp`); !slices.Equal(turns, want) {
			t.Fatalf("ingest %d turns = %q, want %q", pass, turns, want)
		}
		var canonical string
		if err := db.SQL().QueryRow(`SELECT canonical_id FROM session_id_remaps WHERE old_id = ?`, parent).Scan(&canonical); err != nil || canonical != child {
			t.Fatalf("ingest %d parent remap = %q, want %q: %v", pass, canonical, child, err)
		}
	}
}
