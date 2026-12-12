package cli

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/thellmwhisperer/la-roca/internal/artifact"
	"github.com/thellmwhisperer/la-roca/internal/distribution/agentcfg"
	"github.com/thellmwhisperer/la-roca/internal/distribution/release"
	"github.com/thellmwhisperer/la-roca/internal/distribution/skill"
)

func TestUpdateRefusesAnInsecureOrMalformedMirror(t *testing.T) {
	env := &cliEnv{}
	t.Setenv("HOME", t.TempDir())
	for _, api := range []string{"http://mirror.example", "https://mirror.example?repo=other", "https://mirror.example/api/../other"} {
		if _, err := env.releaseSource("owner/repo", api); err == nil {
			t.Errorf("API %q was accepted", api)
		}
	}
	for _, repo := range []string{"not-a-repo", "owner/%2Frepo"} {
		if _, err := env.releaseSource(repo, "https://mirror.example/api/v3"); err == nil || !strings.Contains(err.Error(), "owner/name") {
			t.Fatalf("malformed repository %q refusal = %v", repo, err)
		}
	}
}

func TestUpdateAcceptsATrustedHTTPSMirrorShape(t *testing.T) {
	env := &cliEnv{}
	t.Setenv("HOME", t.TempDir())
	source, err := env.releaseSource("owner/repo", "https://mirror.example/api/v3")
	if err != nil {
		t.Fatal(err)
	}
	if source.API != "https://mirror.example/api/v3" {
		t.Fatalf("API = %q", source.API)
	}
	if _, err := env.releaseSource("owner/repo", "https://mirror.example"); err != nil {
		t.Fatalf("root mirror URL was refused: %v", err)
	}
}

func TestReleaseRedirectBoundFollowsItsDefaultOffFeature(t *testing.T) {
	for _, testCase := range []struct {
		name, config string
		want         bool
	}{
		{name: "missing config"},
		{name: "enabled", config: "[features]\nrelease_redirects = true\n", want: true},
	} {
		t.Run(testCase.name, func(t *testing.T) {
			home := t.TempDir()
			t.Setenv("HOME", home)
			if testCase.config != "" {
				writeFile(t, filepath.Join(home, ".roca", "config.toml"), testCase.config)
			}
			source, err := (&cliEnv{}).releaseSource("owner/repo", "")
			if err != nil {
				t.Fatal(err)
			}
			if source.ReleaseRedirects != testCase.want {
				t.Fatalf("ReleaseRedirects = %v, want %v", source.ReleaseRedirects, testCase.want)
			}
		})
	}
}

// An operator who installed this product and types `roca update` has already
// said which repository they trust: the one the binary they are running came
// from. Making them repeat it in a flag is redundant. Precedence is the flag,
// then the
// environment, then the configuration, and only then the channel this product
// publishes from.
func TestUpdateFallsBackToTheRepositoryThisProductPublishesFrom(t *testing.T) {
	env := &cliEnv{}
	t.Setenv("HOME", t.TempDir())
	t.Setenv(release.EnvRepo, "")

	source, err := env.releaseSource("", "")
	if err != nil {
		t.Fatal(err)
	}
	if source.Repo != release.DefaultRepo {
		t.Errorf("repo = %q, want the default %q", source.Repo, release.DefaultRepo)
	}
}

// What an operator names still wins over it, or pinning an update to a fork or
// to a mirror stops working the day a default appears.
func TestAnOperatorsOwnRepositoryStillWins(t *testing.T) {
	env := &cliEnv{}
	t.Setenv("HOME", t.TempDir())
	t.Setenv(release.EnvRepo, "from/the-environment")

	flagged, err := env.releaseSource("from/the-flag", "")
	if err != nil {
		t.Fatal(err)
	}
	if flagged.Repo != "from/the-flag" {
		t.Errorf("repo = %q, want the flag's", flagged.Repo)
	}

	fromEnv, err := env.releaseSource("", "")
	if err != nil {
		t.Fatal(err)
	}
	if fromEnv.Repo != "from/the-environment" {
		t.Errorf("repo = %q, want the environment's", fromEnv.Repo)
	}
}

