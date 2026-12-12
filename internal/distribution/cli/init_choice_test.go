package cli

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/thellmwhisperer/la-roca/internal/store"
)

func TestInitMachineDurationExcludesPromptWait(t *testing.T) {
	if got := initMachineDuration(9*time.Second, 7*time.Second); got != 2*time.Second {
		t.Fatalf("machine duration = %s, want 2s", got)
	}
	if got := initMachineDuration(7*time.Second, 9*time.Second); got != 0 {
		t.Fatalf("negative machine duration was not clamped: %s", got)
	}
}

func TestInitAsksForNewOrAUserSuppliedAdoptionPath(t *testing.T) {
	t.Run("new", func(t *testing.T) {
		home := hermeticHome(t)
		out, err := runInitChoice(t, true, "new\n", "init")
		if err != nil {
			t.Fatalf("init: %v\n%s", err, out)
		}
		database := filepath.Join(home, ".roca", "roca.db")
		assertTranscriptLines(t, "new", out,
			"no database at "+database,
			"new: create an empty database here, then index the agent history found on this machine",
			"adopt: if you already have a La Roca database elsewhere, type its path and a copy is brought here; the original is never touched",
			"schema: 17 required structures created",
		)
		assertTranscript(t, "new", out, "[new/adopt]", "created a fresh database", "index")
		assertSchemaLine(t, "new", out, "schema: 17 required structures created")
		if _, err := os.Stat(database); err != nil {
			t.Fatal(err)
		}
	})

	t.Run("adopt", func(t *testing.T) {
		home := hermeticHome(t)
		source := seedCandidate(t, filepath.Join(home, "import", "candidate.db"))
		before, err := os.ReadFile(source)
		if err != nil {
			t.Fatal(err)
		}
		out, err := runInitChoice(t, true, "adopt\n"+source+"\n", "init")
		if err != nil {
			t.Fatalf("init: %v\n%s", err, out)
		}
		assertTranscript(t, "adopt", out,
			"[new/adopt]", "Path to the database to adopt", source, "bytes",
			"original stays untouched", "adopted by copy", filepath.Join(home, ".roca", "roca.db"),
		)
		after, err := os.ReadFile(source)
		if err != nil {
			t.Fatal(err)
		}
		if string(after) != string(before) {
			t.Fatal("the source database changed")
		}
	})
}

func TestInitOffersToKeepOrReinitializeItsHomeDatabase(t *testing.T) {
	home := hermeticHome(t)
	own := filepath.Join(home, ".roca", "roca.db")
	if out, err := runInitChoice(t, false, "", "init", "--db-path", own); err != nil {
		t.Fatalf("seed init: %v\n%s", err, out)
	}
	out, err := runInitChoice(t, true, "keep\n", "init")
	if err != nil {
		t.Fatalf("keep init: %v\n%s", err, out)
	}
	assertTranscript(t, "keep", out,
		"[keep/reinitialize]", "kept the existing home database")
	assertTranscriptLines(t, "keep", out,
		"keep: use the current database here, then index the agent history found on this machine",
		"reinitialize: permanently replace the current database with an empty one, then index the agent history found on this machine",
		"schema: 17 required structures verified",
	)
	assertSchemaLine(t, "keep", out, "schema: 17 required structures verified")
}

func TestReadOnlyInitRefusesBeforeTouchingTheDatabase(t *testing.T) {
	home := hermeticHome(t)
	writeConfig(t, home, "[features]\nplugins = false\n")
	path := filepath.Join(home, ".roca", "roca.db")
	const content = "memory to keep during read-only init"
	initMustSucceed(t, "init", "--db-path", path)
	initMustSucceed(t, "store", "--layer", "discovery", "--content", content)
	before, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}

	previous := terminalInput
	terminalInput = func(any) bool { return true }
	t.Cleanup(func() { terminalInput = previous })
	var out strings.Builder
	env := hermeticCLIEnv(&cliEnv{build: Build{Version: "test", Commit: "test-sha"}, out: &out, errOut: &out})
	code, err := executeWithEnv(env, []string{"--read-only", "init"}, strings.NewReader("reinitialize\n"))
	if code == ExitOK || err == nil || !strings.Contains(err.Error(), "read-only mode") {
		t.Errorf("read-only init = code %d, err %v; want a read-only mode refusal\n%s", code, err, &out)
	}
	after, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read the database after read-only init: %v", err)
	}
	if !bytes.Equal(after, before) {
		t.Error("read-only init changed the database bytes")
	}

	db, err := store.OpenReadOnly(path)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	var count int
	if err := db.SQL().QueryRowContext(t.Context(), `SELECT count(*) FROM memories WHERE content = ?`, content).Scan(&count); err != nil {
		t.Fatal(err)
	}
	if count != 1 {
		t.Errorf("stored memory count = %d, want 1", count)
	}
}

