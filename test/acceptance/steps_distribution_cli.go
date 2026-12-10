//go:build acceptance

package acceptance

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/cucumber/godog"
	"github.com/thellmwhisperer/la-roca/test/testfixture"
)

func registerDistributionCLISteps(ctx *godog.ScenarioContext, w *distributionWorld) {
	ctx.Then(`^handoff latest and pill reject blank project flags and default only when the flag is omitted$`, w.sessionProjectFlagIsExplicit)
	ctx.Then(`^pill prints stored control characters escaped and no raw control byte$`, w.pillEscapesControlCharacters)
	ctx.Then(`^health refuses a negative --max-rows naming the flag and keeps 0 and omitted working$`, w.healthMaxRowsIsNonNegative)
	ctx.When(`^the operator asks playground without its plugin$`, func() error {
		if err := w.prepare("missing-playground"); err != nil {
			return err
		}
		w.last = w.runAt(w.home, w.installed, "playground", "synthetic question")
		return nil
	})
	ctx.Then(`^the command names the playground installation command$`, func() error {
		if w.last.code == 0 || !strings.Contains(w.last.stderr, "roca plugin install thellmwhisperer/roca-playground") {
			return fmt.Errorf("missing plugin: %+v", w.last)
		}
		return nil
	})
	registerDistributionHelpHookSteps(ctx, w)
	ctx.When(`^the operator asks for command-line help$`, w.askForCLIHelp)
	ctx.When(`^the operator asks for "([^"]*)" command help$`, func(command string) error {
		w.last = w.runAt(w.root, w.binary, command, "--help")
		return nil
	})
	ctx.Then(`^command help exits successfully with no bare usage and exactly one flag list$`, func() error {
		output := w.last.stdout + w.last.stderr
		if w.last.code != 0 || strings.Contains(output, "Usage of") || countDistributionLines(output, "Flags:") != 1 {
			return fmt.Errorf("expected successful help with no bare usage and exactly one flag list: %+v", w.last)
		}
		return nil
	})
	ctx.Then(`^every public command appears once with an honest one-line summary$`, w.helpIsComplete)
	ctx.When(`^the operator exercises the "([^"]*)" command in human and JSON form$`, w.exerciseOutputForms)
	ctx.Then(`^the default answer is human-readable and the requested answer is one JSON document$`, w.outputFormsAreExplicit)
	ctx.When(`^the operator runs an unknown command$`, w.runUnknownCommand)
	ctx.Then(`^it fails, names the unknown command, and points to help$`, w.unknownCommandIsHelpful)
	ctx.When(`^the operator exercises the plugin dispatch contract$`, w.exercisePluginDispatch)
	ctx.Then(`^arguments, standard input, output, and exit status cross the plugin seam untouched$`, w.pluginForwardsProcessContract)
	ctx.Then(`^built-ins win, missing plugins explain the convention, and plugins lists the fixtures$`, w.pluginBoundariesAreHonest)
	ctx.When(`^the operator tries to install a plugin without enabling experimental plugins$`, w.tryDisabledPluginInstall)
	ctx.Then(`^the installer is inert and names the feature flag$`, w.disabledPluginInstallerIsInert)
	ctx.Then(`^init reports setup, ingest, index, and its total once in that order$`, w.initSummaryIsOrdered)
	ctx.When(`^the operator initializes non-interactively with a detected model CLI$`, w.initWithDetectedModelCLI)
	ctx.Then(`^init prints no answering notice and writes only the new-install features$`, w.initHasOneAnsweringNotice)
	ctx.When(`^the operator asks for a doctor support report$`, w.askForDoctorReport)
	ctx.Then(`^version, version --json and --version still report the same build$`, func() error {
		w.human = w.run("version")
		w.machine = w.run("version", "--json")
		if err := w.outputFormsAreExplicit(); err != nil {
			return err
		}
		var build map[string]string
		if err := json.Unmarshal([]byte(w.machine.stdout), &build); err != nil {
			return err
		}
		if len(build) != 4 || build["version"] == "" || build["source_sha"] == "" || build["built_at"] == "" || build["platform"] == "" {
			return fmt.Errorf("incomplete version JSON: %s", w.machine.stdout)
		}
		want := fmt.Sprintf("roca %s (%s) %s\n", build["version"], build["source_sha"], build["platform"])
		flag := w.run("--version")
		if flag.code != 0 || flag.stdout != want || w.human.stdout != want || flag.stderr+w.human.stderr+w.machine.stderr != "" {
			return fmt.Errorf("version forms disagree: human=%+v JSON=%+v flag=%+v", w.human, w.machine, flag)
		}
		return nil
	})
	ctx.Then(`^the report is one fenced block with a federation mode and the JSON form is one document$`,
		w.doctorReportIsPasteable)
	ctx.When(`^the operator previews the default cron train with a gated plugin ride$`, w.previewDefaultCronTrain)
	ctx.Then(`^core ingest appears before the plugin ride and its dependency gate is closed$`,
		w.cronPreviewIsOrderedAndGated)
	ctx.Then(`^dry-run executes no ride and records no journey$`, w.cronDryRunIsInert)
	ctx.When(`^the operator declares a vector_delta ride outside any plugin payload$`,
		w.declareOperatorVectorDelta)
	ctx.Then(`^the nightly train reports 2 rides and names the operator declaration$`,
		w.nightlyTrainReportsOperatorVectorDelta)
	ctx.Given(`^bare roca starts with no recorded nightly journeys$`, w.bareRocaWithoutNightlyHistory)
	ctx.When(`^the operator runs the nightly train with a ride that exits 1$`, w.runFailedNightly)
	ctx.Then(`^bare roca shows one nightly failure warning and a command to read the ride log$`, w.nightlyWarningShowsLog)
	ctx.Then(`^bare roca clears the warning after the ride succeeds$`, w.nightlyWarningClears)
}

