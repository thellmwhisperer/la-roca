// Package agentcfg declares La Roca in an agent runtime's own configuration
// file, and withdraws it again leaving every other byte where it was.
//
// This package preserves operator-owned configuration:
// **the file belongs to the operator**. Roca owns exactly one entry inside it,
// and everything else — comments, ordering, blank lines, the JSONC the runtime
// tolerates, the neighbouring servers — has to come back untouched. That is why
// the edits here are surgical text-range edits over the bytes that are there
// and not a parse-and-reserialize round trip: reserializing is easy and it
// silently eats the operator's comments.
package agentcfg

import (
	"fmt"
	"maps"
	"os"
	"path/filepath"
	goruntime "runtime"
	"slices"
	"strings"

	"github.com/thellmwhisperer/la-roca/internal/securefile"
)

// The supported runtimes.
const (
	RuntimeCodex         = "codex"
	RuntimeClaude        = "claude"
	RuntimeClaudeDesktop = "claude-desktop"
	RuntimeOpencode      = "opencode"
	RuntimeHermes        = "hermes"
	RuntimePi            = "pi"
	RuntimeZcode         = "zcode"
)

// Skill seats whose user skill directory this product measured but whose MCP
// configuration surface it did not: they name skill destinations only and stay
// outside the runtime map `roca mcp install` edits.
const (
	RuntimeGrok   = "grok"
	RuntimeQwen   = "qwen"
	RuntimeCursor = "cursor"
)

// RuntimeAntigravity uses the roca binary through hooks and skills.
const RuntimeAntigravity = "antigravity"

// ServerName is the entry Roca owns.
const ServerName = "roca"

// The states a runtime's configuration can be in.
const (
	StateConfigured    = "configured"
	StateNotConfigured = "not-configured"
	StateMissing       = "missing"
	StateInvalid       = "invalid"
	StateUnreadable    = "unreadable"
)

// The config formats. One per shape, not one per runtime: JSON runtimes
// differ only in which key holds their server map.
const (
	kindTOML  = "toml"
	kindYAML  = "yaml"
	kindJSON  = "json"
	kindJSONC = "jsonc"
)

// runtime is everything that differs between the supported runtimes: where its
// config lives, what format it is in, which key holds its MCP servers, and the
// shape of the entry inside that map. The name is the map key; adding a
// runtime is a row.
type runtime struct {
	kind string
	// dirVar is the environment variable that moves the config directory, and
	// dir/file are where it lives under the home when nothing overrides it.
	dirVar string
	dir    []string
	file   string
	// pathVar names the whole file instead of its directory, which is how
	// OpenCode is configured.
	pathVar string
	// serversKey is the member holding the map of MCP servers.
	serversKey string
	// parents are JSON objects traversed before serversKey. ZCode keeps
	// servers under mcp.servers, not at the root.
	parents []string
	// entry renders the value Roca owns inside that map.
	entry func(executable string) fields
	// locate, when set, replaces dir/file resolution. Claude Desktop keeps its
	// config in the platform's application-support directory rather than under
	// a dotted folder in the home.
	locate func(home, goos string, env func(string) string) string
}

// fields is one entry as ordered key/value pairs. Ordered because a config file
// is read by people, and because a stable rendering is what makes installing
// twice write nothing the second time.
type fields []field

type field struct {
	key   string
	value any
}

// commandAndArgs is the entry a runtime takes when the binary and its
// arguments are two members of their own.
func commandAndArgs(executable string) fields {
	return fields{{"command", executable}, {"args", []string{"mcp", "serve"}}}
}

func claudeStdio(executable string) fields {
	return append(fields{{"type", "stdio"}}, commandAndArgs(executable)...)
}

