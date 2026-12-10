//go:build acceptance

package acceptance

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"

	"github.com/cucumber/godog"
	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

func registerIngestDuplicateSteps(ctx *godog.ScenarioContext, w *ingestAcceptanceWorld) {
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
		_, err = corpus.Exec(`UPDATE hermes.sessions SET id=?1 WHERE id=?6;
			UPDATE hermes.messages SET session_id=?1 WHERE session_id=?6;
			INSERT INTO hermes.sessions (id, title, started_at, ended_at)
			SELECT ?4, 'active Hermes source', started_at, ended_at FROM hermes.sessions WHERE id=?1;
			INSERT INTO hermes.messages (session_id, role, content, timestamp, active)
			SELECT ?4, role, content, timestamp, active FROM hermes.messages WHERE session_id=?1;
			INSERT INTO sessions (session_id, source_agent, started_at, title, source_surface)
			VALUES (?2, 'hermes', ?3, 'hermes', 'Hermes'),
			  (?4, 'hermes', ?3, 'active Hermes source', 'Hermes'),
			  (?5, 'hermes', ?3, 'archived Hermes note', 'Hermes');
			INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
			VALUES (?2, 2, 'question', 'answer'),
			  (?4, 1, 'archived question', 'archived answer'),
			  (?5, 1, 'archived question', 'archived answer')`,
			w.sessionID, w.sessionID[:len(w.sessionID)-1]+"0", parsers.ISOFromEpochSeconds(1785542400), archiveStem+"9", w.seeded[0], seeded)
		return err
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