func (w *distributionWorld) healthMaxRowsIsNonNegative() error {
	for _, args := range [][]string{{"health", "--max-rows", "-2"}, {"health", "--max-rows", "-2", "--json"}} {
		run := w.run(args...)
		if run.code <= 0 || run.stdout != "" || !strings.Contains(run.stderr, "--max-rows must be zero or greater") {
			return fmt.Errorf("%q must refuse the negative sample size without running a check: %+v", args, run)
		}
	}
	for _, args := range [][]string{{"health"}, {"health", "--max-rows", "0"}} {
		if run := w.run(args...); run.code != 0 || !strings.HasPrefix(run.stdout, "health: ") {
			return fmt.Errorf("%q must keep running the checks: %+v", args, run)
		}
	}
	return nil
}

func (w *distributionWorld) sessionProjectFlagIsExplicit() error {
	if err := w.prepare("session-project"); err != nil {
		return err
	}
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	project := filepath.Base(cwd)
	for _, layer := range []string{"handoff", "pill"} {
		run := w.run("store", "--layer", layer, "--project", project, "--content", "project flag fixture "+layer,
			"--metadata", `{"pill_slug":"project-flag"}`, "--origin", "agent", "--agent", "codex", "--model", "gpt-6-astra")
		if run.code != 0 {
			return fmt.Errorf("store %s fixture: %+v", layer, run)
		}
	}
	var failures []error
	for _, command := range [][]string{{"handoff", "latest"}, {"pill"}} {
		for _, value := range []string{"", "   "} {
			args := append(append([]string{}, command...), "--project", value)
			run := w.run(args...)
			if run.code <= 0 || run.stdout != "" || !strings.Contains(run.stderr, "--project") || strings.Contains(run.stderr, "project flag fixture") {
				failures = append(failures, fmt.Errorf("%q must reject the blank flag without records: %+v", args, run))
			}
		}
		for _, flags := range [][]string{nil, {"--project", project}} {
			args := append(append([]string{}, command...), flags...)
			run := w.run(args...)
			if run.code != 0 || !strings.Contains(run.stdout, "project: "+project) || !strings.Contains(run.stdout, "project flag fixture "+command[0]) {
				failures = append(failures, fmt.Errorf("%q must return the working directory project: %+v", args, run))
			}
		}
	}
	return errors.Join(failures...)
}