// `roca update` replaces the running executable. A build that is not a published
// release tag is somebody's working copy: `git describe` gives `v0.1.0-5-gabc`,
// `v0.1.0-dirty` or a bare commit, and none of those equals the tag it would be
// compared against, so the updater treated every one of them as out of date and
// overwrote the operator's own build with a release.
//
// A clean release tag keeps updating exactly as before.
func TestUpdateRefusesToReplaceABuildThatIsNotAReleaseTag(t *testing.T) {
	for _, want := range []struct {
		version  string
		replaces bool
	}{
		{version: "v0.1.0", replaces: true},
		{version: "0.1.0", replaces: true},
		{version: "v0.1.0-5-gabc1234", replaces: false},
		{version: "v0.1.0-dirty", replaces: false},
		{version: "abc1234", replaces: false},
		{version: "dev", replaces: false},
		{version: "", replaces: false},
	} {
		if got := isReleaseBuild(want.version); got != want.replaces {
			t.Errorf("isReleaseBuild(%q) = %v, want %v", want.version, got, want.replaces)
		}
	}
}

// The refusal names what the operator can do instead, and it is not an update
// that silently did nothing.
func TestTheRefusalToSelfReplaceSaysWhatToDoInstead(t *testing.T) {
	var out strings.Builder
	env := &cliEnv{out: &out, errOut: &out, build: Build{Version: "v0.1.0-dirty"}}

	err := env.refuseSelfReplacement("v0.2.0")

	if err == nil {
		t.Fatal("a development build was allowed to replace itself")
	}
	for _, want := range []string{"v0.1.0-dirty", "v0.2.0", "install.sh"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("the refusal does not mention %q: %v", want, err)
		}
	}
}

func TestCapabilityCountRequiresThePendingField(t *testing.T) {
	if _, err := decodeCapabilityCount([]byte(`{}`)); err == nil ||
		!strings.Contains(err.Error(), "missing pending") {
		t.Fatalf("missing pending field error = %v", err)
	}
	if count, err := decodeCapabilityCount([]byte(`{"pending":2}`)); err != nil || count != 2 {
		t.Fatalf("count = %d, err %v", count, err)
	}
}

func TestCapabilityCountUsesTheSelectedDatabase(t *testing.T) {
	command := capabilityCountCommand(context.Background(), "/installed/roca", "/custom/roca.db")
	want := "/installed/roca _capabilities --json --db-path /custom/roca.db"
	if got := strings.Join(command.Args, " "); got != want {
		t.Fatalf("capability count command = %q, want %q", got, want)
	}
}