var runtimes = map[string]runtime{
	RuntimeCodex: {
		kind: kindTOML, dirVar: "CODEX_HOME", dir: []string{".codex"},
		file: "config.toml", serversKey: "mcp_servers", entry: commandAndArgs,
	},
	RuntimeClaude: {
		kind: kindJSON, dirVar: "CLAUDE_CONFIG_DIR", file: ".claude.json",
		serversKey: "mcpServers", entry: claudeStdio,
	},
	RuntimeClaudeDesktop: {
		kind: kindJSON, serversKey: "mcpServers", entry: claudeStdio,
		locate: claudeDesktopConfigPath,
	},
	RuntimeOpencode: {
		kind: kindJSONC, dir: []string{".config", "opencode"}, file: "opencode.json",
		pathVar: "OPENCODE_CONFIG", serversKey: "mcp",
		entry: func(e string) fields {
			return fields{
				{"type", "local"}, {"command", []string{e, "mcp", "serve"}}, {"enabled", true},
			}
		},
	},
	RuntimeHermes: {
		kind: kindYAML, dirVar: "HERMES_HOME", dir: []string{".hermes"},
		file: "config.yaml", serversKey: "mcp_servers", entry: commandAndArgs,
	},
	RuntimePi: {
		kind: kindJSONC, dirVar: "PI_CODING_AGENT_DIR", dir: []string{".pi", "agent"},
		file: "mcp.json", serversKey: "mcpServers", entry: commandAndArgs,
	},
	RuntimeZcode: {
		kind: kindJSON, dirVar: "ZCODE_HOME", dir: []string{".zcode"},
		file: filepath.Join("cli", "config.json"), parents: []string{"mcp"},
		serversKey: "servers",
		entry: func(e string) fields {
			return append(fields{{"type", "stdio"}}, commandAndArgs(e)...)
		},
	},
}

// Runtimes are the supported runtimes, sorted, which is the order every message
// to the operator lists them in.
func Runtimes() []string {
	return slices.Sorted(maps.Keys(runtimes))
}

// Outcome is what one edit did. Changed false means the file already said what
// it had to say, which is the normal result of the second install.
type Outcome struct {
	Runtime string `json:"runtime"`
	Path    string `json:"path"`
	Changed bool   `json:"changed"`
	Backup  string `json:"backup,omitempty"`
	// OperatorEntry means Roca's key holds a value La Roca has no valid claim
	// on, so the edit left it alone.
	OperatorEntry bool `json:"operator_entry,omitempty"`
}

// Report is one runtime's state, read without touching the file.
type Report struct {
	Runtime string `json:"runtime"`
	Path    string `json:"path"`
	State   string `json:"state"`
	// Instance is the command line the entry launches, so an operator can see
	// at a glance which binary their agent is about to run.
	Instance string `json:"instance,omitempty"`
	Error    string `json:"error,omitempty"`
}

// ConfigPath resolves where one runtime keeps its configuration: the home
// first, then the environment, which wins.
func ConfigPath(name, home string, env func(string) string) (string, error) {
	return ConfigPathForOS(name, home, goruntime.GOOS, env)
}

// ConfigPathForOS is ConfigPath with an explicit platform so a Darwin, Windows
// or Linux layout is a table case on any host.
func ConfigPathForOS(name, home, goos string, env func(string) string) (string, error) {
	r, err := find(name)
	if err != nil {
		return "", err
	}
	if r.locate != nil {
		return r.locate(home, goos, env), nil
	}
	if r.pathVar != "" {
		if declared := env(r.pathVar); declared != "" {
			return Expand(declared, home), nil
		}
	}
	directory := filepath.Join(append([]string{home}, r.dir...)...)
	if r.dirVar != "" {
		if declared := env(r.dirVar); declared != "" {
			directory = Expand(declared, home)
		}
	}
	return filepath.Join(directory, r.file), nil
}

func claudeDesktopConfigPath(home, goos string, env func(string) string) string {
	const file = "claude_desktop_config.json"
	switch goos {
	case "darwin":
		return filepath.Join(home, "Library", "Application Support", "Claude", file)
	case "windows":
		root := env("APPDATA")
		if root == "" {
			root = filepath.Join(home, "AppData", "Roaming")
		}
		return filepath.Join(root, "Claude", file)
	default:
		root := env("XDG_CONFIG_HOME")
		if root == "" {
			root = filepath.Join(home, ".config")
		}
		return filepath.Join(root, "Claude", file)
	}
}