// pillEscapesControlCharacters stores pills holding control characters and
// reads them back. TOON quotes such a value and escapes backslash, quote, \n,
// \r and \t by name and every other byte below 0x20 as \uXXXX, so ESC never
// reaches the terminal raw.
func (w *distributionWorld) pillEscapesControlCharacters() error {
	if err := w.prepare("pill-control"); err != nil {
		return err
	}
	pills := map[string]string{
		"every-escape": "a\\b\"c\td\re\nf\x1bg",
		"only-esc":     "red\x1bend",
	}
	for slug, content := range pills {
		run := w.run("store", "--layer", "pill", "--project", "control", "--content", content,
			"--metadata", `{"pill_slug":"`+slug+`"}`, "--origin", "agent", "--agent", "codex", "--model", "gpt-6-astra")
		if run.code != 0 {
			return fmt.Errorf("store %s fixture: %+v", slug, run)
		}
	}
	run := w.run("pill", "--project", "control")
	if run.code != 0 {
		return fmt.Errorf("pill: %+v", run)
	}
	for _, want := range []string{`"a\\b\"c\td\re\nf\u001bg"`, `"red\u001bend"`} {
		if !strings.Contains(run.stdout, want) {
			return fmt.Errorf("pill output lacks %s:\n%q", want, run.stdout)
		}
	}
	if strings.ContainsAny(run.stdout, "\x1b\r\t") {
		return fmt.Errorf("pill printed a raw control byte:\n%q", run.stdout)
	}
	return nil
}

func (w *distributionWorld) previewDefaultCronTrain() error {
	if err := w.prepare("cron-preview"); err != nil {
		return err
	}
	if err := writeFixture(filepath.Join(w.home, ".roca", "config.toml"),
		"[features]\ncron = true\n"); err != nil {
		return err
	}
	installed := w.runAt(w.home, w.installed, "_install-bundled-plugins", "--json")
	if installed.code != 0 {
		return fmt.Errorf("install bundled plugins: %+v", installed)
	}
	manifest := "[ride.vector_delta]\ncommand = \"roca vector ingest --delta\"\ngate = \"after_ingest\"\n"
	if err := testfixture.InstallRidePlugin(
		filepath.Join(w.home, ".roca", "plugins"), "vector-rides", manifest); err != nil {
		return err
	}
	w.state["cron-list"] = w.runAt(w.home, w.installed, "cron", "list")
	w.last = w.runAt(w.home, w.installed, "cron", "run", "--dry-run")
	database := filepath.Join(w.home, ".roca", "plugins", "roca-cron", "roca-cron.db")
	db, err := sql.Open("sqlite", database)
	if err != nil {
		return err
	}
	defer db.Close()
	var journeys int
	if err := db.QueryRow("SELECT count(*) FROM journeys").Scan(&journeys); err != nil {
		return err
	}
	w.state["cron-journeys"] = journeys
	return nil
}

func (w *distributionWorld) cronPreviewIsOrderedAndGated() error {
	listed, ok := w.state["cron-list"].(distributionRun)
	if !ok || listed.code != 0 {
		return fmt.Errorf("cron list = %+v", w.state["cron-list"])
	}
	core := strings.Index(listed.stdout, "core\tingest\tnightly")
	vector := strings.Index(listed.stdout, "vector-rides\tvector_delta\tnightly\tafter_ingest")
	if core < 0 || vector <= core {
		return fmt.Errorf("cron list is not ordered core then plugin:\n%s", listed.stdout)
	}
	if w.last.code != 0 || !strings.Contains(w.last.stdout, "core\tingest\tready") ||
		!strings.Contains(w.last.stdout, "vector-rides\tvector_delta\tdeferred_after_ingest") {
		return fmt.Errorf("cron preview = %+v", w.last)
	}
	return nil
}

func (w *distributionWorld) declareOperatorVectorDelta() error {
	if err := w.prepare("operator-rides"); err != nil {
		return err
	}
	body := distributionPreparedConfig + "\n[ride.vector_delta]\ncommand = \"echo operator-vector-delta\"\ngate = \"after_ingest\"\n"
	if err := writeFixture(filepath.Join(w.home, ".roca", "config.toml"), body); err != nil {
		return err
	}
	w.last = w.runAt(w.home, w.installed, "cron", "run", "nightly")
	return nil
}

func (w *distributionWorld) nightlyTrainReportsOperatorVectorDelta() error {
	if w.last.code != 0 || !strings.Contains(w.last.stdout, "train nightly: 2 rides") ||
		!strings.Contains(w.last.stdout, "operator\tvector_delta") ||
		!strings.Contains(w.last.stdout, "echo operator-vector-delta") {
		return fmt.Errorf("operator nightly train = %+v", w.last)
	}
	return nil
}

func (w *distributionWorld) bareRocaWithoutNightlyHistory() error {
	for _, env := range [][]string{nil, {"HOME="}} {
		menu := w.runAtInput(w.root, w.binary, "", env)
		if menu.code != 0 || countDistributionLines(menu.stdout, "warning: nightly ") != 0 {
			return fmt.Errorf("expected bare roca to open without a nightly warning on an empty home: %+v", menu)
		}
	}
	return nil
}