func TestArtifactRefreshHonoursTheDefaultOffGateAndSystemDivergence(t *testing.T) {
	tests := []struct {
		name, config, current string
		force                 bool
		wantChanged, diverged bool
		// wantSummary is the line update prints about this refresh. A gate that is
		// off has to say so and still count what is outdated, or an operator who
		// left it off is told nothing about the installs it did not touch.
		wantSummary string
	}{
		{name: "flag off", current: "shipped-v1\n",
			wantSummary: "agent artifacts: automatic refresh is off (features.artifact_refresh); 1 outdated"},
		{name: "flag on", config: "[features]\nartifact_refresh = true\n", current: "shipped-v1\n", wantChanged: true,
			wantSummary: "agent artifacts: 1 refreshed; 0 outdated"},
		{name: "stale registry", config: "[features]\nartifact_refresh = true\n", current: skill.Content(),
			wantSummary: "agent artifacts: 0 refreshed; 0 outdated"},
		{name: "edited system", config: "[features]\nartifact_refresh = true\n", current: "operator edit\n", diverged: true,
			wantSummary: "agent artifacts: 0 refreshed; 1 outdated"},
		{name: "forced edit", config: "[features]\nartifact_refresh = true\n", current: "operator edit\n", force: true, wantChanged: true,
			wantSummary: "agent artifacts: 1 refreshed; 0 outdated"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			home := skillTestHome(t)
			path := filepath.Join(home, ".codex", "skills", "roca", "SKILL.md")
			previous := artifact.Zoned(test.current, "operator bytes\n")
			if test.current == skill.Content() {
				// The final newline is optional. A current file should keep its exact bytes.
				previous = strings.TrimSuffix(previous, "\n")
			}
			writeFile(t, path, previous)
			registryPath := filepath.Join(home, ".roca", "artifacts.json")
			if err := artifact.SaveRegistry(registryPath, artifact.Registry{Entries: []artifact.Entry{{
				Kind: "skill", Runtime: "codex", Path: path, InstalledVersion: "v1.0.0",
				SystemSHA256: artifact.Checksum("shipped-v1\n"),
			}}}); err != nil {
				t.Fatal(err)
			}
			if test.config != "" {
				writeFile(t, filepath.Join(home, ".roca", "config.toml"), test.config)
			}
			env := &cliEnv{build: Build{Version: "v2.0.0"}}
			report, err := env.refreshManagedArtifacts(filepath.Join(home, "bin", "roca"), test.force)
			if err != nil {
				t.Fatal(err)
			}
			body, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			zones, err := artifact.Parse(string(body))
			if err != nil {
				t.Fatal(err)
			}
			wantCurrent := test.wantChanged || test.current == skill.Content()
			if got := zones.System == skill.Content(); got != wantCurrent {
				t.Fatalf("system current = %v, want %v; system=%q", got, wantCurrent, zones.System)
			}
			if !test.wantChanged && string(body) != previous {
				t.Fatal("refresh rewrote the file")
			}
			if zones.User != "operator bytes\n" {
				t.Fatalf("user zone changed: %q", zones.User)
			}
			if got := len(report.Diverged) == 1; got != test.diverged {
				t.Fatalf("report = %+v", report)
			}
			summary, warnings := refreshOutput(report)
			if !strings.Contains(summary, test.wantSummary) {
				t.Fatalf("update told the operator %q, want %q", summary, test.wantSummary)
			}
			if test.diverged && !strings.Contains(warnings, "has edits in its SYSTEM zone") ||
				!test.diverged && warnings != "" {
				t.Fatalf("unexpected update warnings: %q", warnings)
			}
			registry, err := artifact.LoadRegistry(registryPath)
			if err != nil {
				t.Fatal(err)
			}
			entry, _ := registry.Find("skill", "codex", path)
			if entry.AvailableVersion != "v2.0.0" {
				t.Fatalf("outdated version was not recorded: %+v", entry)
			}
			if wantCurrent && (entry.InstalledVersion != "v2.0.0" || entry.SystemSHA256 != artifact.Checksum(skill.Content())) {
				t.Fatalf("current artifact was not recorded: %+v", entry)
			}
			if !wantCurrent && entry.InstalledVersion != "v1.0.0" {
				t.Fatalf("unrefreshed install version changed: %+v", entry)
			}
		})
	}
}

func TestLegacyAdoptionRequiresProofOfSkillOwnership(t *testing.T) {
	home := skillTestHome(t)
	foreignOperations := filepath.Join(home, ".codex", "skills", skill.OperationsName, "SKILL.md")
	foreignVector := filepath.Join(home, ".codex", "skills", skill.VectorName, "SKILL.md")
	legacyRoca := filepath.Join(home, ".codex", "skills", skill.SkillName, "SKILL.md")
	zonedOperations := filepath.Join(home, ".claude", "skills", skill.OperationsName, "SKILL.md")
	// ZCode is opt-in and arrived after the zones: its frontmatter name alone
	// is not proof, only the ownership marker is.
	namedZcode := filepath.Join(home, ".zcode", "skills", skill.SkillName, "SKILL.md")
	zonedZcode := filepath.Join(home, ".zcode", "skills", skill.OperationsName, "SKILL.md")
	writeFile(t, foreignOperations, "---\nname: roca-operations\n---\nforeign\n")
	writeFile(t, foreignVector, "---\nname: roca-vector\n---\nforeign\n")
	writeFile(t, legacyRoca, skill.LegacySignature()+"---\nlegacy\n")
	writeFile(t, zonedOperations, artifact.Zoned(skill.OperationsContent(), ""))
	writeFile(t, namedZcode, skill.LegacySignature()+"---\noperator skill\n")
	writeFile(t, zonedZcode, artifact.Zoned(skill.OperationsContent(), ""))

	env := &cliEnv{build: Build{Version: "v2.0.0"}}
	if _, err := env.refreshManagedArtifacts(filepath.Join(home, "bin", "roca"), false); err != nil {
		t.Fatal(err)
	}
	registry, err := artifact.LoadRegistry(filepath.Join(home, ".roca", "artifacts.json"))
	if err != nil {
		t.Fatal(err)
	}
	for _, foreign := range []struct {
		runtime, path string
	}{
		{"codex", foreignOperations},
		{"codex", foreignVector},
		{"zcode", namedZcode},
	} {
		if _, found := registry.Find(artifactKindSkill, foreign.runtime, foreign.path); found {
			t.Errorf("unproven skill was registered: %s", foreign.path)
		}
	}
	for _, owned := range []struct {
		runtime, path string
	}{
		{"codex", legacyRoca},
		{"claude", zonedOperations},
		{"zcode", zonedZcode},
	} {
		if _, found := registry.Find(artifactKindSkill, owned.runtime, owned.path); !found {
			t.Errorf("proven skill was not registered: %s", owned.path)
		}
	}
}

