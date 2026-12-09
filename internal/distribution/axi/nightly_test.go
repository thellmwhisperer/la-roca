package axi_test

import (
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/thellmwhisperer/la-roca/internal/distribution/bundledplugin"
	"github.com/thellmwhisperer/la-roca/internal/distribution/rocacron"
)

func TestMenuWarnsFailedNightly(t *testing.T) {
	home := t.TempDir()
	binary := filepath.Join(home, "roca")
	build := exec.Command("go", "build", "-o", binary, "./cmd/roca")
	build.Dir = "../../.."
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("build roca: %v\n%s", err, out)
	}

	t.Setenv("HOME", home)
	t.Setenv("ROCA_DB_PATH", "")
	t.Setenv("ROCA_CONFIG", "")
	root := filepath.Join(home, ".roca", "plugins")
	if _, err := rocacron.Ensure(root, home, "test"); err != nil {
		t.Fatal(err)
	}
	db, err := bundledplugin.OpenDatabase(filepath.Join(root, rocacron.Name, rocacron.DatabaseFilename), false)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	record := func(train, ride, date, gate string, exit any) {
		t.Helper()
		if _, err := db.Exec(`INSERT INTO journeys
			(train, ride, plugin, started_at, ended_at, duration_ms, exit_code, gate_status)
			VALUES (?, ?, 'core', ?, ?, 0, ?, ?)`, train, ride, date, date, exit, gate); err != nil {
			t.Fatal(err)
		}
	}
	menu := func() string {
		t.Helper()
		out, err := exec.Command(binary).Output()
		if err != nil {
			t.Fatalf("bare roca: %v", err)
		}
		return string(out)
	}

	record("nightly", "ingest", "2026-12-09T05:00:00Z", "ready", 1)
	record("nightly", "vector_delta", "2026-12-09T05:01:42Z", "deferred_after_ingest", nil)
	record("other", "audit", "2026-12-09T06:00:00Z", "ready", 0)
	const prefix = "warning: nightly "
	const warning = "warning: nightly ride \"ingest\" failed on 2026-12-09. See `roca exec \"SELECT error, stdout, stderr FROM plugin_roca_cron.journeys WHERE id = 1\"`\n"
	if got := menu(); strings.Count(got, prefix) != 1 || !strings.Contains(got, warning) {
		t.Fatalf("bare roca should print one warning for the failed ingest:\n%s", got)
	}

	record("nightly", "ingest", "2026-12-10T05:00:00Z", "ready", 0)
	if got := menu(); strings.Contains(got, prefix) {
		t.Fatalf("bare roca warned after a successful nightly journey:\n%s", got)
	}
}
