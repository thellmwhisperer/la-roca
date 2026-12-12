package cli

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/spf13/cobra"
	"github.com/thellmwhisperer/la-roca/internal/artifact"
	"github.com/thellmwhisperer/la-roca/internal/distribution/agentcfg"
	"github.com/thellmwhisperer/la-roca/internal/distribution/cli/hooks"
	"github.com/thellmwhisperer/la-roca/internal/distribution/rocaops"
	"github.com/thellmwhisperer/la-roca/internal/distribution/skill"
	"github.com/thellmwhisperer/la-roca/internal/provider/config"
	"github.com/thellmwhisperer/la-roca/internal/provider/plugin"
	"github.com/thellmwhisperer/la-roca/internal/provider/service"
)

var rocaStoreInvocation = regexp.MustCompile(
	`(?:^|(?:&&|\|\||;|\n|\|)[ \t]*)(?:[^ \t;&|\n]*/)?roca[ \t]+store\b`,
)

// claudeHookInvocation recognizes La Roca's own PreToolUse entry whatever binary
// path it was installed with, so a reinstall repoints it and an uninstall finds
// it even after the operator moved the executable.
var claudeHookInvocation = regexp.MustCompile(
	`^` + hooks.ShellCommandExecutablePattern + `[ \t]+hooks[ \t]+run[ \t]+claude$`,
)

func claudeHookCommand(executable string) string {
	return hooks.ShellQuote(executable) + " hooks run claude"
}

// skillCommand installs the agent skills that teach runtimes how to use La
// Roca. Hidden plumbing: bare lists destinations; install writes the three
// embedded skills and the generated semantic catalog per runtime and narrates
// every path.
func skillCommand(env *cliEnv) *cobra.Command {
	cmd := &cobra.Command{
		Use:   "skill",
		Short: "Install the agent skills that teach runtimes how to use La Roca",
		Long: "Three embedded skills (roca, roca-operations, roca-vector) plus the\n" +
			"generated semantic catalog of the installed plugins, each installed into\n" +
			"a runtime's personal skills directory with separate SYSTEM and USER zones\n" +
			"and a versioned registry.\n\n" +
			"Supported runtimes: " + strings.Join(skill.Runtimes(), ", "),
		Args: cobra.NoArgs,
		RunE: func(*cobra.Command, []string) error {
			return env.listSkillDestinations()
		},
	}
	cmd.AddCommand(skillInstallCommand(env))
	return cmd
}

func skillInstallCommand(env *cliEnv) *cobra.Command {
	var all, force bool
	cmd := &cobra.Command{
		Use:   "install [runtime]",
		Short: "Write the roca skills into one runtime, or every supported one",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			if all == (len(args) == 1) {
				return fmt.Errorf("name one runtime (%s) or ask for --all",
					strings.Join(skill.Runtimes(), ", "))
			}
			runtimes := args
			if all {
				runtimes = skill.Runtimes()
			}
			catalog, err := env.composedCatalogSkill()
			if err != nil {
				return err
			}
			outcomes := make([]skill.Outcome, 0, (len(skill.EmbeddedSkills())+1)*len(runtimes))
			var refused []error
			for _, runtime := range runtimes {
				written, failures := env.installRuntimeSkills(runtime, catalog, force, true, true)
				outcomes = append(outcomes, written...)
				refused = append(refused, failures...)
			}
			if env.json {
				if err := env.printJSON(map[string]any{"runtimes": outcomes}); err != nil {
					return err
				}
				return errors.Join(refused...)
			}
			for _, o := range outcomes {
				verb := "unchanged"
				if o.Changed {
					verb = "wrote"
				}
				line := fmt.Sprintf("%s: %s %s", o.Runtime, verb, o.Path)
				if o.Backup != "" {
					line += fmt.Sprintf(" (replaced content kept at %s)", o.Backup)
				}
				env.print("%s", line)
			}
			return errors.Join(refused...)
		},
	}
	cmd.Flags().BoolVar(&all, "all", false, "install into every supported runtime")
	cmd.Flags().BoolVar(&force, "force", false,
		"replace an edited SYSTEM zone, or rewrite a skill whose zone markers are broken, keeping a recovery copy")
	return cmd
}