// The update report is what the operator is told, so it has to distinguish the
// three states a refresh can refuse in: an edited SYSTEM zone, a file that is
// no longer there, and one nothing can read. The unreadable one in particular
// must not hide whether the other registered artifacts are current.
func TestArtifactRefreshReportsDeletedAndUnreadableApartFromEdits(t *testing.T) {
	home := skillTestHome(t)
	deleted := filepath.Join(home, ".codex", "skills", "roca", "SKILL.md")
	unreadable := filepath.Join(home, ".hermes", "skills", "roca", "SKILL.md")
	current := filepath.Join(home, ".claude", "skills", "roca", "SKILL.md")
	writeFile(t, unreadable, artifact.Zoned(skill.Content(), "")+"appended after the last marker\n")
	writeFile(t, current, artifact.Zoned(skill.Content(), ""))
	registryPath := filepath.Join(home, ".roca", "artifacts.json")
	entryOf := func(runtime, path, checksum string) artifact.Entry {
		return artifact.Entry{Kind: "skill", Runtime: runtime, Path: path, SystemSHA256: checksum}
	}
	shipped := artifact.Checksum(skill.Content())
	report := enabledRefresh(t, home,
		entryOf("codex", deleted, shipped),
		entryOf("hermes", unreadable, shipped),
		entryOf("claude", current, shipped),
	)
	if len(report.Diverged) != 1 || report.Diverged[0].Path != deleted || !report.Diverged[0].Missing {
		t.Fatalf("a deleted artifact was not reported as deleted: %+v", report.Diverged)
	}
	if len(report.Failed) != 1 || report.Failed[0].Path != unreadable || !report.Failed[0].Repairable {
		t.Fatalf("failed artifacts = %+v", report.Failed)
	}
	registry, err := artifact.LoadRegistry(registryPath)
	if err != nil {
		t.Fatal(err)
	}
	if entry, _ := registry.Find("skill", "claude", current); entry.InstalledVersion != "v2.0.0" {
		t.Fatalf("a readable artifact was left unchecked behind the broken one: %+v", entry)
	}

	_, warnings := refreshOutput(report)
	if !strings.Contains(warnings, deleted+" was removed after La Roca registered it") {
		t.Fatalf("update called a deleted artifact an edit: %q", warnings)
	}
	if !strings.Contains(warnings, unreadable) || !strings.Contains(warnings, forceArtifactRefresh) {
		t.Fatalf("the unreadable artifact was not named with its remedy: %q", warnings)
	}

	t.Run("forgotten prompt and Claude hook", func(t *testing.T) {
		home := skillTestHome(t)
		executable := filepath.Join(home, "bin", "roca")
		prompt := filepath.Join(home, "deleted-worktree", "prompt.md")
		settings := filepath.Join(home, ".claude", "settings.json")
		edited := filepath.Join(home, ".codex", "skills", "roca", "SKILL.md")
		deletedSkill := filepath.Join(home, ".claude", "skills", "roca", "SKILL.md")
		const remainingSettings = `{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"other-tool"}]}]}}` + "\n"
		const editedSystem = "operator edit\n"
		writeFile(t, settings, remainingSettings)
		writeFile(t, edited, artifact.Zoned(editedSystem, ""))
		hookSystem, err := canonicalClaudeHookSystem(executable)
		if err != nil {
			t.Fatal(err)
		}
		report := enabledRefresh(t, home,
			artifact.Entry{Kind: artifactKindPrompt, Path: prompt, SystemSHA256: shipped},
			artifact.Entry{Kind: artifactKindHook, Runtime: "claude", Path: settings,
				SystemSHA256: artifact.Checksum(hookSystem)},
			entryOf("codex", edited, shipped),
			entryOf("claude", deletedSkill, shipped),
		)
		proposals, warnings := refreshOutput(report)
		for _, path := range []string{prompt, settings, deletedSkill} {
			if strings.Count(warnings, path) != 1 ||
				!strings.Contains(warnings, path+" was removed after La Roca registered it and is no longer tracked") {
				t.Errorf("first refresh did not say it forgot %s once: %q", path, warnings)
			}
		}
		wantEditWarning := divergedArtifactWarning(edited, forceArtifactRefresh, false, false)
		if !strings.Contains(warnings, wantEditWarning) || strings.Count(warnings, forceArtifactRefresh) != 1 {
			t.Errorf("only the edited SYSTEM zone should suggest force: %q", warnings)
		}
		registry, err := artifact.LoadRegistry(filepath.Join(home, ".roca", "artifacts.json"))
		if err != nil {
			t.Fatal(err)
		}
		if _, found := registry.Find(artifactKindPrompt, "", prompt); found {
			t.Errorf("registry still tracks the deleted prompt: %+v", registry.Entries)
		}
		if entry, _ := registry.Find(artifactKindSkill, "codex", edited); entry.Withdrawn {
			t.Errorf("the edited skill was marked withdrawn: %+v", entry)
		}
		env := &cliEnv{build: Build{Version: "v2.0.0"}}
		second, err := env.refreshManagedArtifacts(executable, false)
		if err != nil {
			t.Fatal(err)
		}
		secondProposals, warnings := refreshOutput(second)
		if strings.Contains(warnings, prompt) || strings.Contains(warnings, settings) ||
			strings.Contains(warnings, deletedSkill) || !strings.Contains(warnings, wantEditWarning) {
			t.Errorf("second refresh should warn only about the edited skill: %q", warnings)
		}
		for _, offer := range []string{"roca hooks install claude", "roca skill install claude"} {
			if strings.Contains(proposals+secondProposals, offer) {
				t.Errorf("a refresh offered to reinstall what the operator removed (%s): %q %q",
					offer, proposals, secondProposals)
			}
		}
		if _, err := os.Stat(prompt); !os.IsNotExist(err) {
			t.Errorf("deleted prompt was restored: %v", err)
		}
		if got := string(mustRead(t, settings)); got != remainingSettings {
			t.Errorf("Claude settings changed after the hook was removed: %s", got)
		}
		if _, err := os.Stat(deletedSkill); !os.IsNotExist(err) {
			t.Errorf("deleted skill was restored: %v", err)
		}
	})
}

