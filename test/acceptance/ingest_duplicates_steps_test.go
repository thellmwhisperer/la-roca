//go:build acceptance

package acceptance

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"

	"github.com/cucumber/godog"
	"github.com/thellmwhisperer/la-roca/internal/ingest"
	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

func registerIngestDuplicateSteps(ctx *godog.ScenarioContext, w *ingestAcceptanceWorld) {
	registerDesktopRewindSteps(ctx, w)
	const openCodeID = "opencode:opencode-acceptance-session"
	openCodeOrphan := openCodeID[:len(openCodeID)-1] + "0"
	ctx.Given(`^an OpenCode source session and its orphan sibling are ready to ingest$`, func() error {
		if err := w.seedOpenCodeSession(); err != nil {
			return err
		}
		corpus, err := w.openDB()
		if err != nil {
			return err
		}
		defer corpus.Close()
		_, err = corpus.Exec(`INSERT INTO sessions (session_id, source_agent, started_at)
			VALUES (?1, 'opencode', ?2);
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?1, 1, 'question', 'answer')`, openCodeOrphan, parsers.ISOFromEpochMS(1785542400000))
		return err
	})
	ctx.Then(`^the OpenCode conversation and orphan remap point to its only session$`, func() error {
		if err := expectQueryCount(w, `SELECT count(*) FROM sessions WHERE source_agent = 'opencode'`, 1); err != nil {
			return err
		}
		count, err := w.queryInt(`SELECT count(DISTINCT CASE
			WHEN human_text = 'question' THEN 'question'
			WHEN agent_text LIKE 'answer%' THEN 'answer'
			WHEN agent_text = 'second answer' THEN 'second answer' END)
			FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON canonical_id = session_id
			WHERE session_id = ?1 AND old_id = ?2`, openCodeID, openCodeOrphan)
		if err != nil {
			return err
		}
		if count != 3 {
			return fmt.Errorf("OpenCode remap and matching exchanges = %d, want 3", count)
		}
		return nil
	})
	ctx.When(`^the ingested Claude session is deleted from the corpus$`, func() error {
		db, err := w.openDB()
		if err != nil {
			return err
		}
		defer db.Close()
		_, err = db.Exec(`DELETE FROM exchanges WHERE session_id = ?1;
			DELETE FROM sessions WHERE session_id = ?1`, w.sessionID)
		return err
	})
	ctx.Then(`^the restored Claude session contains both exchanges$`, func() error {
		got, err := w.queryStrings(`SELECT human_text || ' / ' || agent_text
			FROM sessions JOIN exchanges USING (session_id)
			WHERE session_id = ? ORDER BY exchange_number`, w.sessionID)
		if err != nil {
			return err
		}
		want := []string{"question 1 / answer", "question 2 / answer"}
		if !slices.Equal(got, want) {
			return fmt.Errorf("restored Claude exchanges = %q, want %q", got, want)
		}
		return nil
	})
	ctx.Given(`^an extracted Anthropic export with two sibling sessions is ready to ingest$`, func() error {
		w.exportPath = filepath.Join(w.home, "declared-anthropic-export-duplicates")
		raw, err := os.ReadFile(filepath.Join("..", "..", "internal", "ingest", "testdata", "anthropic-export-duplicates", "conversations.json"))
		if err != nil {
			return err
		}
		// Preserve the shorter answer verbatim inside the longer copy.
		return writeFixture(filepath.Join(w.exportPath, "conversations.json"), strings.Replace(string(raw), "first, then", "first. Then", 1))
	})
	ctx.Given(`^a Hermes source session and its orphan sibling are ready to ingest$`, func() error {
		if err := w.seedHermesSession(""); err != nil {
			return err
		}
		const archiveStem = "hermes-fixture-session-20260802-000"
		corpus, err := w.openDB()
		if err != nil {
			return err
		}
		defer corpus.Close()
		if _, err := corpus.Exec(`ATTACH DATABASE ? AS hermes`, w.fixturePath); err != nil {
			return err
		}
		w.seeded = []string{archiveStem + "0"}
		seeded := w.sessionID
		w.sessionID = "hermes-acceptance-session-2026080209"
		// The archive pair starts a minute later: its copy of the source's
		// messages would otherwise make the source a cross-id duplicate of it.
		_, err = corpus.Exec(`UPDATE hermes.sessions SET id=?1 WHERE id=?6;
			UPDATE hermes.messages SET session_id=?1 WHERE session_id=?6;
			INSERT INTO hermes.sessions (id, title, started_at, ended_at)
			SELECT ?4, 'active Hermes source', started_at + 60, ended_at + 60 FROM hermes.sessions WHERE id=?1;
			INSERT INTO hermes.messages (session_id, role, content, timestamp, active)
			SELECT ?4, role, content, timestamp, active FROM hermes.messages WHERE session_id=?1;
			INSERT INTO sessions (session_id, source_agent, started_at, title, source_surface)
			VALUES (?2, 'hermes', ?3, 'hermes', 'Hermes'),
			  (?4, 'hermes', ?7, 'active Hermes source', 'Hermes'),
			  (?5, 'hermes', ?7, 'archived Hermes note', 'Hermes');
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?2, 2, 'question', 'answer'),
			  (?4, 1, 'archived question', 'archived answer'),
			  (?5, 1, 'archived question', 'archived answer')`,
			w.sessionID, w.sessionID[:len(w.sessionID)-1]+"0", parsers.ISOFromEpochSeconds(1785542400), archiveStem+"9", w.seeded[0], seeded, parsers.ISOFromEpochSeconds(1785542460))
		return err
	})
	ctx.Given(`^the Hermes orphan siblings were saved under an older machine name$`, func() error {
		hostname := ingest.ResolveRoots(ingest.Environment{Home: w.home}, ingest.Settings{}).Machine
		corpus, err := w.openDB()
		if err != nil {
			return err
		}
		defer corpus.Close()
		_, err = corpus.Exec(`UPDATE sessions SET machine = ?1
			WHERE session_id IN (substr(?2, 1, length(?2) - 1) || '0', ?3)`, "previous-"+hostname, w.sessionID, w.seeded[0])
		return err
	})
	ctx.Given(`^a Hermes source session and its orphan sibling with placeholder answers are ready to ingest$`, func() error {
		if err := w.seedHermesSession(""); err != nil {
			return err
		}
		corpus, err := w.openDB()
		if err != nil {
			return err
		}
		defer corpus.Close()
		if _, err := corpus.Exec(`ATTACH DATABASE ? AS hermes`, w.fixturePath); err != nil {
			return err
		}
		_, err = corpus.Exec(`UPDATE hermes.messages SET role = 'user', content = 'second question' WHERE id = 2;
			INSERT INTO sessions (session_id, source_agent, started_at, title, source_surface)
			VALUES (?1, 'hermes', ?2, 'hermes', 'Hermes');
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?1, 1, 'question', '[tool use]'), (?1, 2, 'second question', '[thinking only]');
			CREATE TABLE exchange_id_remaps (
				old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id));
			INSERT INTO exchange_id_remaps
			SELECT 1000 + exchange_number, id FROM exchanges WHERE session_id = ?1`,
			w.sessionID[:len(w.sessionID)-1]+"0", parsers.ISOFromEpochSeconds(1785542400))
		return err
	})
	ctx.Then(`^the Hermes session and exchange remaps point to the unanswered source turns$`, func() error {
		got, err := w.queryStrings(`SELECT human_text FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON session_id_remaps.canonical_id = sessions.session_id
			JOIN exchange_id_remaps ON exchange_id_remaps.canonical_id = exchanges.id
			WHERE session_id = ?1 AND session_id_remaps.old_id = substr(?1, 1, length(?1) - 1) || '0'
			  AND COALESCE(agent_text, '') = '' ORDER BY exchange_id_remaps.old_id`, w.sessionID)
		want := []string{"question", "second question"}
		if err != nil || !slices.Equal(got, want) {
			return fmt.Errorf("remapped unanswered turns = %q, want %q: %v", got, want, err)
		}
		return nil
	})
	ctx.Then(`^the Hermes exchange and orphan remap point to the source session$`, func() error {
		count, err := w.queryInt(`SELECT count(*) FROM sessions JOIN exchanges USING (session_id)
			JOIN session_id_remaps ON session_id_remaps.canonical_id = sessions.session_id
			WHERE sessions.session_id = ?1 AND old_id = substr(?1, 1, length(?1) - 1) || '0'
			  AND human_text = 'question' AND agent_text = 'answer'`, w.sessionID)
		if err != nil {
			return err
		}
		if count != 1 {
			return fmt.Errorf("source session %s has %d matching exchanges and remaps, want 1", w.sessionID, count)
		}
		return nil
	})
	ctx.Then(`^the Hermes sibling with text missing from the source stays in the corpus$`, func() error {
		count, err := w.queryInt(`SELECT count(*) FROM exchanges
			WHERE session_id=? AND agent_text='archived answer'`, w.seeded[0])
		if err != nil {
			return err
		}
		if count != 1 {
			return fmt.Errorf("archived Hermes exchange count = %d, want 1", count)
		}
		return nil
	})
	ctx.When(`^I run doctor$`, func() error {
		before, err := w.tableCounts()
		if err != nil {
			return err
		}
		if err := w.runDoctorJSON("--db-path", w.dbPath); err != nil {
			return err
		}
		after, err := w.tableCounts()
		w.countsBefore, w.countsAfter = before, after
		return err
	})
	ctx.Given(`^the roca-corpus plugin is uninstalled$`, func() error {
		result, err := w.runCommand("plugin", "uninstall", "roca-corpus", "--yes", "--db-path", w.dbPath)
		if err != nil {
			return err
		}
		if result.code != 0 {
			return fmt.Errorf("plugin uninstall code %d: %s%s", result.code, result.stdout, result.stderr)
		}
		if _, err := os.Stat(w.corpusPath()); !os.IsNotExist(err) {
			return fmt.Errorf("corpus database still present after uninstall: %v", err)
		}
		return nil
	})
	ctx.When(`^I run read-only doctor on the home without the corpus plugin$`, func() error {
		// Without --read-only, doctor reinstalls the bundled corpus plugin first.
		return w.runDoctorJSON("--read-only", "--db-path", w.dbPath)
	})
	ctx.Then(`^doctor warns of 1 extra row in 1 group with the SELECT that lists them$`, func() error {
		warnings := duplicateSessionWarnings(w.last.doc)
		if len(warnings) != 1 || !strings.Contains(warnings[0], "1 extra row in 1 group") {
			return fmt.Errorf("duplicate-sessions warnings = %q", warnings)
		}
		_, listing, ok := strings.Cut(warnings[0], `roca exec `)
		if !ok {
			return fmt.Errorf("warning carries no SELECT: %q", warnings[0])
		}
		other := filepath.Join(w.home, "other-installation")
		if err := writeFixture(filepath.Join(other, "config.toml"), "[layout]\nserving = \"legacy-serving\"\n"); err != nil {
			return err
		}
		command := exec.Command("/bin/sh", "-c", `exec "$0" exec `+listing, w.binary)
		command.Env = []string{
			"HOME=" + w.home,
			"ROCA_DB_PATH=" + filepath.Join(other, "roca.db"),
			"PATH=/usr/bin:/bin:/usr/sbin:/sbin",
			"TMPDIR=" + filepath.Join(w.home, "tmp"),
		}
		if directory := os.Getenv("GOCOVERDIR"); directory != "" {
			command.Env = append(command.Env, "GOCOVERDIR="+directory)
		}
		output, err := command.CombinedOutput()
		raw, readErr := os.ReadFile(filepath.Join(w.exportPath, "conversations.json"))
		if readErr != nil {
			return readErr
		}
		var conversations []struct {
			UUID string `json:"uuid"`
		}
		if readErr := json.Unmarshal(raw, &conversations); readErr != nil || len(conversations) != 2 {
			return fmt.Errorf("fixture conversations = %d: %v", len(conversations), readErr)
		}
		for _, conversation := range conversations {
			if err != nil || !strings.Contains(string(output), conversation.UUID) {
				return fmt.Errorf("listing SELECT does not list %s: %v: %s", conversation.UUID, err, output)
			}
		}
		return nil
	})
	ctx.Then(`^doctor carries no duplicate-sessions warning$`, func() error {
		if warnings := duplicateSessionWarnings(w.last.doc); len(warnings) != 0 {
			return fmt.Errorf("unexpected duplicate-sessions warnings: %q", warnings)
		}
		return nil
	})
	ctx.Then(`^the corpus session and exchange counts are the same before and after doctor$`, func() error {
		if w.countsBefore["sessions"] != 2 || w.countsBefore["exchanges"] != 2 {
			return fmt.Errorf("counts before doctor = %v, want 2 sessions and 2 exchanges", w.countsBefore)
		}
		for _, table := range []string{"sessions", "exchanges"} {
			if w.countsAfter[table] != w.countsBefore[table] {
				return fmt.Errorf("doctor changed %s from %d to %d", table, w.countsBefore[table], w.countsAfter[table])
			}
		}
		return nil
	})
}