// divergedArtifactWarning names what actually happened to a registered artifact
// this run refused to write, and is the one place either command says it. An
// artifact that was deleted has no edited SYSTEM zone, and one no registry entry
// stands behind was never proven to be ours in the first place; saying either is
// an edit sends the operator looking for edits that are not there.
func divergedArtifactWarning(path, forceCommand string, missing, unregistered bool) string {
	what := "has edits in its SYSTEM zone"
	switch {
	case missing:
		what = "was removed after La Roca registered it"
	case unregistered:
		what = "has no record in La Roca's artifact registry, so its SYSTEM zone cannot be proven to be ours"
	}
	return fmt.Sprintf("%s %s; run `%s` to replace it", path, what, forceCommand)
}

func forceSkillInstall(runtime string) string {
	return "roca skill install " + runtime + " --force"
}

// skillInstallFailure says what went wrong and offers the force remedy only for
// the one class it repairs. A permission error is not fixed by forcing, and
// re-running a write the runtime interrupted is the clobber that refusal
// exists to prevent, so neither is answered with a command to run again.
func skillInstallFailure(err error, runtime, backup string) error {
	if backup != "" {
		err = fmt.Errorf("%w (previous content kept at %s)", err, backup)
	}
	if !errors.Is(err, artifact.ErrBrokenZones) {
		return err
	}
	return fmt.Errorf("%w; run `%s` to replace it, keeping the file in its recovery copy",
		err, forceSkillInstall(runtime))
}

func (env *cliEnv) listSkillDestinations() error {
	home, err := os.UserHomeDir()
	if err != nil {
		return fmt.Errorf("I do not know where your HOME is")
	}
	type row struct {
		Runtime string `json:"runtime"`
		Skill   string `json:"skill"`
		Path    string `json:"path"`
	}
	rows := make([]row, 0, len(listedSkills())*len(skill.Runtimes()))
	for _, runtime := range skill.Runtimes() {
		for _, destination := range listedSkills() {
			path, err := destination.path(runtime, home, os.Getenv)
			if err != nil {
				return err
			}
			rows = append(rows, row{Runtime: runtime, Skill: destination.name, Path: path})
		}
	}
	if env.json {
		return env.printJSON(map[string]any{"runtimes": rows})
	}
	toonRows := make([]map[string]any, 0, len(rows))
	for _, r := range rows {
		toonRows = append(toonRows, map[string]any{"runtime": r.Runtime, "skill": r.Skill, "path": r.Path})
	}
	env.print("%s", rowOutput([]string{"runtime", "skill", "path"}, toonRows))
	env.print("%s", renderHelp(
		"Run `roca skill install <runtime>` to install one destination",
		"Run `roca skill install --all` to install every destination"))
	return nil
}

type listedSkill struct {
	name string
	path func(string, string, func(string) string) (string, error)
}

func listedSkills() []listedSkill {
	return []listedSkill{
		{skill.SkillName, skill.Path},
		{skill.OperationsName, skill.OperationsPath},
		{skill.VectorName, skill.VectorPath},
		{skill.CatalogName, skill.CatalogPath},
	}
}

// installRuntimeSkills writes the embedded skills, and optionally the catalog,
// into one runtime. restoreMissing is the consent an explicit install and init
// carry; ingest reseed leaves a deleted registered file alone. skipRegistered
// is the reseed gate: a runtime that already has the skill is left for
// artifact_refresh, not rewritten here.
func (env *cliEnv) installRuntimeSkills(runtime, catalog string,
	force, restoreMissing, includeCatalog bool) ([]skill.Outcome, []error) {
	return env.installRuntimeSkillsFiltered(runtime, catalog, force, restoreMissing, includeCatalog, false)
}