// enabledRefresh registers the given artifacts in a home, turns automatic
// refresh on, and runs one refresh of that home against a v2.0.0 build.
func enabledRefresh(t *testing.T, home string, entries ...artifact.Entry) artifactRefreshReport {
	t.Helper()
	registryPath := filepath.Join(home, ".roca", "artifacts.json")
	if err := artifact.SaveRegistry(registryPath, artifact.Registry{Entries: entries}); err != nil {
		t.Fatal(err)
	}
	writeFile(t, filepath.Join(home, ".roca", "config.toml"), "[features]\nartifact_refresh = true\n")
	env := &cliEnv{build: Build{Version: "v2.0.0"}}
	report, err := env.refreshManagedArtifacts(filepath.Join(home, "bin", "roca"), false)
	if err != nil {
		t.Fatalf("the refresh aborted instead of reporting: %v", err)
	}
	return report
}

// refreshOutput is what one refresh tells the operator: the summary line update
// prints, and the warnings it sends to stderr.
func refreshOutput(report artifactRefreshReport) (string, string) {
	var out, warnings strings.Builder
	(&cliEnv{out: &out, errOut: &warnings}).renderArtifactRefresh(report)
	return out.String(), warnings.String()
}

// Force repairs exactly one failure class. Offering it for a permission or a
// concurrent-edit refusal is either useless or the clobber that refusal exists
// to prevent, so a failure that force cannot fix carries its own reason alone.
func TestARefreshFailureForceCannotFixIsNotAnsweredWithForce(t *testing.T) {
	home := skillTestHome(t)
	path := filepath.Join(home, ".codex", "skills", "roca", "SKILL.md")
	writeFile(t, path, artifact.Zoned("shipped-v1\n", ""))
	if err := os.Chmod(filepath.Dir(path), 0o500); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.Chmod(filepath.Dir(path), 0o700) })

	report := enabledRefresh(t, home, artifact.Entry{
		Kind: "skill", Runtime: "codex", Path: path,
		SystemSHA256: artifact.Checksum("shipped-v1\n"),
	})
	if len(report.Failed) != 1 || report.Failed[0].Repairable {
		t.Fatalf("a write failure was offered the force remedy: %+v", report.Failed)
	}
	_, warnings := refreshOutput(report)
	if strings.Contains(warnings, forceArtifactRefresh) {
		t.Fatalf("force was offered for a failure it cannot fix: %q", warnings)
	}
	if !strings.Contains(warnings, path) {
		t.Fatalf("the failure does not name the artifact: %q", warnings)
	}
}