func registerDesktopRewindSteps(ctx *godog.ScenarioContext, w *ingestAcceptanceWorld) {
	const parent = "11111111-aaaa-bbbb-cccc-111111111111"
	const child = "22222222-aaaa-bbbb-cccc-222222222222"
	fixtures := filepath.Join("..", "..", "internal", "ingest", "testdata", "desktop-rewind")
	ctx.Given(`^the transcripts of a rewound Desktop conversation are ready to ingest$`, func() error {
		for _, id := range []string{parent, child} {
			name := id + ".jsonl"
			path := filepath.Join(w.home, ".claude", "projects", "demo", name)
			data, err := os.ReadFile(filepath.Join(fixtures, name))
			if err != nil {
				return err
			}
			if err := writeFixture(path, string(data)); err != nil {
				return err
			}
			w.fixturePath = path
		}
		return nil
	})
	ctx.When(`^Desktop records the rewind and I run ingest again$`, func() error {
		db, err := w.openDB()
		if err != nil {
			return err
		}
		defer db.Close()
		// The parent's shared turn already survives an older exact-dedup remap.
		if _, err := db.Exec(`CREATE TABLE exchange_id_remaps (
			old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id));
			INSERT INTO exchange_id_remaps SELECT 1000, id
			FROM exchanges WHERE session_id = ? AND exchange_number = 1`, parent); err != nil {
			return err
		}
		data, err := os.ReadFile(filepath.Join(fixtures, "local_rewind.json"))
		if err != nil {
			return err
		}
		path := filepath.Join(w.appSupportPath(), "claude-code-sessions", "local_rewind.json")
		if err := writeFixture(path, string(data)); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	assertTurns := func(want []string) error {
		ids, err := w.queryStrings("SELECT session_id FROM sessions")
		if err != nil || !slices.Equal(ids, []string{child}) {
			return fmt.Errorf("sessions = %v, want [%s]: %v", ids, child, err)
		}
		turns, err := w.queryStrings(`SELECT human_text || '|' || agent_text || '|' ||
			human_timestamp || '|' || agent_timestamp FROM exchanges WHERE session_id = ? ORDER BY human_timestamp`, child)
		if err != nil || !slices.Equal(turns, want) {
			return fmt.Errorf("turns = %q, want %q: %v", turns, want, err)
		}
		remap, err := w.queryStrings("SELECT canonical_id FROM session_id_remaps WHERE old_id = ?", parent)
		if err != nil || !slices.Equal(remap, []string{child}) {
			return fmt.Errorf("parent remap = %v, want [%s]: %v", remap, child, err)
		}
		shared, err := w.queryStrings(`SELECT e.session_id FROM exchange_id_remaps r
			JOIN exchanges e ON e.id = r.canonical_id WHERE r.old_id = 1000 AND e.human_text = 'Where are we?'`)
		if err != nil || !slices.Equal(shared, []string{child}) {
			return fmt.Errorf("shared turn remap = %v, want [%s]: %v", shared, child, err)
		}
		return nil
	}
	turns := []string{
		"Where are we?|At the fork.|2026-12-07T01:00:00Z|2026-12-07T01:00:01Z",
		"Take the old road.|We reached the old bridge.|2026-12-07T01:01:00Z|2026-12-07T01:01:02Z",
		"Take the new road.|We reached the new bridge.|2026-12-07T01:02:00Z|2026-12-07T01:02:03Z",
	}
	ctx.Then(`^the child session holds the shared turn and both branches$`, func() error {
		return assertTurns(turns)
	})
	ctx.When(`^the child transcript grows and I run ingest again$`, func() error {
		return w.ingestAppendedTail(`{"type":"user","timestamp":"2026-12-07T01:03:00Z","message":{"content":"Take the old road."}}
{"type":"assistant","timestamp":"2026-12-07T01:03:04Z","message":{"content":[{"type":"text","text":"We reached the old bridge."}]}}
`)
	})
	ctx.Then(`^the child session holds all four turns and the old turn's tool and thinking$`, func() error {
		want := append(slices.Clone(turns), "Take the old road.|We reached the old bridge.|2026-12-07T01:03:00Z|2026-12-07T01:03:04Z")
		if err := assertTurns(want); err != nil {
			return err
		}
		attached, err := w.queryInt(`SELECT COUNT(*) FROM exchanges e
			JOIN tool_uses t USING (session_id, exchange_number)
			JOIN thinking_blocks b USING (session_id, exchange_number)
			WHERE e.session_id = ? AND e.human_timestamp = '2026-12-07T01:01:00Z'
				AND t.tool_name = 'Read' AND b.full_text = 'Check the old map.'`, child)
		if err != nil || attached != 1 {
			return fmt.Errorf("old turn's tool and thinking: matches = %d, want 1: %v", attached, err)
		}
		return nil
	})
}

func duplicateSessionWarnings(doc map[string]any) []string {
	raw, _ := doc["warnings"].([]any)
	var found []string
	for _, warning := range raw {
		if text, _ := warning.(string); strings.HasPrefix(text, "duplicate sessions:") {
			found = append(found, text)
		}
	}
	return found
}

// runDoctorJSON runs doctor --json with args and fails unless it exits 0 with JSON.
func (w *ingestAcceptanceWorld) runDoctorJSON(args ...string) error {
	result, err := w.runCommand(append([]string{"doctor"}, append(args, "--json")...)...)
	if err != nil {
		return err
	}
	if result.code != 0 || result.doc == nil {
		return fmt.Errorf("doctor code %d: %s%s", result.code, result.stdout, result.stderr)
	}
	return nil
}