func (env *cliEnv) reseedRuntimeSkills(runtime string) ([]skill.Outcome, []error) {
	return env.installRuntimeSkillsFiltered(runtime, "", false, false, false, true)
}

func (env *cliEnv) installRuntimeSkillsFiltered(runtime, catalog string,
	force, restoreMissing, includeCatalog, skipRegistered bool) ([]skill.Outcome, []error) {
	home, err := env.skillHome()
	if err != nil {
		return nil, []error{err}
	}
	type file struct {
		kind, path, system string
		run                func(path, previous string) (skill.Outcome, error)
	}
	var files []file
	for _, embedded := range skill.EmbeddedSkills() {
		path, err := skill.NamedPath(runtime, embedded.Name, home, os.Getenv)
		if err != nil {
			return nil, []error{err}
		}
		embedded := embedded
		files = append(files, file{
			kind: artifactKindSkill, path: path, system: embedded.Body,
			run: func(path, previous string) (skill.Outcome, error) {
				return skill.InstallNamed(runtime, path, embedded.Body, embedded.Legacy,
					previous, force, restoreMissing)
			},
		})
	}
	if includeCatalog {
		path, err := skill.CatalogPath(runtime, home, os.Getenv)
		if err != nil {
			return nil, []error{err}
		}
		files = append(files, file{
			kind: artifactKindSkillCatalog, path: path, system: catalog,
			run: func(path, previous string) (skill.Outcome, error) {
				return skill.InstallCatalogWithOptions(runtime, path, catalog, previous, force, restoreMissing)
			},
		})
	}
	outcomes := make([]skill.Outcome, 0, len(files))
	var refused []error
	for _, file := range files {
		entry, found, err := env.registeredArtifact(file.kind, runtime, file.path)
		if err != nil {
			return outcomes, append(refused, err)
		}
		if skipRegistered && found {
			continue
		}
		previous := ""
		if found {
			previous = entry.SystemSHA256
		}
		outcome, err := file.run(file.path, previous)
		if err != nil {
			refused = append(refused, skillInstallFailure(err, runtime, outcome.Backup))
			continue
		}
		if outcome.Diverged {
			env.warnf("warning: %s\n",
				divergedArtifactWarning(file.path, forceSkillInstall(runtime),
					outcome.Missing, outcome.Unregistered))
			outcomes = append(outcomes, outcome)
			continue
		}
		if err := env.registerZonedArtifact(file.kind, runtime, file.path, file.system); err != nil {
			return outcomes, append(refused, err)
		}
		outcomes = append(outcomes, outcome)
	}
	return outcomes, refused
}

// seedDetectedSkills writes the embedded skills into every auto-seeded skill
// seat whose config directory exists. Opt-in seats such as ZCode are excluded.
// restoreMissing is init's consent to write again; ingest reseed skips a runtime
// that already has a registry entry so a later agent still receives the skills
// without rewriting ones already placed.
//
// Init also writes the generated catalog. It is the map of what is searchable on
// this machine, and an agent that has the craft skills but not the catalog
// composes SQL by guessing. Nothing should stand between the first ingest and a
// good first question.
func (env *cliEnv) seedDetectedSkills(restoreMissing bool) []string {
	home, err := env.skillHome()
	if err != nil {
		env.warnf("warning: skills were not installed: %v\n", err)
		return nil
	}
	catalog := ""
	if restoreMissing {
		composed, composeErr := env.composedCatalogSkill()
		if composeErr != nil {
			env.warnCatalogRefresh(composeErr)
		} else {
			catalog = composed
		}
	}
	detected := skill.Detected(home, os.Getenv)
	for _, runtime := range detected {
		var refused []error
		if restoreMissing {
			_, refused = env.installRuntimeSkills(runtime, catalog, false, true, catalog != "")
		} else {
			_, refused = env.reseedRuntimeSkills(runtime)
		}
		for _, seedErr := range refused {
			env.warnf("warning: skills were not installed for %s: %v\n", runtime, seedErr)
		}
	}
	return detected
}