func TestBundledPluginFailureRestoresThePreviousUpdatedBinary(t *testing.T) {
	directory := t.TempDir()
	current := filepath.Join(directory, "roca")
	previous := []byte("#!/bin/sh\necho 'roca v1.0.0'\n")
	if err := os.WriteFile(current, previous, 0o755); err != nil {
		t.Fatal(err)
	}
	next := []byte(`#!/bin/sh
case "$1" in
  --version) echo 'roca v2.0.0'; exit 0 ;;
  _install-bundled-plugins) echo 'synthetic plugin placement failure' >&2; exit 1 ;;
esac
exit 1
`)

	err := release.Swap(current, next,
		releaseReadiness(t.Context(), current, "v2.0.0"))
	if err == nil || !strings.Contains(err.Error(), "bundled plugins") {
		t.Fatalf("plugin placement failure = %v", err)
	}
	got, readErr := os.ReadFile(current)
	if readErr != nil {
		t.Fatal(readErr)
	}
	if string(got) != string(previous) {
		t.Fatalf("failed update left the new binary active:\n%s", got)
	}
}

func TestBundledPluginRefreshUsesTheCoreInstallationDirectory(t *testing.T) {
	directory := t.TempDir()
	current := filepath.Join(directory, "roca")
	if err := os.WriteFile(current, []byte("#!/bin/sh\necho 'roca v1.0.0'\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	capture := filepath.Join(t.TempDir(), "prefix")
	t.Setenv("ROCA_PREFIX_CAPTURE", capture)
	next := []byte(`#!/bin/sh
case "$1" in
  --version) echo 'roca v2.0.0'; exit 0 ;;
  _install-bundled-plugins) printf '%s' "$ROCA_PREFIX" > "$ROCA_PREFIX_CAPTURE"; exit 0 ;;
esac
exit 1
`)
	if err := release.Swap(current, next,
		releaseReadiness(t.Context(), current, "v2.0.0")); err != nil {
		t.Fatal(err)
	}
	got, err := os.ReadFile(capture)
	if err != nil {
		t.Fatal(err)
	}
	if string(got) != directory {
		t.Fatalf("bundled plugin prefix = %q, want %q", got, directory)
	}
}

func TestRefreshLeavesScriptSessionHooksUntouched(t *testing.T) {
	home := skillTestHome(t)
	path := filepath.Join(home, ".pi", "agent", "extensions", "roca-session.ts")
	body := "export default function (pi) {}\n"
	writeFile(t, path, body)
	report := enabledRefresh(t, home, artifact.Entry{
		Kind: artifactKindHook, Runtime: agentcfg.RuntimePi, Path: path,
		InstalledVersion: "v1.0.0", SystemSHA256: artifact.Checksum(body),
	})
	if len(report.Failed) != 0 || report.Outdated != 0 {
		t.Fatalf("a script hook was treated as Claude settings: %+v", report)
	}
	if got := string(mustRead(t, path)); got != body {
		t.Fatalf("refresh rewrote the script: %s", got)
	}
}