func (w *distributionWorld) runFailedNightly() error {
	if err := w.prepare("nightly-warning"); err != nil {
		return err
	}
	config := distributionPreparedConfig + "\n[ride.nightly_check]\ncommand = \"echo nightly-check-log >&2; exit 1\"\n" +
		"\n[ride.nightly_cleanup]\ncommand = \"exit 0\"\n"
	if err := writeFixture(filepath.Join(w.home, ".roca", "config.toml"), config); err != nil {
		return err
	}
	w.state["nightly-started"] = time.Now().UTC().Format(time.DateOnly)
	run := w.run("cron", "run", "nightly")
	w.state["nightly-ended"] = time.Now().UTC().Format(time.DateOnly)
	failed := strings.Index(run.stdout, "operator\tnightly_check\tready\texit=1")
	cleanup := strings.Index(run.stdout, "operator\tnightly_cleanup\tready\texit=0")
	if run.code != 1 || failed < 0 || cleanup <= failed {
		return fmt.Errorf("expected the operator's nightly ride to exit 1 before cleanup succeeds: %+v", run)
	}
	return nil
}

func (w *distributionWorld) nightlyWarningShowsLog() error {
	menu := w.run()
	if menu.code != 0 || countDistributionLines(menu.stdout, "warning: nightly ") != 1 {
		return fmt.Errorf("expected one nightly warning in bare roca: %+v", menu)
	}
	pattern := regexp.MustCompile("(?m)^warning: nightly ride \"nightly_check\" failed on (\\d{4}-\\d{2}-\\d{2})\\. See `roca exec \"([^\"]+)\"`$")
	match := pattern.FindStringSubmatch(menu.stdout)
	if match == nil || (match[1] != w.state["nightly-started"] && match[1] != w.state["nightly-ended"]) {
		return fmt.Errorf("expected a dated warning for the failed ride with a log command: %+v", menu)
	}
	result := w.run("exec", match[2])
	if result.code != 0 || !strings.Contains(result.stdout, "nightly-check-log") {
		return fmt.Errorf("warning log command did not show the failed ride's output: %+v", result)
	}
	return nil
}

func (w *distributionWorld) nightlyWarningClears() error {
	if err := writeFixture(filepath.Join(w.home, ".roca", "config.toml"),
		distributionPreparedConfig+"\n[ride.nightly_check]\ncommand = \"exit 0\"\n"); err != nil {
		return err
	}
	run := w.run("cron", "run", "nightly")
	if run.code != 0 || !strings.Contains(run.stdout, "operator\tnightly_check\tready\texit=0") {
		return fmt.Errorf("expected the operator's nightly ride to succeed: %+v", run)
	}
	menu := w.run()
	if menu.code != 0 || countDistributionLines(menu.stdout, "warning: nightly ") != 0 {
		return fmt.Errorf("expected bare roca to clear the nightly warning: %+v", menu)
	}
	return nil
}

func (w *distributionWorld) cronDryRunIsInert() error {
	if journeys, ok := w.state["cron-journeys"].(int); !ok || journeys != 0 {
		return fmt.Errorf("dry-run journey count = %#v", w.state["cron-journeys"])
	}
	return nil
}

func (w *distributionWorld) tryDisabledPluginInstall() error {
	if err := w.prepare("disabled-plugin-install"); err != nil {
		return err
	}
	disabled := strings.Replace(distributionPreparedConfig, "plugins = true", "plugins = false", 1)
	if err := writeFixture(filepath.Join(w.home, ".roca", "config.toml"), disabled); err != nil {
		return err
	}
	w.last = w.runAtInput(w.home, w.installed, "yes\n", nil,
		"plugin", "install", filepath.Join(w.home, "source-that-does-not-exist"))
	return nil
}

func (w *distributionWorld) disabledPluginInstallerIsInert() error {
	if w.last.code == 0 || !strings.Contains(w.last.stderr, "features.plugins") {
		return fmt.Errorf("disabled plugin install = %+v", w.last)
	}
	entries, err := os.ReadDir(filepath.Join(w.home, ".roca", "plugins"))
	if err != nil {
		return err
	}
	for _, entry := range entries {
		if entry.Name() != "roca-ops" && entry.Name() != "roca-corpus" &&
			entry.Name() != "roca-cron" && entry.Name() != "roca-vector" &&
			entry.Name() != "vector-registry.json" {
			return fmt.Errorf("disabled plugin installer added %q", entry.Name())
		}
	}
	return nil
}