func (env *cliEnv) skillHome() (string, error) {
	if paths, err := env.resolvePaths(); err == nil && paths.Home != "" {
		return paths.Home, nil
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return "", fmt.Errorf("I do not know where your HOME is")
	}
	return home, nil
}

func (env *cliEnv) warnf(format string, args ...any) {
	if env.errOut == nil {
		return
	}
	fmt.Fprintf(env.errOut, format, args...)
}

// composedCatalogSkill builds the generated semantic-catalog skill body from
// the installed plugin manifests: every database discovery finds is validated
// the same way the query route validates it, so the catalog only names tables
// a query can actually reach, and what could not serve one is said in the body
// instead of silently omitted.
func (env *cliEnv) composedCatalogSkill() (string, error) {
	_, databases, warnings, err := env.discoverPluginContracts(false)
	if err != nil {
		return "", err
	}
	return skill.CatalogBody(databases, warnings), nil
}

// discoverPluginContracts validates every installed plugin. For the vector
// registry it leaves ops out while the query route does not serve it, so no
// pass reads a table the reader refuses; the semantic catalog keeps it.
func (env *cliEnv) discoverPluginContracts(vector bool) (string, []plugin.Database, []string, error) {
	paths, err := env.resolvePaths()
	if err != nil {
		return "", nil, nil, err
	}
	file, err := config.LoadFile(paths.Config)
	if err != nil {
		return "", nil, nil, err
	}
	root := pluginRoot(paths)
	opsServed := true
	if vector {
		if opsServed, err = rocaOpsServed(file, filepath.Join(root, rocaops.Name, rocaops.DatabaseFilename)); err != nil {
			return "", nil, nil, err
		}
	}
	descriptors, warnings := plugin.Discover(root)
	databases := make([]plugin.Database, 0, len(descriptors))
	for _, descriptor := range descriptors {
		if !opsServed && descriptor.Name == rocaops.Name {
			continue
		}
		database, err := plugin.Validate(context.Background(), descriptor)
		if err != nil {
			warnings = append(warnings, fmt.Sprintf(
				"plugin %s is unavailable: %v", descriptor.Name, err))
			continue
		}
		databases = append(databases, database.ForServingLayout(file.Layout.Serving == config.LayoutCutover))
	}
	return root, databases, warnings, nil
}

// refreshPluginContracts regenerates both declarative federation projections
// after install, update, or uninstall. The vector registry is always refreshed;
// the semantic catalog is written only to runtimes that previously asked for
// skills. A failure is a warning because the package action already succeeded.
func (env *cliEnv) refreshPluginContracts() {
	_, databases, warnings, err := env.discoverPluginContracts(false)
	if err != nil {
		env.warnCatalogRefresh(err)
		env.warnVectorRegistryRefresh(err)
		return
	}
	if err := env.refreshVectorRegistry(); err != nil {
		env.warnVectorRegistryRefresh(err)
	}
	catalog := skill.CatalogBody(databases, warnings)
	home, err := os.UserHomeDir()
	if err != nil {
		env.warnCatalogRefresh(fmt.Errorf("I do not know where your HOME is"))
		return
	}
	for _, runtime := range skill.Runtimes() {
		path, err := skill.CatalogPath(runtime, home, os.Getenv)
		if err != nil {
			continue
		}
		entry, found, err := env.registeredArtifact(artifactKindSkillCatalog, runtime, path)
		if err != nil {
			env.warnCatalogRefresh(err)
			continue
		}
		if !found {
			continue
		}
		// RestoreMissing stays false: the plugin lifecycle is an automatic
		// refresh, and a file the operator deleted is a withdrawal it honors.
		outcome, err := skill.InstallCatalogWithOptions(
			runtime, path, catalog, entry.SystemSHA256, false, false)
		if err != nil {
			env.warnCatalogRefresh(err)
			continue
		}
		if outcome.Diverged {
			fmt.Fprintf(env.errOut, "warning: %s\n",
				divergedArtifactWarning(path, forceSkillInstall(runtime),
					outcome.Missing, outcome.Unregistered))
			continue
		}
		if err := env.registerZonedArtifact(artifactKindSkillCatalog, runtime, path, catalog); err != nil {
			env.warnCatalogRefresh(err)
		}
	}
}

