//go:build acceptance

package acceptance

import (
	"bufio"
	"crypto/sha256"
	"fmt"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"strings"

	"github.com/thellmwhisperer/la-roca/internal/artifact"
)

const settingsWithoutAuthorshipHook = `{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"other-tool"}]}]}}`

func (w *distributionWorld) removeRegisteredPromptAndHook() error {
	if err := w.ensurePrepared(); err != nil {
		return err
	}
	if run := w.run("hooks", "install", "claude"); run.code != 0 {
		return fmt.Errorf("install Claude hook: %s%s", run.stdout, run.stderr)
	}
	if run := w.run("hooks", "install", "claude"); run.code != 0 {
		return fmt.Errorf("reinstall registered Claude hook: %s%s", run.stdout, run.stderr)
	}
	if err := w.installSkillFor("codex"); err != nil {
		return err
	}
	if w.last.code != 0 {
		return fmt.Errorf("install Codex skill: %s%s", w.last.stdout, w.last.stderr)
	}
	edited, err := distributionSkillPath("codex", w.home)
	if err != nil {
		return err
	}
	if err := os.WriteFile(edited, []byte(artifact.Zoned("operator SYSTEM edit\n", "")), 0o600); err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(w.home, ".roca", "config.toml"),
		[]byte(distributionPreparedConfig+"artifact_refresh = true\n"), 0o600); err != nil {
		return err
	}
	prompt := filepath.Join(w.home, ".roca", "prompt.md")
	settings := filepath.Join(w.home, ".claude", "settings.json")
	registry, err := artifact.LoadRegistry(filepath.Join(w.home, ".roca", "artifacts.json"))
	if err != nil {
		return err
	}
	if _, ok := registry.Find("prompt", "", prompt); !ok {
		return fmt.Errorf("init did not register %s", prompt)
	}
	if _, ok := registry.Find("hook", "claude", settings); !ok {
		return fmt.Errorf("hooks install did not register %s", settings)
	}
	if err := os.Remove(prompt); err != nil {
		return err
	}
	return os.WriteFile(settings, []byte(settingsWithoutAuthorshipHook), 0o600)
}

func (w *distributionWorld) updateTwiceAtCurrentRelease() error {
	binary, err := newStampedBinary()
	if err != nil {
		return err
	}
	installed := filepath.Join(w.home, "bin", "roca")
	if err := copyAcceptanceFile(binary, installed, 0o755); err != nil {
		return err
	}
	channel := httptest.NewTLSServer(http.HandlerFunc(func(out http.ResponseWriter, _ *http.Request) {
		fmt.Fprintf(out, `{"tag_name":%q,"assets":[]}`, theNewVersion)
	}))
	defer channel.Close()
	writeTLSCertificate(filepath.Join(w.home, "tls-ca.pem"), channel)
	args := []string{"update", "--api", channel.URL, "--repo", "example/roca"}
	w.state["firstArtifactUpdate"] = w.runAt(w.home, installed, args...)
	w.last = w.runAt(w.home, installed, args...)
	return nil
}

func (w *distributionWorld) checkArtifactRemovalReports() error {
	first := w.state["firstArtifactUpdate"].(distributionRun)
	second := w.last
	if first.code != 0 || second.code != 0 {
		return fmt.Errorf("first update exited %d and second exited %d: %s%s", first.code, second.code, first.stderr, second.stderr)
	}
	prompt := filepath.Join(w.home, ".roca", "prompt.md")
	settings := filepath.Join(w.home, ".claude", "settings.json")
	for _, path := range []string{prompt, settings} {
		if strings.Count(first.stdout+first.stderr, path) != 1 ||
			!strings.Contains(first.stderr, path+" was removed after La Roca registered it and is no longer tracked") {
			return fmt.Errorf("first update did not report forgetting %s once: %s%s", path, first.stdout, first.stderr)
		}
		if strings.Contains(second.stdout+second.stderr, path) {
			return fmt.Errorf("second update still mentioned %s: %s%s", path, second.stdout, second.stderr)
		}
	}
	edited, err := distributionSkillPath("codex", w.home)
	if err != nil {
		return err
	}
	editWarning := edited + " has edits in its SYSTEM zone"
	if !strings.Contains(first.stderr, editWarning) || !strings.Contains(second.stderr, editWarning) {
		return fmt.Errorf("both updates must warn about the edited SYSTEM zone: %s%s", first.stderr, second.stderr)
	}
	if _, err := os.Stat(prompt); !os.IsNotExist(err) {
		return fmt.Errorf("deleted prompt was restored: %v", err)
	}
	body, err := os.ReadFile(settings)
	if err != nil || string(body) != settingsWithoutAuthorshipHook {
		return fmt.Errorf("Claude settings changed after the hook was removed: %s (%v)", body, err)
	}
	return nil
}

func (w *distributionWorld) updateAgainstUnreachableRelease() error {
	if err := w.ensurePrepared(); err != nil {
		return err
	}
	before, err := fingerprintHome(w.home)
	if err != nil {
		return err
	}
	w.state["updateBefore"] = before
	records, err := executionLogRecords(w.home)
	if err != nil {
		return err
	}
	w.state["updateLogRecords"] = records
	w.last = w.run("update", "--api", "http://127.0.0.1:1", "--repo", "synthetic/unreachable", "--binary", w.installed)
	return nil
}

func (w *distributionWorld) failedUpdateChangesNothing() error {
	if w.last.code == 0 {
		return fmt.Errorf("update succeeded against an unreachable release")
	}
	message := strings.ToLower(w.last.stdout + w.last.stderr)
	if !strings.Contains(message, "error:") || !strings.Contains(message, "release") || strings.Contains(message, "panic") || strings.Contains(message, "traceback") {
		return fmt.Errorf("update failure is not plain: %s", message)
	}
	after, err := fingerprintHome(w.home)
	if err != nil {
		return err
	}
	if before := w.state["updateBefore"].(map[string]string); !reflect.DeepEqual(after, before) {
		return fmt.Errorf("failed update changed the installation:\nbefore=%v\nafter=%v", before, after)
	}
	records, err := executionLogRecords(w.home)
	if err != nil {
		return err
	}
	if before := w.state["updateLogRecords"].(int); records != before+1 {
		return fmt.Errorf("failed update added %d audit records, want 1", records-before)
	}
	return nil
}

func fingerprintHome(home string) (map[string]string, error) {
	result := map[string]string{}
	err := filepath.WalkDir(home, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() {
			if path == filepath.Join(home, ".roca", "logs") {
				return filepath.SkipDir
			}
			return nil
		}
		relative, _ := filepath.Rel(home, path)
		body, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		sum := sha256.Sum256(body)
		result[relative] = fmt.Sprintf("%x", sum)
		return nil
	})
	return result, err
}

func executionLogRecords(home string) (int, error) {
	files, err := filepath.Glob(filepath.Join(home, ".roca", "logs", "executions-*.jsonl"))
	if err != nil {
		return 0, err
	}
	total := 0
	for _, path := range files {
		file, err := os.Open(path)
		if err != nil {
			return 0, err
		}
		scanner := bufio.NewScanner(file)
		for scanner.Scan() {
			total++
		}
		scanErr := scanner.Err()
		closeErr := file.Close()
		if scanErr != nil {
			return 0, scanErr
		}
		if closeErr != nil {
			return 0, closeErr
		}
	}
	return total, nil
}