func (w *distributionWorld) initSummaryIsOrdered() error {
	if w.human.code != 0 {
		return fmt.Errorf("human init exited %d: %s%s", w.human.code, w.human.stdout, w.human.stderr)
	}
	position := -1
	for _, prefix := range []string{"setup:", "ingest:", "index:", "total:"} {
		if count := countDistributionLines(w.human.stdout, prefix); count != 1 {
			return fmt.Errorf("init %s line count=%d:\n%s", prefix, count, w.human.stdout)
		}
		next := strings.Index(w.human.stdout, "\n"+prefix)
		if strings.HasPrefix(w.human.stdout, prefix) {
			next = 0
		}
		if next <= position {
			return fmt.Errorf("init summary is not ordered at %s:\n%s", prefix, w.human.stdout)
		}
		position = next
	}
	return nil
}

func countDistributionLines(output, prefix string) int {
	count := 0
	for _, line := range strings.Split(output, "\n") {
		if strings.HasPrefix(line, prefix) {
			count++
		}
	}
	return count
}

func (w *distributionWorld) initWithDetectedModelCLI() error {
	home := filepath.Join(w.root, "init-model-notice")
	if err := os.MkdirAll(filepath.Join(home, ".tmp"), 0o700); err != nil {
		return err
	}
	installed := filepath.Join(home, "roca")
	if err := copyAcceptanceFile(w.binary, installed, 0o755); err != nil {
		return err
	}
	bin := filepath.Join(home, "bin")
	if err := os.MkdirAll(bin, 0o700); err != nil {
		return err
	}
	claude := filepath.Join(bin, "claude")
	if err := os.WriteFile(claude, []byte("#!/bin/sh\nprintf '{\"result\":\"SELECT 1\"}\\n'\n"), 0o700); err != nil {
		return err
	}
	w.home, w.installed = home, installed
	w.last = w.runAtInput(home, installed, "", []string{
		"PATH=" + bin, "ROCA_MODELS_ORDER=claude",
	}, "init", "--db-path", filepath.Join(home, ".roca", "roca.db"))
	return nil
}

func (w *distributionWorld) initHasOneAnsweringNotice() error {
	if w.last.code != 0 {
		return fmt.Errorf("non-interactive init exited %d: %s%s", w.last.code, w.last.stdout, w.last.stderr)
	}
	if count := countDistributionLines(w.last.stdout, "answering:"); count != 0 {
		return fmt.Errorf("answering line count=%d, want 0:\n%s", count, w.last.stdout)
	}
	for _, want := range []string{"configuration:", "roca plugin install thellmwhisperer/roca-playground"} {
		if !strings.Contains(w.last.stdout, want) {
			return fmt.Errorf("answering notice does not contain %q:\n%s", want, w.last.stdout)
		}
	}
	if strings.Contains(w.last.stdout+w.last.stderr, "Which model") {
		return fmt.Errorf("non-interactive init opened the chooser: %s%s", w.last.stdout, w.last.stderr)
	}
	raw, err := os.ReadFile(filepath.Join(w.home, ".roca", "config.toml"))
	if err != nil {
		return err
	}
	want := "[features]\nplugins = true\nroca_ops = true\ncron = true\nvector = false\n"
	if string(raw) != want {
		return fmt.Errorf("non-interactive init configuration:\n--- want ---\n%s--- got ---\n%s", want, raw)
	}
	return nil
}

func (w *distributionWorld) askForDoctorReport() error {
	if err := w.ensurePrepared(); err != nil {
		return err
	}
	w.human = w.runAt(w.home, w.installed, "doctor", "--report")
	w.machine = w.runAt(w.home, w.installed, "doctor", "--report", "--json")
	return nil
}