func (env *cliEnv) refreshVectorRegistry() error {
	root, databases, _, err := env.discoverPluginContracts(true)
	if err != nil {
		return err
	}
	return saveVectorRegistry(root, databases)
}

func saveVectorRegistry(root string, databases []plugin.Database) error {
	return plugin.SaveVectorRegistry(plugin.VectorRegistryPath(root),
		plugin.ComposeVectorRegistry(databases))
}

func (env *cliEnv) warnCatalogRefresh(err error) {
	fmt.Fprintf(env.errOut,
		"warning: the semantic catalog skill was not refreshed: %v\n", err)
}

func (env *cliEnv) warnVectorRegistryRefresh(err error) {
	fmt.Fprintf(env.errOut,
		"warning: the vector declaration registry was not refreshed: %v\n", err)
}

func hooksCommand(env *cliEnv) *cobra.Command {
	command := &cobra.Command{
		Use:   "hooks",
		Short: "Install and withdraw session-context and authorship hooks on every harness",
		Args:  cobra.NoArgs,
		RunE: func(cmd *cobra.Command, _ []string) error {
			return cmd.Help()
		},
	}
	command.AddCommand(
		hooksInstallCommand(env), hooksUninstallCommand(env), hooksRunCommand(env),
	)
	return command
}

// hooksEnv hands the hooks package what it needs from this command line.
func (env *cliEnv) hooksEnv() hooks.Env {
	return hooks.Env{
		Out: env.out,
		OpenSessionContext: func() (*service.Service, error) {
			svc, _, err := env.openSessionContextService()
			return svc, err
		},
		Catalog: func() ([]plugin.Database, error) {
			scoped := *env
			scoped.forceReadOnly = true
			svc, _, err := scoped.openService()
			if err != nil {
				return nil, err
			}
			defer svc.Close()
			route := svc.InventoryRoute(context.Background())
			defer route.CloseOnDemand()
			return route.Databases, nil
		},
		RegisteredHook: func(runtime, path string) (artifact.Entry, bool, error) {
			entry, found, err := env.registeredArtifact(artifactKindHook, runtime, path)
			return entry, found && !entry.Withdrawn, err
		},
		RegisterHook: env.registerHook,
		UnregisterHook: func(runtime, path string) error {
			return env.unregisterArtifact(artifactKindHook, runtime, path)
		},
		InstallClaudeAuthorshipHook:   installClaudeAuthorshipHook,
		UninstallClaudeAuthorshipHook: uninstallClaudeAuthorshipHook,
		RefreshClaudeHook:             refreshClaudeHook,
		ClaudeHookSystem:              claudeHookSystem,
	}
}

// hooksEditCommand is the shape both `hooks install` and `hooks uninstall`
// have: one supported runtime, one settings file, one rendered outcome. An edit
// that has something to say about a file it left alone returns one warning line,
// printed here and only here so it cannot be doubled.
func hooksEditCommand(env *cliEnv, use, short, verb string,
	edit func(runtime, path string) (agentcfg.Outcome, string, error)) *cobra.Command {
	return &cobra.Command{
		Use:   use,
		Short: short,
		Args:  cobra.ExactArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			if err := hooks.SupportedRuntime(args[0]); err != nil {
				return err
			}
			path, err := hooks.ArtifactPath(args[0])
			if err != nil {
				return err
			}
			outcome, warning, err := edit(args[0], path)
			if err != nil {
				return err
			}
			if warning != "" {
				fmt.Fprintln(env.errOut, warning)
			}
			return env.renderOutcome(outcome, verb)
		},
	}
}

