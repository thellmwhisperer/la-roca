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
	root := filepath.Join(home, ".gemini", "antigravity-cli")
	settingsPath := filepath.Join(root, "settings.json")
	original := `{"theme" : "operator","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"operator-start"}]}],"SessionEnd":[{"hooks":[{"type":"command","command":"operator-end"}]}]}}`
	if err := writeAcceptanceFixture(settingsPath, original); err != nil {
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
	if failed.code == 0 || read(settingsPath) != original {
		t.Fatalf("installation with invalid La Roca config changed Antigravity settings: %+v", failed)
	}

	for _, args := range [][]string{
		{"hooks", "install", "antigravity"},
		{"hooks", "install", "antigravity", "--read-only"},
	} {
		if result := world.runAt(home, binary, args...); result.code != 0 {
			t.Fatalf("install: %+v", result)
		}
	}
	settings := read(settingsPath)
	if !strings.Contains(settings, `"theme" : "operator"`) {
		t.Fatalf("installation rewrote the operator's settings: %s", settings)
	}
	commands, err := harnessHookCommands("antigravity", []byte(settings))
	if err != nil {
		t.Fatal(err)
	}
	if len(commands) != 2 || commands[0] != "operator-start" ||
		!strings.HasSuffix(commands[1], " hooks run session --runtime antigravity") {
		t.Fatalf("SessionStart commands = %v", commands)
	}
	hook := exec.CommandContext(t.Context(), "sh", "-c", commands[1])
	hook.Env = distributionEnvironment(home, binary)
	body, err := hook.Output()
	if err != nil {
		t.Fatalf("run installed hook %q: %v", commands[1], err)
	}
	var result struct {
		HookSpecificOutput struct {
			HookEventName     string
			AdditionalContext string
		}
	}
	if err := json.Unmarshal(body, &result); err != nil {
		t.Fatal(err)
	}
	context := result.HookSpecificOutput
	if context.HookEventName != "SessionStart" || !strings.Contains(context.AdditionalContext, "roca vector query") {
		t.Fatalf("SessionStart did not teach semantic search: %s", body)
	}
	for _, skill := range []string{"roca", "roca-operations", "roca-semantica", "roca-vector"} {
		path := filepath.Join(root, "skills", skill, "SKILL.md")
		if body := read(path); !strings.Contains(body, "\nname: "+skill+"\n") {
			t.Errorf("%s has no frontmatter name %q", path, skill)
		}
	}
	if _, err := os.Stat(filepath.Join(root, "mcp_config.json")); !os.IsNotExist(err) ||
		strings.Contains(settings, `"mcpServers"`) {
		t.Fatalf("Antigravity received MCP configuration: %v", err)
	}

	if result := world.runAt(home, binary, "hooks", "uninstall", "antigravity"); result.code != 0 {
		t.Fatalf("uninstall: %+v", result)
	}
	var before, after any
	if err := json.Unmarshal([]byte(original), &before); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal([]byte(read(settingsPath)), &after); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(before, after) {
		t.Fatalf("operator's settings changed from %v to %v", before, after)
	}
}