func (w *distributionWorld) doctorReportIsPasteable() error {
	if err := w.outputFormsAreExplicit(); err != nil {
		return err
	}
	human := strings.TrimSpace(w.human.stdout)
	if !strings.HasPrefix(human, "```text") || !strings.HasSuffix(human, "```") {
		return fmt.Errorf("doctor report is not one fenced block:\n%s", human)
	}
	for _, want := range []string{"roca support report", "FEDERATION", "mode: fresh"} {
		if !strings.Contains(human, want) {
			return fmt.Errorf("doctor report does not contain %q:\n%s", want, human)
		}
	}
	var document map[string]any
	if err := json.Unmarshal([]byte(w.machine.stdout), &document); err != nil {
		return fmt.Errorf("doctor report JSON: %w", err)
	}
	if document["kind"] != "roca-support-report" {
		return fmt.Errorf("doctor report kind = %v", document["kind"])
	}
	return nil
}

func (w *distributionWorld) askForCLIHelp() error {
	w.last = w.runAt(w.root, w.binary, "--help")
	return nil
}

func (w *distributionWorld) helpIsComplete() error {
	if w.last.code != 0 {
		return fmt.Errorf("help exited %d: %s", w.last.code, w.last.stderr)
	}
	honest := map[string]string{
		"doctor": "configuration", "ingest": "source", "init": "database",
		"hooks": "authorship", "layers": "layer", "model": "model", "query": "search",
		"explore": "concept", "playground": "sql", "remote": "ssh", "store": "memory",
		"pill": "pill", "handoff": "handoff", "uninstall": "remove", "update": "release",
		"plugin": "plugin", "plugins": "plugin", "migrate": "custody",
		"exec": "select", "vector": "vector",
	}
	found := map[string]string{}
	inCommands := false
	for _, line := range strings.Split(w.last.stdout, "\n") {
		switch strings.TrimSpace(line) {
		case "Available Commands:":
			inCommands = true
			continue
		case "Flags:":
			inCommands = false
		}
		if !inCommands || strings.TrimSpace(line) == "" {
			continue
		}
		fields := strings.Fields(line)
		if len(fields) < 2 {
			return fmt.Errorf("command help is not one summary line: %q", line)
		}
		name := fields[0]
		if _, duplicate := found[name]; duplicate {
			return fmt.Errorf("command %q appears more than once", name)
		}
		found[name] = strings.Join(fields[1:], " ")
	}
	if len(found) != len(honest) {
		return fmt.Errorf("help lists %v, want exactly %v", mapKeys(found), mapKeys(honest))
	}
	for command, truth := range honest {
		summary, ok := found[command]
		if !ok || !strings.Contains(strings.ToLower(summary), truth) {
			return fmt.Errorf("%s summary %q does not explain %s", command, summary, truth)
		}
	}
	return nil
}

func (w *distributionWorld) exerciseOutputForms(command string) error {
	var channel *httptest.Server
	if command == "update" {
		channel = httptest.NewTLSServer(http.HandlerFunc(func(out http.ResponseWriter, _ *http.Request) {
			out.Header().Set("Content-Type", "application/json")
			fmt.Fprint(out, `{"tag_name":"v99.0.0","assets":[]}`)
		}))
		defer channel.Close()
	}

	runOne := func(label string, machine bool) (distributionRun, error) {
		if err := w.prepare(label); err != nil {
			return distributionRun{}, err
		}
		if channel != nil {
			writeTLSCertificate(filepath.Join(w.home, "tls-ca.pem"), channel)
		}
		args, err := distributionCommandArgs(command, w.home, channel)
		if err != nil {
			return distributionRun{}, err
		}
		if machine {
			args = append(args, "--json")
		}
		if command == "plugins" {
			return w.runAtInput(w.home, w.installed, "", []string{"PATH=" + pluginFixtures(w.root)}, args...), nil
		}
		return w.runAt(w.home, w.installed, args...), nil
	}

	var err error
	w.human, err = runOne(command+"-human", false)
	if err != nil {
		return err
	}
	w.machine, err = runOne(command+"-json", true)
	return err
}

func distributionCommandArgs(command, home string, channel *httptest.Server) ([]string, error) {
	switch command {
	case "init":
		return []string{"init", "--db-path", home + "/alternate/roca.db"}, nil
	case "query":
		return []string{"query", "count memories"}, nil
	case "store":
		return []string{"store", "--layer", "discovery", "--content", "distribution output marker", "--origin", "agent"}, nil
	case "ingest":
		return []string{"ingest"}, nil
	case "model":
		return []string{"model", "check"}, nil
	case "doctor":
		return []string{"doctor"}, nil
	case "remote":
		return []string{"remote", "add", "studio", "--ssh", "dev@studio.example"}, nil
	case "update":
		return []string{"update", "--check", "--api", channel.URL, "--repo", "example/roca"}, nil
	case "uninstall":
		return []string{"uninstall", "--keep-data"}, nil
	case "plugins":
		return []string{"plugins"}, nil
	default:
		return nil, fmt.Errorf("unknown acceptance command %q", command)
	}
}