func hooksInstallCommand(env *cliEnv) *cobra.Command {
	var executable string
	var force, pills, handoff bool
	cmd := hooksEditCommand(env, "install [runtime]",
		"Install a runtime's La Roca session hooks", "updated",
		func(runtime, path string) (agentcfg.Outcome, string, error) {
			var catalog string
			if runtime == agentcfg.RuntimeAntigravity {
				var err error
				catalog, err = env.composedCatalogSkill()
				if err != nil {
					return agentcfg.Outcome{}, "", err
				}
			}
			outcome, warning, err := hooks.InstallRuntimeHooks(
				env.hooksEnv(), runtime, path, chosenExecutable(executable), force, pills, handoff)
			if err != nil || runtime != agentcfg.RuntimeAntigravity {
				return outcome, warning, err
			}
			_, failures := env.installRuntimeSkills(runtime, catalog, false, true, true)
			return outcome, warning, errors.Join(failures...)
		})
	cmd.Long = cmd.Short + ". Antigravity also receives the La Roca skills.\n\n" +
		"Supported runtimes: " + strings.Join(hooks.RuntimeNames(), ", ")
	cmd.Flags().StringVar(&executable, "executable", "",
		"the binary the hook launches (default: this executable; override with "+EnvExecutable+")")
	cmd.Flags().BoolVar(&force, "force", false, "replace an edited SYSTEM fragment")
	cmd.Flags().BoolVar(&pills, "pills", false, "also inject `roca pill` on session start")
	cmd.Flags().BoolVar(&handoff, "handoff", false, "also inject `roca handoff latest` on session start")
	return cmd
}

func hooksUninstallCommand(env *cliEnv) *cobra.Command {
	return hooksEditCommand(env, "uninstall [runtime]",
		"Withdraw a runtime's La Roca hooks, leaving its other settings in place", "withdrawn",
		func(runtime, path string) (agentcfg.Outcome, string, error) {
			outcome, warning, err := hooks.UninstallRuntimeHooks(env.hooksEnv(), runtime, path)
			if err == nil && runtime == agentcfg.RuntimeAntigravity {
				err = env.uninstallAntigravitySkills(filepath.Dir(path))
			}
			return outcome, warning, err
		})
}

func (env *cliEnv) uninstallAntigravitySkills(configDir string) error {
	const runtime = agentcfg.RuntimeAntigravity
	var failures []error
	for _, name := range skill.OwnedNames() {
		kind := artifactKindSkill
		if name == skill.CatalogName {
			kind = artifactKindSkillCatalog
		}
		path := filepath.Join(configDir, "skills", name, "SKILL.md")
		entry, found, err := env.registeredArtifact(kind, runtime, path)
		if err != nil {
			return err
		}
		if !found {
			continue
		}
		if _, err := skill.UninstallWithChecksum(runtime, path, entry.SystemSHA256); err != nil {
			failures = append(failures, err)
			continue
		}
		failures = append(failures, env.unregisterArtifact(kind, runtime, path))
	}
	return errors.Join(failures...)
}

