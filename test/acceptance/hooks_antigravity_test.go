//go:build acceptance

package acceptance

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestAntigravityHooksTeachTheBinary(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	installed := filepath.Join(home, "agent's bin", filepath.Base(binary))
	if err := copyAcceptanceFile(binary, installed, 0o755); err != nil {
		t.Fatal(err)
	}
	world := &distributionWorld{home: home, installed: installed}
	config := filepath.Join(home, ".gemini", "config")
	hooks := filepath.Join(config, "hooks.json")
	const foreign = `"work-log" : { "SessionStart": [{"type":"command", "command":"work-log", "timeout":5}] }`
	before := "{\n  " + foreign + "\n}\n"
	operatorFiles := map[string]string{
		filepath.Join(config, "mcp_config.json"):                           `{"mcpServers":{"operator":{"command":"local-tool"}}}`,
		filepath.Join(config, "config.json"):                               `{"custom":true}`,
		filepath.Join(config, "skills", "operator", "SKILL.md"):            "---\nname: operator\ndescription: Operator skill\n---\n",
		filepath.Join(home, ".gemini", "antigravity-cli", "settings.json"): `{"historySize":20}`,
	}
	for path, body := range operatorFiles {
		if err := writeAcceptanceFixture(path, body); err != nil {
			t.Fatal(err)
		}
	}
	if err := writeAcceptanceFixture(hooks, before); err != nil {
		t.Fatal(err)
	}
	if help := world.run("hooks", "install", "--help"); help.code != 0 ||
		!strings.Contains(help.stdout, "Supported runtimes: antigravity,") {
		t.Fatalf("hooks install help: %+v", help)
	}
	var firstInstall string
	var hookCommand string
	for range 2 {
		if run := world.run("hooks", "install", "antigravity"); run.code != 0 {
			t.Fatalf("hooks install antigravity: %+v", run)
		}
		body, err := os.ReadFile(hooks)
		if err != nil {
			t.Fatal(err)
		}
		var document map[string]struct {
			SessionStart []struct {
				Type    string `json:"type"`
				Command string `json:"command"`
				Timeout int    `json:"timeout"`
			} `json:"SessionStart"`
		}
		if err := json.Unmarshal(body, &document); err != nil {
			t.Fatal(err)
		}
		entries := document["roca"].SessionStart
		if len(document) != 2 || !strings.Contains(string(body), foreign) || len(entries) != 1 ||
			entries[0].Type != "command" || entries[0].Timeout != 30 {
			t.Fatalf("hooks.json after install:\n%s", body)
		}
		if firstInstall != "" && firstInstall != string(body) {
			t.Fatalf("reinstall changed hooks.json:\n%s", body)
		}
		firstInstall, hookCommand = string(body), entries[0].Command
	}
	skillNames := []string{"roca", "roca-operations", "roca-vector", "roca-semantica"}
	for _, name := range skillNames {
		body, err := os.ReadFile(filepath.Join(config, "skills", name, "SKILL.md"))
		if err != nil {
			t.Fatal(err)
		}
		frontmatter, _, found := strings.Cut(strings.TrimPrefix(string(body), "---\n"), "\n---\n")
		if !strings.HasPrefix(string(body), "---\n") || !found ||
			!strings.Contains(frontmatter, "\nname: "+name+"\n") || !strings.Contains(frontmatter, "\ndescription: ") {
			t.Fatalf("%s has invalid skill front matter: %q", name, frontmatter)
		}
	}
	for path, want := range operatorFiles {
		if body, err := os.ReadFile(path); err != nil || string(body) != want {
			t.Errorf("operator file changed at %s: %q (%v)", path, body, err)
		}
	}
	if _, err := os.Stat(filepath.Join(home, ".gemini", "antigravity-cli", "skills")); !os.IsNotExist(err) {
		t.Errorf("skills appeared under the CLI settings directory: %v", err)
	}
	t.Run("SessionStart output", func(t *testing.T) {
		cmd := exec.Command("sh", "-c", hookCommand)
		cmd.Dir = config
		cmd.Env = distributionEnvironment(home, installed)
		body, err := cmd.Output()
		if err != nil {
			t.Fatalf("run installed SessionStart: %v, stdout %s", err, body)
		}
		var envelope map[string][]map[string]map[string]string
		err = json.Unmarshal(body, &envelope)
		steps := envelope["injectSteps"]
		if err != nil || len(envelope) != 1 || len(steps) != 1 ||
			!strings.Contains(steps[0]["systemMessage"]["systemMessage"], "`roca vector query ") {
			t.Fatalf("SessionStart output: %s (%v)", body, err)
		}
	})
	if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code != 0 {
		t.Fatalf("hooks uninstall antigravity: %+v", run)
	}
	if body, err := os.ReadFile(hooks); err != nil || string(body) != before {
		t.Fatalf("hooks.json after withdrawal: %s (%v)", body, err)
	}
	for _, name := range skillNames {
		path := filepath.Join(config, "skills", name)
		if _, err := os.Lstat(path); !os.IsNotExist(err) {
			t.Errorf("skill folder %s after withdrawal: want absent, stat error %v", path, err)
		}
	}
	operatorSkill := filepath.Join(config, "skills", "operator", "SKILL.md")
	if body, err := os.ReadFile(operatorSkill); err != nil || string(body) != operatorFiles[operatorSkill] {
		t.Errorf("operator skill after withdrawal: %q (%v)", body, err)
	}
	// A later uninstall must leave a replacement skill at a withdrawn path alone.
	replacement := filepath.Join(config, "skills", "roca", "SKILL.md")
	const replacementBody = "---\nname: roca\ndescription: Local skill\n---\n"
	if err := writeAcceptanceFixture(replacement, replacementBody); err != nil {
		t.Fatal(err)
	}
	if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code != 0 {
		t.Fatalf("repeat hooks uninstall antigravity: %+v", run)
	}
	if body, err := os.ReadFile(replacement); err != nil || string(body) != replacementBody {
		t.Errorf("replacement skill after repeated withdrawal: %q (%v)", body, err)
	}
}