// Install declares the stdio server in one runtime's configuration.
func Install(name, path, executable string) (Outcome, error) {
	r, err := find(name)
	if err != nil {
		return Outcome{}, err
	}
	if strings.TrimSpace(executable) == "" {
		executable = "roca"
	}
	if len(r.parents) == 0 {
		return Edit(name, path, func(text string) (string, error) {
			return declare(r, text, executable)
		}, true)
	}
	return editOwned(r, name, path, true, func(text string, owned *ownedContainers) (string, error) {
		created := missingServerContainers(r, text)
		next, err := declare(r, text, executable)
		if err != nil {
			return "", err
		}
		value, _, err := entryValue(r, next)
		if owned.Claims == nil {
			owned.Claims = map[string]string{}
		}
		owned.MCP = mergeOwned(owned.MCP, created)
		owned.Claims[entryKey(r)] = ValueDigest(value)
		return next, err
	})
}

// Uninstall withdraws Roca's entry and leaves the rest of the file exactly as
// it was. A configuration that is not there is not created and a configuration
// with no Roca in it is not written to.
func Uninstall(name, path string) (Outcome, error) {
	r, err := find(name)
	if err != nil {
		return Outcome{}, err
	}
	if len(r.parents) == 0 {
		return Edit(name, path, func(text string) (string, error) {
			return withdraw(r, text)
		}, false)
	}
	return editOwned(r, name, path, false, func(text string, owned *ownedContainers) (string, error) {
		return jsonRemoveCreated(r, text, []string{ServerName}, owned.MCP)
	})
}

// editOwned runs one sidecar runtime edit under the ownership lock. transform
// runs only over an entry La Roca validly claims, or none at all; an entry
// there without a valid claim is the operator's and the file is left as it
// is. Install keeps the claims transform records; uninstall drops them all.
func editOwned(r runtime, name, path string, install bool,
	transform func(string, *ownedContainers) (string, error)) (Outcome, error) {
	release, err := LockOwned(path, install)
	if err != nil {
		return Outcome{Runtime: name, Path: path}, err
	}
	defer release()
	owned, err := loadOwned(path)
	if err != nil {
		return Outcome{Runtime: name, Path: path}, err
	}
	operator := false
	outcome, err := Edit(name, path, func(text string) (string, error) {
		value, present, err := entryValue(r, text)
		if err != nil {
			return "", err
		}
		if !owned.owns(r, entryKey(r), value, present) {
			// A stale claim is dropped, never refreshed, and takes the
			// containers it recorded with it.
			owned.MCP = nil
			delete(owned.Claims, entryKey(r))
			if operator = present; operator || !install {
				return text, nil
			}
		}
		return transform(text, &owned)
	}, install)
	if err != nil {
		return outcome, err
	}
	outcome.OperatorEntry = operator
	if !install {
		owned.MCP = nil
		delete(owned.Claims, entryKey(r))
	}
	return outcome, writeOwned(path, owned)
}

func entryKey(r runtime) string {
	return strings.Join(append(append([]string{}, r.parents...), r.serversKey, ServerName), ".")
}

// Status reads one runtime's configuration without modifying it.
func Status(name, path string) (Report, error) {
	r, err := find(name)
	if err != nil {
		return Report{}, err
	}
	report := Report{Runtime: name, Path: path, State: StateConfigured}
	text, err := os.ReadFile(path)
	switch {
	case os.IsNotExist(err):
		report.State = StateMissing
	case err != nil:
		report.State, report.Error = StateUnreadable, err.Error()
	default:
		instance, found, err := installed(r, string(text))
		switch {
		case err != nil:
			report.State, report.Error = StateInvalid, err.Error()
		case !found:
			report.State = StateNotConfigured
		default:
			report.Instance = instance
		}
	}
	return report, nil
}

// Edit is the spine of every edit: read the exact bytes, transform them, and
// write only when they really changed, having backed up the previous ones
// first. A transform that changes nothing writes nothing, which is what makes a
// second install cost an operator nothing.
//
// It is exported so every configuration integration can share the same safety
// guarantees. Two edit paths would create two sets of ways to lose a file.
func Edit(name, path string, transform func(string) (string, error),
	createMissing bool) (Outcome, error) {
	return edit(name, path, path, transform, nil, createMissing)
}