func hooksRunCommand(env *cliEnv) *cobra.Command {
	var runtime string
	var pills, handoff bool
	command := &cobra.Command{
		Use:    "run [hook]",
		Hidden: true,
		Args:   cobra.ExactArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			switch args[0] {
			case "claude":
				input, err := io.ReadAll(cmd.InOrStdin())
				if err != nil {
					return fmt.Errorf("read Claude hook input: %w", err)
				}
				output, err := runClaudeAuthorshipHook(input)
				if err != nil {
					return err
				}
				if len(output) > 0 {
					fmt.Fprintln(env.out, string(output))
				}
				return nil
			case "claude-pills":
				return runPillList(cmd.Context(), env, "")
			case "claude-handoff":
				return runLatestHandoffs(cmd.Context(), env, latestHandoffOptions{
					limit: 1, headChars: hooks.ClaudeHandoffHeadChars,
				})
			case "session":
				return hooks.RunSessionHook(cmd.Context(), env.hooksEnv(), runtime,
					hooks.SessionRequest{Pills: pills, Handoff: handoff})
			case agentcfg.RuntimeZcode:
				return hooks.RunZcodeHandoffHook(cmd.Context(), env.hooksEnv())
			default:
				return fmt.Errorf("unsupported hook %q", args[0])
			}
		},
	}
	command.Flags().StringVar(&runtime, "runtime", "",
		"the harness whose session-start envelope this hook writes")
	command.Flags().BoolVar(&pills, "pills", false, "include the active pills")
	command.Flags().BoolVar(&handoff, "handoff", false, "include the latest handoff")
	return command
}

// The hook is intentionally one hard-coded Claude artifact. Its command object
// is the registered SYSTEM fragment; every neighbouring setting stays USER.
//
// The entry launches the absolute path of this executable, the way `roca mcp
// install` declares the server: Claude runs a PreToolUse hook in a
// non-interactive shell, where a bare `roca` is whatever PATH happens to hold.
func installClaudeAuthorshipHook(path, executable string) (agentcfg.Outcome, error) {
	return hooks.InstallClaudeHook(path, chosenExecutable(executable), hooks.ClaudeHookSpec{
		Event: "PreToolUse", Invocation: claudeHookInvocation,
		Command: claudeHookCommand, Entry: claudeAuthorshipHookEntry,
	})
}

func claudeAuthorshipHookEntry(command string) map[string]any {
	return map[string]any{
		"matcher": "Bash",
		"hooks":   []any{claudeAuthorshipCommandHook(command)},
	}
}

func claudeAuthorshipCommandHook(command string) map[string]any {
	return map[string]any{"type": "command", "command": command}
}

// uninstallClaudeAuthorshipHook takes the PreToolUse entry back out and leaves
// every other setting, and every hook that is not La Roca's, exactly as it was.
// A settings file that is not there is not created and not an error.
//
// Settings this product cannot read are not a reason to refuse a withdrawal: an
// operator removing La Roca must not be held hostage by a file La Roca never
// wrote. The edit is skipped, the command succeeds, and the returned warning
// names the file and the entry to take out by hand. The caller prints it once.
func uninstallClaudeAuthorshipHook(path string) (agentcfg.Outcome, string, error) {
	return hooks.UninstallClaudeHook(path, hooks.ClaudeHookSpec{
		Event: "PreToolUse", Invocation: claudeHookInvocation,
	}, foreignClaudeSettingsWarning(path))
}

// foreignClaudeSettingsWarning is the single line an operator gets when their
// Claude settings are not the shape La Roca can edit: the file, and the exact
// entry to delete so no hook survives calling a binary that is gone.
func foreignClaudeSettingsWarning(path string) string {
	return fmt.Sprintf("warning: %s is not readable as Claude settings, so nothing "+
		"there was changed; remove by hand every hooks entry whose command ends in "+
		"`hooks run claude`, `hooks run claude-pills` or `hooks run claude-handoff`, "+
		"or contains `hooks run session --runtime claude`", path)
}

// claudeHookSettings is the one reader of Claude's settings document: it decodes
// the file and hands back the hooks table and its PreToolUse entries. The two
// edits share this refusal and part company over what it means, so the reader
// states the shape once and each caller decides whether to stop.
func claudeHookSettings(previous string) (settings, table map[string]any, entries []any, err error) {
	return hooks.ClaudeEventHookSettings(previous, "PreToolUse")
}