func (w *distributionWorld) exercisePluginDispatch() error {
	path := pluginFixtures(w.root)
	env := []string{"PATH=" + path}
	w.state["plugin"] = w.runAtInput(w.root, w.binary, "synthetic input\n", env,
		"demo", "alpha", "two words")
	w.state["builtin"] = w.runAtInput(w.root, w.binary, "", env, "version")
	w.state["missing"] = w.runAtInput(w.root, w.binary, "", env, "absent")
	w.state["list"] = w.runAtInput(w.root, w.binary, "", env, "plugins")
	return nil
}

func pluginFixtures(root string) string {
	return filepath.Join(filepath.Dir(filepath.Dir(root)), "testdata", "plugins")
}

func (w *distributionWorld) pluginForwardsProcessContract() error {
	run := w.state["plugin"].(distributionRun)
	if run.code != 23 {
		return fmt.Errorf("plugin exit=%d, want 23: %s", run.code, run.stderr)
	}
	for _, want := range []string{"args: <alpha> <two words>", "stdin: <synthetic input>"} {
		if !strings.Contains(run.stdout, want) {
			return fmt.Errorf("plugin output does not contain %q: %q", want, run.stdout)
		}
	}
	if run.stderr != "fixture stderr\n" {
		return fmt.Errorf("plugin stderr = %q", run.stderr)
	}
	return nil
}

func (w *distributionWorld) pluginBoundariesAreHonest() error {
	builtin := w.state["builtin"].(distributionRun)
	if builtin.code != 0 || strings.Contains(builtin.stdout+builtin.stderr, "fixture built-in collision") {
		return fmt.Errorf("same-named plugin intercepted built-in: %+v", builtin)
	}
	missing := w.state["missing"].(distributionRun)
	if missing.code == 0 || !strings.Contains(missing.stderr, "roca-absent") || !strings.Contains(missing.stderr, "PATH") {
		return fmt.Errorf("missing plugin error does not explain the convention: %+v", missing)
	}
	listed := w.state["list"].(distributionRun)
	for _, name := range []string{"demo", "version"} {
		want := name + "\t" + filepath.Join(pluginFixtures(w.root), "roca-"+name)
		if !strings.Contains(listed.stdout, want) {
			return fmt.Errorf("plugin list does not contain %q: %q", want, listed.stdout)
		}
	}
	return nil
}

func (w *distributionWorld) outputFormsAreExplicit() error {
	if w.human.code != 0 {
		return fmt.Errorf("human command exited %d: %s%s", w.human.code, w.human.stdout, w.human.stderr)
	}
	if w.machine.code != 0 {
		return fmt.Errorf("JSON command exited %d: %s%s", w.machine.code, w.machine.stdout, w.machine.stderr)
	}
	if strings.TrimSpace(w.human.stdout) == "" || json.Valid([]byte(w.human.stdout)) {
		return fmt.Errorf("default output is empty or machine-shaped: %q", w.human.stdout)
	}
	if !json.Valid([]byte(w.machine.stdout)) {
		return fmt.Errorf("requested JSON is not one document: %q", w.machine.stdout)
	}
	var document map[string]any
	if err := json.Unmarshal([]byte(w.machine.stdout), &document); err != nil || len(document) == 0 {
		return fmt.Errorf("requested JSON has no object fields: %v", err)
	}
	return nil
}

func (w *distributionWorld) runUnknownCommand() error {
	w.last = w.runAt(w.root, w.binary, "distribution-command-that-does-not-exist")
	return nil
}

func (w *distributionWorld) unknownCommandIsHelpful() error {
	output := strings.ToLower(w.last.stdout + w.last.stderr)
	if w.last.code == 0 {
		return fmt.Errorf("unknown command succeeded")
	}
	for _, required := range []string{"distribution-command-that-does-not-exist", "help"} {
		if !strings.Contains(output, required) {
			return fmt.Errorf("unknown-command failure does not contain %q: %s", required, output)
		}
	}
	return nil
}

func mapKeys[V any](values map[string]V) []string {
	keys := make([]string, 0, len(values))
	for key := range values {
		keys = append(keys, key)
	}
	return keys
}