// EditLinked is Edit for a configuration an operator may keep as a symlink,
// say into a dotfiles repository: the regular file the link names is edited and
// the link stays a link. A link that names nothing, or no regular file, is
// refused like any other non-regular configuration. The recovery backup stays
// beside path, where uninstall looks for it.
func EditLinked(name, path string, transform func(string) (string, error),
	createMissing bool) (Outcome, error) {
	target, err := filepath.EvalSymlinks(path)
	if err != nil {
		target = path // missing, or a broken link the regular-file check refuses
	}
	return edit(name, path, target, transform, nil, createMissing)
}

// EditWithBackup applies a surgical edit while allowing the recovery copy to
// be transformed before it is written. Credential retirement uses that hook
// to make a deliberately non-byte-exact, secret-free backup.
func EditWithBackup(name, path string, transform, backupTransform func(string) (string, error),
	createMissing bool) (Outcome, error) {
	return edit(name, path, path, transform, backupTransform, createMissing)
}

// Rewrite transforms an existing file in place without creating a backup or
// returning a reportable Outcome. A missing file and an unchanged transform
// are both no-ops.
func Rewrite(path string, transform func(string) (string, error)) error {
	previous, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return fmt.Errorf("read %s: %w", path, err)
	}
	next, err := transform(string(previous))
	if err != nil {
		return fmt.Errorf("%s: %w", path, err)
	}
	if next == string(previous) {
		return nil
	}
	return securefile.Replace(path, []byte(next), previous)
}

// edit writes target, the file path names, and backs it up beside path.
func edit(name, path, target string, transform, backupTransform func(string) (string, error),
	createMissing bool) (Outcome, error) {
	outcome := Outcome{Runtime: name, Path: path}
	previous, original, err := readRegularOrMissing(target)
	if err != nil {
		return outcome, err
	}
	if original == nil && !createMissing {
		return outcome, nil
	}

	next, err := transform(string(previous))
	if err != nil {
		return outcome, fmt.Errorf("%s: %w", path, err)
	}
	if next == string(previous) {
		return outcome, nil
	}

	if original != nil {
		backupContent := previous
		if backupTransform != nil {
			content, err := backupTransform(string(previous))
			if err != nil {
				return outcome, fmt.Errorf("prepare recovery backup for %s: %w", path, err)
			}
			backupContent = []byte(content)
		}
		backup, err := securefile.BackUp(path, backupContent)
		if err != nil {
			return outcome, err
		}
		outcome.Backup = backup
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o700); err != nil {
		return outcome, fmt.Errorf("create the directory of %s: %w", target, err)
	}
	if original == nil {
		err = securefile.CreatePreservingParentMode(target, []byte(next), 0o600, 0o700)
	} else {
		err = securefile.ReplaceRegular(target, []byte(next), previous, original)
	}
	if err != nil {
		return outcome, err
	}
	outcome.Changed = true
	return outcome, nil
}

func readRegularOrMissing(path string) ([]byte, os.FileInfo, error) {
	info, err := os.Lstat(path)
	switch {
	case os.IsNotExist(err):
		return nil, nil, nil
	case err != nil:
		return nil, nil, fmt.Errorf("inspect %s: %w", path, err)
	case !info.Mode().IsRegular():
		return nil, nil, fmt.Errorf("refuse to edit non-regular configuration %s", path)
	}
	content, err := os.ReadFile(path)
	if err != nil {
		return nil, nil, fmt.Errorf("read %s: %w", path, err)
	}
	current, err := os.Lstat(path)
	if err != nil || !current.Mode().IsRegular() || !os.SameFile(info, current) {
		return nil, nil, fmt.Errorf(
			"%s changed while it was being read: close the runtime that owns it and try again",
			path)
	}
	return content, info, nil
}

func find(name string) (runtime, error) {
	if r, ok := runtimes[name]; ok {
		return r, nil
	}
	return runtime{}, fmt.Errorf(
		"I do not know the runtime %q. The supported ones are: %s",
		name, strings.Join(Runtimes(), ", "))
}

// Expand turns a leading ~ into home. Shared by every installer that resolves
// an operator-declared path against the same home.
func Expand(path, home string) string {
	if path == "~" || strings.HasPrefix(path, "~/") {
		return filepath.Join(home, strings.TrimPrefix(path, "~"))
	}
	return path
}