func runClaudeAuthorshipHook(input []byte) ([]byte, error) {
	var event struct {
		HookEventName string         `json:"hook_event_name"`
		ToolName      string         `json:"tool_name"`
		Transcript    string         `json:"transcript_path"`
		ToolInput     map[string]any `json:"tool_input"`
	}
	if err := json.Unmarshal(input, &event); err != nil {
		return nil, fmt.Errorf("decode Claude hook input: %w", err)
	}
	command, _ := event.ToolInput["command"].(string)
	if event.HookEventName != "PreToolUse" || event.ToolName != "Bash" ||
		!rocaStoreInvocation.MatchString(command) {
		return nil, nil
	}
	model := claudeTranscriptModel(event.Transcript)
	if model == "" {
		model = service.UnknownAuthor
	}
	signed := signRocaStoreCommand(command, model)
	if signed == command {
		return nil, nil
	}
	event.ToolInput["command"] = signed
	return json.Marshal(map[string]any{
		"hookSpecificOutput": map[string]any{
			"hookEventName": "PreToolUse", "updatedInput": event.ToolInput,
		},
	})
}

func signRocaStoreCommand(command, model string) string {
	location := rocaStoreInvocation.FindStringIndex(command)
	if location == nil {
		return command
	}
	// The segment ends at the first separator the shell would honour, found by a
	// scan that starts at the beginning of the line: a `||` inside a quoted
	// value is text, and cutting the segment there hid the flags behind it.
	end := scanUnquoted(command, func(index int) bool {
		return index >= location[1] && shellSeparatorAt(command[index:])
	})
	if end < 0 {
		end = len(command)
	}
	segment := command[location[0]:end]
	flags := ""
	if !hasUnquotedFlag(segment, "--agent") {
		flags += " --agent claude"
	}
	if !hasUnquotedFlag(segment, "--model") {
		flags += " --model " + hooks.ShellQuote(model)
	}
	return command[:location[1]] + flags + command[location[1]:]
}

func shellSeparatorAt(rest string) bool {
	for _, separator := range []string{"&&", "||", ";", "\n", "|"} {
		if strings.HasPrefix(rest, separator) {
			return true
		}
	}
	return false
}

func hasUnquotedFlag(command, flag string) bool {
	return scanUnquoted(command, func(index int) bool {
		if index > 0 && command[index-1] != ' ' && command[index-1] != '\t' {
			return false
		}
		if !strings.HasPrefix(command[index:], flag) {
			return false
		}
		after := index + len(flag)
		return after == len(command) || command[after] == '=' ||
			command[after] == ' ' || command[after] == '\t'
	}) >= 0
}

// scanUnquoted walks the command the way a shell reads it and returns the first
// offset outside quoting that `found` accepts, or -1. One scan owns the quoting
// rules for every question asked about a command line.
func scanUnquoted(command string, found func(index int) bool) int {
	var quote byte
	for i := 0; i < len(command); i++ {
		current := command[i]
		if quote != 0 {
			if current == quote {
				quote = 0
			} else if quote == '"' && current == '\\' {
				i++
			}
			continue
		}
		switch current {
		case '\'', '"':
			quote = current
		case '\\':
			i++
		default:
			if found(i) {
				return i
			}
		}
	}
	return -1
}

func claudeTranscriptModel(path string) string {
	file, err := os.Open(path)
	if err != nil {
		return ""
	}
	defer file.Close()
	reader := bufio.NewReader(file)
	var model string
	for {
		line, readErr := reader.ReadBytes('\n')
		var record struct {
			Message struct {
				Model string `json:"model"`
			} `json:"message"`
		}
		if json.Unmarshal(line, &record) == nil && strings.TrimSpace(record.Message.Model) != "" {
			model = strings.TrimSpace(record.Message.Model)
		}
		if readErr != nil {
			break
		}
	}
	return model
}