func TestAntigravityHooksRetrySkillWithdrawal(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	world := &distributionWorld{home: home, installed: binary}
	if run := world.run("hooks", "install", "antigravity", "--read-only"); run.code != 0 {
		t.Fatalf("hooks install antigravity: %+v", run)
	}

	registry := filepath.Join(home, ".roca", "artifacts.json")
	registryBody, err := os.ReadFile(registry)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(registry, []byte("{"), 0o600); err != nil {
		t.Fatal(err)
	}
	if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code == 0 ||
		!strings.Contains(run.stderr, "read artifact registry") {
		t.Fatalf("uninstall with unreadable registry: %+v", run)
	}
	if err := os.WriteFile(registry, registryBody, 0o600); err != nil {
		t.Fatal(err)
	}

	path := filepath.Join(home, ".gemini", "config", "skills", "roca", "SKILL.md")
	saved := filepath.Join(home, "saved-skill.md")
	if err := os.Rename(path, saved); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(path, 0o700); err != nil {
		t.Fatal(err)
	}
	if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code == 0 ||
		!strings.Contains(run.stderr, "read "+path) {
		t.Fatalf("uninstall with an unreadable skill: %+v", run)
	}
	sibling := filepath.Join(filepath.Dir(filepath.Dir(path)), "roca-semantica")
	if _, err := os.Lstat(sibling); !os.IsNotExist(err) {
		t.Fatalf("sibling skill after partial withdrawal: want absent, stat error %v", err)
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(saved, path); err != nil {
		t.Fatal(err)
	}
	if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code != 0 {
		t.Fatalf("retry hooks uninstall antigravity: %+v", run)
	}
	if _, err := os.Lstat(filepath.Dir(path)); !os.IsNotExist(err) {
		t.Errorf("skill folder after retry: want absent, stat error %v", err)
	}
}

func TestAntigravityHooksNeedAHomeAndReadableCatalogConfig(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	world := &distributionWorld{home: home, installed: binary}
	withoutHome := []string{"HOME=", "USERPROFILE=", "ROCA_DB_PATH=" + filepath.Join(home, "roca.db")}
	if run := world.runAtInput(home, binary, "", withoutHome,
		"hooks", "install", "antigravity", "--read-only"); run.code == 0 ||
		!strings.Contains(run.stderr, "I do not know where your HOME is") {
		t.Fatalf("install without a home: %+v", run)
	}
	if err := writeAcceptanceFixture(filepath.Join(home, ".roca", "config.toml"), "[invalid\n"); err != nil {
		t.Fatal(err)
	}
	if run := world.run("hooks", "install", "antigravity", "--read-only"); run.code == 0 ||
		!strings.Contains(run.stderr, "config.toml") {
		t.Fatalf("install with malformed La Roca config: %+v", run)
	}
	if _, err := os.Stat(filepath.Join(home, ".gemini")); !os.IsNotExist(err) {
		t.Fatalf("install with malformed La Roca config wrote Antigravity config: %v", err)
	}
}

func TestAntigravityHooksPreserveUnreadableConfig(t *testing.T) {
	binary, err := rocaBinary()
	if err != nil {
		t.Fatal(err)
	}
	for _, before := range []string{`{`, `{"roca":false}`, `{"roca":{"SessionStart":false}}`} {
		home := t.TempDir()
		hooks := filepath.Join(home, ".gemini", "config", "hooks.json")
		if err := writeAcceptanceFixture(hooks, before); err != nil {
			t.Fatal(err)
		}
		world := &distributionWorld{home: home, installed: binary}
		if run := world.run("hooks", "install", "antigravity", "--read-only"); run.code == 0 {
			t.Fatalf("hook install accepted %q", before)
		}
		if run := world.run("hooks", "uninstall", "antigravity", "--read-only"); run.code != 0 ||
			!strings.Contains(run.stderr, "roca.SessionStart") {
			t.Fatalf("hook uninstall with %q: %+v", before, run)
		}
		if body, err := os.ReadFile(hooks); err != nil || string(body) != before {
			t.Fatalf("unreadable hooks.json changed: %q (%v), want %q", body, err, before)
		}
		if _, err := os.Stat(filepath.Join(filepath.Dir(hooks), "skills")); !os.IsNotExist(err) {
			t.Fatalf("hook install for unreadable config wrote skills: %v", err)
		}
	}
}
