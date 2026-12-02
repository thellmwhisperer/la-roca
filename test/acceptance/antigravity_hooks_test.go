//go:build acceptance

package acceptance

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestRealBinaryInstallsAntigravityHooksAndSkills(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	world := &distributionWorld{}
	config := filepath.Join(home, ".gemini", "config")
	hooksPath := filepath.Join(config, "hooks.json")
	operatorHook := `"operator" : {"SessionStart":[{"type":"command","command":"operator-start","timeout":5}]}`
	original := `{` + operatorHook + `}`
	if err := writeAcceptanceFixture(hooksPath, original); err != nil {
		t.Fatal(err)
	}
	cliSettingsPath := filepath.Join(home, ".gemini", "antigravity-cli", "settings.json")
	cliSettings := `{"colorScheme":"dark","historySize":100}`
	if err := writeAcceptanceFixture(cliSettingsPath, cliSettings); err != nil {
		t.Fatal(err)
	}
	read := func(path string) string {
		t.Helper()
		body, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		return string(body)
	}
	brokenConfig := filepath.Join(home, ".roca", "broken.toml")
	if err := writeAcceptanceFixture(brokenConfig, "[broken"); err != nil {
		t.Fatal(err)
	}
	failed := world.runAtInput(home, binary, "", []string{"ROCA_CONFIG=" + brokenConfig},
		"hooks", "install", "antigravity")
	if failed.code == 0 || read(hooksPath) != original {
		t.Fatalf("installation with invalid La Roca config changed Antigravity hooks: %+v", failed)
	}

	for _, args := range [][]string{
		{"hooks", "install", "antigravity"},
		{"hooks", "install", "antigravity", "--read-only"},
	} {
		if result := world.runAt(home, binary, args...); result.code != 0 {
			t.Fatalf("install: %+v", result)
		}
	}
	installed := read(hooksPath)
	if !strings.Contains(installed, operatorHook) {
		t.Fatalf("installation rewrote the operator's named hook: %s", installed)
	}
	var document map[string]struct {
		SessionStart []struct {
			Type    string
			Command string
			Timeout int
		}
	}
	if err := json.Unmarshal([]byte(installed), &document); err != nil {
		t.Fatal(err)
	}
	handlers := document["roca"].SessionStart
	if len(document) != 2 || len(handlers) != 1 || handlers[0].Type != "command" ||
		handlers[0].Timeout != 30 ||
		!strings.HasSuffix(handlers[0].Command, " hooks run session --runtime antigravity") {
		t.Fatalf("Antigravity hooks.json = %s", installed)
	}
	hook := exec.CommandContext(t.Context(), "sh", "-c", handlers[0].Command)
	hook.Dir = config
	hook.Env = distributionEnvironment(home, binary)
	body, err := hook.Output()
	if err != nil {
		t.Fatalf("run installed hook %q: %v", handlers[0].Command, err)
	}
	var output struct {
		InjectSteps []struct {
			SystemMessage struct {
				SystemMessage string `json:"systemMessage"`
			} `json:"systemMessage"`
		} `json:"injectSteps"`
	}
	if err := json.Unmarshal(body, &output); err != nil {
		t.Fatal(err)
	}
	if len(output.InjectSteps) != 1 ||
		!strings.Contains(output.InjectSteps[0].SystemMessage.SystemMessage, "roca vector query") {
		t.Fatalf("SessionStart did not teach semantic search: %s", body)
	}
	for _, skill := range []string{"roca", "roca-operations", "roca-semantica", "roca-vector"} {
		path := filepath.Join(config, "skills", skill, "SKILL.md")
		if body := read(path); !strings.Contains(body, "\nname: "+skill+"\n") {
			t.Errorf("%s has no frontmatter name %q", path, skill)
		}
	}
	if _, err := os.Stat(filepath.Join(home, ".gemini", "antigravity-cli", "skills")); !os.IsNotExist(err) {
		t.Errorf("skills were written outside Antigravity's customization root: %v", err)
	}
	if _, err := os.Stat(filepath.Join(config, "mcp_config.json")); !os.IsNotExist(err) {
		t.Fatalf("Antigravity received MCP configuration: %v", err)
	}
	if got := read(cliSettingsPath); got != cliSettings {
		t.Fatalf("Antigravity CLI settings changed to %s", got)
	}

	if result := world.runAt(home, binary, "hooks", "uninstall", "antigravity"); result.code != 0 {
		t.Fatalf("uninstall: %+v", result)
	}
	var before, after any
	if err := json.Unmarshal([]byte(original), &before); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal([]byte(read(hooksPath)), &after); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(before, after) {
		t.Fatalf("operator's hooks changed from %v to %v", before, after)
	}
}