func TestInitLeavesAnExistingConfigByteExact(t *testing.T) {
	home := hermeticHome(t)
	configPath := filepath.Join(home, ".roca", "config.toml")
	if err := os.MkdirAll(filepath.Dir(configPath), 0o700); err != nil {
		t.Fatal(err)
	}
	before := "# operator choice\n[features]\nplugins = false\nroca_ops = false\ncron = false\nvector = true\n"
	if err := os.WriteFile(configPath, []byte(before), 0o600); err != nil {
		t.Fatal(err)
	}
	dbPath := filepath.Join(home, ".roca", "roca.db")
	if out, err := runInitChoice(t, false, "", "init", "--db-path", dbPath); err != nil {
		t.Fatalf("init: %v\n%s", err, out)
	}
	after, err := os.ReadFile(configPath)
	if err != nil {
		t.Fatal(err)
	}
	if string(after) != before {
		t.Fatalf("init changed the existing config:\n--- before ---\n%s--- after ---\n%s", before, after)
	}
}

func TestReinitializeRemovesTheRollbackJournal(t *testing.T) {
	home := hermeticHome(t)
	path := filepath.Join(home, ".roca", "roca.db")
	if out, err := runInitChoice(t, false, "", "init", "--db-path", path); err != nil {
		t.Fatalf("seed init: %v\n%s", err, out)
	}
	journal := path + "-journal"
	if err := os.WriteFile(journal, []byte("old data"), 0o600); err != nil {
		t.Fatal(err)
	}
	if out, err := runInitChoice(t, true, "reinitialize\n", "init"); err != nil {
		t.Fatalf("reinitialize: %v\n%s", err, out)
	}
	if _, err := os.Stat(journal); !os.IsNotExist(err) {
		t.Fatalf("rollback journal survived: %v", err)
	}
}

func TestInitNamesAnActualSchemaRepair(t *testing.T) {
	home := hermeticHome(t)
	own := seedCandidate(t, filepath.Join(home, ".roca", "roca.db"))
	db, err := store.Open(own)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := db.SQL().Exec(`DROP INDEX idx_memories_layer`); err != nil {
		db.Close()
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}

	out, err := runInitChoice(t, true, "keep\n", "init")
	if err != nil {
		t.Fatalf("repair init: %v\n%s", err, out)
	}
	assertSchemaLine(t, "repair", out,
		"schema: 17 required structures verified; repairs applied (1): the index is missing: idx_memories_layer")
}

func TestInitRefusesWithoutATerminalOrAnExplicitLocation(t *testing.T) {
	home := hermeticHome(t)
	out, err := runInitChoice(t, false, "new\n", "init")
	if err == nil {
		t.Fatalf("non-TTY init silently chose a database:\n%s", out)
	}
	for _, want := range []string{"interactive", "--db-path", "new or adopt"} {
		if !strings.Contains(out+err.Error(), want) {
			t.Errorf("refusal does not contain %q: %v\n%s", want, err, out)
		}
	}
	assertNoHomeDatabase(t, home, "non-TTY refusal")
}

func TestACommandWithoutADatabaseSaysToRunInitAndCreatesNothing(t *testing.T) {
	home := hermeticHome(t)
	out, err := runInitChoice(t, false, "", "query", "who", "is", "Ana")
	if err == nil {
		t.Fatalf("query opened a database that init never created:\n%s", out)
	}
	if !strings.Contains(out+err.Error(), "run `roca init`") {
		t.Fatalf("missing run-init remedy: %v\n%s", err, out)
	}
	assertNoHomeDatabase(t, home, "query")
}

func assertTranscript(t *testing.T, label, transcript string, wants ...string) {
	t.Helper()
	for _, want := range wants {
		if !strings.Contains(transcript, want) {
			t.Errorf("%s transcript does not contain %q:\n%s", label, want, transcript)
		}
	}
}

func assertTranscriptLines(t *testing.T, label, transcript string, wants ...string) {
	t.Helper()
	lines := strings.Split(transcript, "\n")
	for _, want := range wants {
		found := false
		for _, line := range lines {
			if strings.TrimSpace(line) == want {
				found = true
				break
			}
		}
		if !found {
			t.Errorf("%s transcript does not contain the exact line %q:\n%s", label, want, transcript)
		}
	}
}

func assertSchemaLine(t *testing.T, label, transcript, want string) {
	t.Helper()
	for _, line := range strings.Split(transcript, "\n") {
		if strings.HasPrefix(strings.TrimSpace(line), "schema:") {
			if strings.TrimSpace(line) != want {
				t.Errorf("%s schema line = %q, want %q", label, strings.TrimSpace(line), want)
			}
			return
		}
	}
	t.Errorf("%s transcript has no schema line:\n%s", label, transcript)
}

func assertNoHomeDatabase(t *testing.T, home, operation string) {
	t.Helper()
	if _, err := os.Stat(filepath.Join(home, ".roca", "roca.db")); !os.IsNotExist(err) {
		t.Fatalf("%s created the missing database", operation)
	}
}

func seedCandidate(t *testing.T, path string) string {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		t.Fatal(err)
	}
	db, err := store.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := store.Adopt(t.Context(), db, filepath.Join(filepath.Dir(path), "backups")); err != nil {
		db.Close()
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	return path
}

func runInitChoice(t *testing.T, tty bool, input string, args ...string) (string, error) {
	t.Helper()
	previous := terminalInput
	terminalInput = func(any) bool { return tty }
	t.Cleanup(func() { terminalInput = previous })
	return runRootErr(t, Build{Version: "test", Commit: "test-sha"},
		strings.NewReader(input), args...)
}
