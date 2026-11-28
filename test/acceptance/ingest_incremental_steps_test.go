//go:build acceptance

package acceptance

import (
	"database/sql"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/cucumber/godog"
)

func registerIngestIncrementalSteps(ctx *godog.ScenarioContext, w *ingestAcceptanceWorld) {
	ctx.Given(`^a Claude session has already been ingested$`, func() error {
		if err := w.seedClaudeSession("incremental", 1, false, ""); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	ctx.Given(`^an unchanged Claude transcript with a partial end time stored by the old reader$`, w.seedOldClaudeEndTime)
	ctx.Then(`^the stored Claude session ends at its last answer$`, func() error {
		if w.last.code != 0 {
			return fmt.Errorf("ingest exited %d: %s%s", w.last.code, w.last.stdout, w.last.stderr)
		}
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions WHERE session_id = '`+claudeAcceptanceSession+
			`' AND ended_at = '2026-08-01T10:05:30Z'`, 1)
	})
	ctx.Given(`^the unchanged session file can no longer be opened$`, func() error {
		return os.Chmod(w.fixturePath, 0)
	})
	ctx.Given(`^a Claude session is ready to ingest$`, func() error {
		return w.seedClaudeSession("repeat", 1, false, "")
	})
	ctx.Given(`^an extracted Anthropic export is ready to ingest$`, func() error {
		export := filepath.Join(w.home, "declared-anthropic-export")
		w.exportPath = export
		return copyAnthropicExportFixture(export)
	})
	ctx.Given(`^an extracted Anthropic export with project surfaces is ready to ingest$`, func() error {
		export := filepath.Join(w.home, "declared-anthropic-export-projects")
		w.exportPath = export
		return copyExportTree(export, "anthropic-export-projects")
	})
	ctx.Given(`^an extracted OpenAI export is ready to ingest$`, func() error {
		export := filepath.Join(w.home, "declared-openai-export-v1")
		w.exportPath = export
		if err := copyOpenAIExportFixture(export, "openai-export-v1"); err != nil {
			return err
		}
		return nil
	})
	ctx.Given(`^an extracted OpenAI export with project chats is ready to ingest$`, func() error {
		export := filepath.Join(w.home, "declared-openai-export-projects")
		w.exportPath = export
		return copyOpenAIExportFixture(export, "openai-export-projects")
	})
	ctx.Given(`^an extracted sharded OpenAI export is ready to ingest$`, func() error {
		export := filepath.Join(w.home, "declared-openai-export-sharded")
		w.exportPath = export
		if err := copyOpenAIExportFixture(export, "openai-export-sharded"); err != nil {
			return err
		}
		return nil
	})
	ctx.Given(`^an extracted export directory has no conversation layout$`, func() error {
		export := filepath.Join(w.home, "unrecognized-account-export")
		w.exportPath = export
		return os.MkdirAll(export, 0o700)
	})
	ctx.Given(`^standing export paths remain in config$`, func() error {
		anthropic := filepath.Join(w.home, "leftover-anthropic-export")
		openai := filepath.Join(w.home, "leftover-openai-export")
		if err := copyOpenAIExportFixture(openai, "openai-export-v1"); err != nil {
			return err
		}
		if err := copyAnthropicExportFixture(anthropic); err != nil {
			return err
		}
		return writeFixture(filepath.Join(w.home, ".roca", "config.toml"), fmt.Sprintf(
			"[defaults]\nanthropic_export_paths = [%q]\nopenai_export_paths = [%q]\n", anthropic, openai))
	})
	ctx.Given(`^a Claude session with one exchange has already been ingested$`, func() error {
		if err := w.seedClaudeSession("growing", 1, false, ""); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	ctx.Given(`^a Codex history file with one question has already been ingested$`, func() error {
		w.fixturePath = filepath.Join(w.home, ".codex", "history.jsonl")
		if err := writeFixture(w.fixturePath, `{"session_id":"repeated-history","ts":1785578401,"text":"sigue"}`+"\n"); err != nil {
			return err
		}
		if err := w.runIngest(false); err != nil {
			return err
		}
		return expectQueryCount(w, `SELECT COUNT(*) FROM exchanges WHERE session_id = 'repeated-history'`, 1)
	})
	ctx.Given(`^a running (Claude|Cowork) session( with a tool call)? has already been ingested$`, func(source, call string) error {
		prefix := growingClaudePrefix
		if call != "" {
			prefix += growingClaudeFollowup + growingClaudeCall
		}
		if err := w.seedGrowingClaudeTranscript(source == "Cowork", prefix); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	ctx.When(`^I run ingest again$`, func() error { return w.runIngest(false) })
	ctx.When(`^I run ingest twice in a row$`, func() error {
		if err := w.runIngest(false); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	ctx.When(`^I run ingest with the export path$`, func() error {
		return w.runExportIngest(false)
	})
	ctx.When(`^I run ingest with the export path and it is refused$`, func() error {
		result, err := w.runCommand("ingest", w.exportPath, "--db-path", w.dbPath)
		if err != nil {
			return err
		}
		if result.code == 0 {
			return fmt.Errorf("ingest accepted %q: %s", w.exportPath, result.stdout)
		}
		return nil
	})
	ctx.When(`^I run ingest with the export path twice in a row$`, func() error {
		if err := w.runExportIngest(false); err != nil {
			return err
		}
		return w.runExportIngest(false)
	})
	ctx.When(`^a second exchange is appended and I run ingest again$`, func() error {
		if err := w.appendClaudeExchange(); err != nil {
			return err
		}
		return w.runIngest(false)
	})
	ctx.When(`^the same question is appended and I run ingest again$`, func() error {
		return w.ingestAppendedTail(`{"session_id":"repeated-history","ts":1785578402,"text":"sigue"}` + "\n")
	})
	ctx.Then(`^both questions are stored as in a fresh ingest$`, w.expectRepeatedHistoryMatchesFresh)
	ctx.When(`^I append a turn with user text blocks and run ingest again$`, func() error {
		return w.ingestAppendedTail(growingClaudeFollowup)
	})
	ctx.When(`^I append a tool call and run ingest again$`, func() error {
		return w.ingestAppendedTail(growingClaudeCall)
	})
	ctx.When(`^I append its rejection with user text and a later answer and run ingest again$`, func() error {
		return w.ingestAppendedTail(growingClaudeTail)
	})
	ctx.When(`^I append a user message followed by the tool error and run ingest again$`, func() error {
		return w.ingestAppendedTail(lateClaudeToolErrorTail)
	})
	ctx.Then(`^the session end, tool count, verdict and token counts match a fresh ingest$`, w.expectGrowingClaudeMatchesFresh)
	ctx.Then(`^a shorter transcript can be retried after a tool read failure without losing the call$`, w.expectGrowingClaudeRetry)
	ctx.When(`^I select the newer OpenAI export and run ingest$`, func() error {
		export := filepath.Join(w.home, "declared-openai-export-v2")
		w.exportPath = export
		if err := copyOpenAIExportFixture(export, "openai-export-v2"); err != nil {
			return err
		}
		return w.runExportIngest(false)
	})
	ctx.Then(`^the file is skipped by fingerprint without an error$`, func() error {
		skipped, errors, _, err := w.reportFileCounts()
		if err != nil {
			return err
		}
		if skipped != 1 || errors != 0 {
			return fmt.Errorf("files_skipped=%d errors=%d, want 1 and 0", skipped, errors)
		}
		return nil
	})
	ctx.Then(`^the second ingest has a zero delta$`, func() error {
		return w.expectDelta(map[string]int{})
	})
	ctx.Then(`^the normalized row counts are unchanged$`, func() error {
		for table, before := range w.countsBefore {
			if w.countsAfter[table] != before {
				return fmt.Errorf("%s changed from %d to %d", table, before, w.countsAfter[table])
			}
		}
		return nil
	})
	ctx.Then(`^the explicit Anthropic export is ingested$`, func() error {
		for query, want := range map[string]int{
			`SELECT COUNT(*) FROM sessions WHERE source_agent = 'claude-web'`: 2,
			`SELECT COUNT(*) FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
			  WHERE s.source_agent = 'claude-web'`: 4,
			`SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web'
			  AND layer = 'user' AND origin = 'cron'`: 1,
		} {
			got, err := w.queryInt(query)
			if err != nil {
				return err
			}
			if got != want {
				return fmt.Errorf("query %q returned %d, want %d", query, got, want)
			}
		}
		return nil
	})
	ctx.Then(`^doctor reports the export's older date as bedrock$`, func() error {
		result, err := w.runCommand("doctor", "--db-path", w.dbPath, "--json")
		if err != nil {
			return err
		}
		bedrock, ok := result.doc["bedrock"].(map[string]any)
		if !ok || bedrock["timestamp"] != "2025-04-02T07:00:00.000Z" {
			return fmt.Errorf("doctor bedrock = %v", result.doc["bedrock"])
		}
		return nil
	})
	ctx.Then(`^exactly one exchange is added$`, func() error {
		return w.expectDelta(map[string]int{"exchanges": 1})
	})
	ctx.Then(`^no session, thinking block, tool call or memory is added$`, func() error {
		return w.expectDelta(map[string]int{
			"sessions": 0, "exchanges": 1, "thinking_blocks": 0, "tool_uses": 0, "memories": 0,
		})
	})
	ctx.Then(`^only the new ChatGPT conversations and messages are added$`, func() error {
		if err := w.expectDelta(map[string]int{"sessions": 1, "exchanges": 2}); err != nil {
			return err
		}
		for query, want := range map[string]int{
			`SELECT COUNT(*) FROM sessions WHERE source_agent = 'chatgpt-web'`: 2,
			`SELECT COUNT(*) FROM exchanges e JOIN sessions s ON s.session_id = e.session_id
			  WHERE s.source_agent = 'chatgpt-web'`: 4,
		} {
			got, err := w.queryInt(query)
			if err != nil {
				return err
			}
			if got != want {
				return fmt.Errorf("query %q returned %d, want %d", query, got, want)
			}
		}
		return nil
	})
	ctx.Then(`^Claude project entities documents and memories land$`, func() error {
		for query, want := range map[string]int{
			`SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web' AND layer = 'project'`:                                4,
			`SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web' AND layer = 'user' AND origin = 'cron'`:               5,
			`SELECT COUNT(*) FROM memories WHERE source_agent = 'claude-web' AND project = 'aaaaaaaa-0000-4000-8000-000000000001'`: 4,
		} {
			if err := expectQueryCount(w, query, want); err != nil {
				return err
			}
		}
		return nil
	})
	ctx.Then(`^ordinary Claude conversations stay unprojected$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE session_id = '10000000-0000-4000-8000-000000000099'
			  AND source_agent = 'claude-web' AND project IS NULL`, 1)
	})
	ctx.Then(`^the design chat keeps its project uuid$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE session_id = 'cccccccc-0000-4000-8000-000000000001'
			  AND project = 'aaaaaaaa-0000-4000-8000-000000000001'`, 1)
	})
	ctx.Then(`^ChatGPT snorlax chats share a virtual project keyed by gizmo id$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE source_agent = 'chatgpt-web'
			  AND project = 'g-p-syntheticorchard000000000000'`, 2)
	})
	ctx.Then(`^Custom GPT chats stay unprojected$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE session_id IN (
			  '50000000-0000-4000-8000-000000000003',
			  '50000000-0000-4000-8000-000000000004'
			) AND project IS NULL`, 2)
	})
	ctx.Then(`^the ChatGPT exchanges retain OpenAI provenance$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM exchanges e
			JOIN sessions s ON s.session_id = e.session_id
			WHERE s.source_agent = 'chatgpt-web' AND e.provider = 'openai'
			  AND e.tokens_in IS NULL AND e.tokens_out IS NULL`, 4)
	})
	ctx.Then(`^every ChatGPT shard is ingested with OpenAI provenance$`, func() error {
		if err := w.expectDelta(map[string]int{"sessions": 3, "exchanges": 4}); err != nil {
			return err
		}
		if err := expectQueryCount(w, `SELECT COUNT(*) FROM exchanges e
			JOIN sessions s ON s.session_id = e.session_id
			WHERE s.source_agent = 'chatgpt-web' AND e.provider = 'openai'
			  AND e.model IS NOT NULL`, 3); err != nil {
			return err
		}
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE source_agent = 'codex-cloud'`, 1)
	})
	ctx.Then(`^ingest names the directory and both export layouts$`, func() error {
		refusal := w.last.stdout + w.last.stderr
		for _, want := range []string{w.exportPath, "memories.json", "conversations-*.json"} {
			if !strings.Contains(refusal, want) {
				return fmt.Errorf("refusal does not name %q: %s", want, refusal)
			}
		}
		return nil
	})
	ctx.Then(`^no standing export is scanned$`, func() error {
		for _, source := range []string{"claude_web_export_files", "chatgpt_web_export_files"} {
			got, err := ingestJSONNumber(w.last.doc, "scanned", source)
			if err != nil {
				return err
			}
			if got != 0 {
				return fmt.Errorf("scanned.%s=%d, want 0", source, got)
			}
		}
		return expectQueryCount(w, `SELECT COUNT(*) FROM sessions
			WHERE source_agent IN ('claude-web', 'chatgpt-web')`, 0)
	})
}

const growingClaudePrefix = `{"type":"user","timestamp":"2026-08-01T10:00:00Z","message":{"content":"Are you ready?"}}
{"type":"assistant","timestamp":"2026-08-01T10:00:05Z","message":{"content":[{"type":"text","text":"Ready"}]}}
`

const growingClaudeFollowup = `{"type":"user","timestamp":"2026-08-01T10:00:06Z","message":{"content":[{"type":"text","text":"Read the contract"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:00:10Z","message":{"usage":{"input_tokens":3,"output_tokens":2},"content":[{"type":"text","text":"Working on it"}]}}
`

const growingClaudeCall = `{"type":"assistant","timestamp":"2026-08-01T10:00:11Z","message":{"usage":{"input_tokens":6,"output_tokens":4},"content":[{"type":"tool_use","id":"read-1","name":"Read","input":{"path":"contract"}}]}}
`

const growingClaudeTail = `{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":[{"type":"text","text":"Stop reading"},{"type":"tool_result","tool_use_id":"read-1","is_error":true,"content":"rejected"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:05:30Z","message":{"usage":{"input_tokens":5,"output_tokens":3},"content":[{"type":"text","text":"Stopped"}]}}
`

const lateClaudeToolErrorTail = `{"type":"user","timestamp":"2026-08-01T10:05:00Z","message":{"content":"Stop reading"}}
{"type":"user","timestamp":"2026-08-01T10:05:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"read-1","is_error":true,"content":"rejected"}]}}
{"type":"assistant","timestamp":"2026-08-01T10:05:30Z","message":{"usage":{"input_tokens":5,"output_tokens":3},"content":[{"type":"text","text":"Stopped"}]}}
`

func (w *ingestAcceptanceWorld) seedGrowingClaudeTranscript(cowork bool, content string) error {
	if cowork {
		if err := w.seedCoworkSession(); err != nil {
			return err
		}
	} else {
		w.sessionID = claudeAcceptanceSession
		w.fixturePath = filepath.Join(w.home, ".claude", "projects", "-growing", claudeAcceptanceSession+".jsonl")
	}
	return writeFixture(w.fixturePath, content)
}

func (w *ingestAcceptanceWorld) seedOldClaudeEndTime() error {
	if err := w.seedGrowingClaudeTranscript(false, growingClaudePrefix+growingClaudeFollowup+growingClaudeCall+growingClaudeTail); err != nil {
		return err
	}
	if err := w.runIngest(false); err != nil {
		return err
	}
	db, err := w.openDB()
	if err != nil {
		return err
	}
	defer db.Close()
	// Recreate the old stored state without changing the transcript or the file's stamp.
	const oldVersion = "claude-session-v6"
	const partialEnd = "2026-08-01T10:00:05Z"
	if _, err := db.Exec(`UPDATE ingest_file_state
		SET fingerprint = substr(fingerprint, 1, instr(fingerprint, ':parser:') - 1) || ':parser:' || ?1,
		    metadata = json_set(metadata, '$.parser_version', ?1)
		WHERE path = ?2`, oldVersion, w.fixturePath); err != nil {
		return err
	}
	if _, err := db.Exec(`UPDATE sessions SET ended_at = ? WHERE session_id = ?`,
		partialEnd, claudeAcceptanceSession); err != nil {
		return err
	}
	return expectQueryCount(w, `SELECT COUNT(*) FROM sessions WHERE session_id = '`+claudeAcceptanceSession+
		`' AND ended_at = '`+partialEnd+`'`, 1)
}

func (w *ingestAcceptanceWorld) ingestAppendedTail(tail string) error {
	f, err := os.OpenFile(w.fixturePath, os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	_, writeErr := f.WriteString(tail)
	closeErr := f.Close()
	if writeErr != nil {
		return writeErr
	}
	if closeErr != nil {
		return closeErr
	}
	return w.runIngest(false)
}

func (w *ingestAcceptanceWorld) withFreshIngest(check func(*ingestAcceptanceWorld) error) error {
	home, err := acceptanceTempDir("ingest-fresh-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(home)
	fresh := ingestAcceptanceWorld{binary: w.binary, home: home, dbPath: filepath.Join(home, ".roca", "roca.db")}
	result, err := fresh.runCommand("init", "--db-path", fresh.dbPath, "--json")
	if err != nil {
		return err
	}
	if result.code != 0 {
		return fmt.Errorf("initialize fresh home: code %d: %s", result.code, result.stderr)
	}
	transcript, err := os.ReadFile(w.fixturePath)
	if err != nil {
		return err
	}
	if filepath.Base(w.fixturePath) == "audit.jsonl" {
		err = fresh.seedGrowingClaudeTranscript(true, string(transcript))
	} else {
		fresh.sessionID = w.sessionID
		var path string
		if path, err = filepath.Rel(w.home, w.fixturePath); err == nil {
			err = writeFixture(filepath.Join(home, path), string(transcript))
		}
	}
	if err != nil {
		return err
	}
	if err := fresh.runIngest(false); err != nil {
		return err
	}
	return check(&fresh)
}

func (w *ingestAcceptanceWorld) expectRepeatedHistoryMatchesFresh() error {
	const query = `SELECT exchange_number || ' ' || human_timestamp || ' ' || human_text
		FROM exchanges WHERE session_id = 'repeated-history' ORDER BY exchange_number`
	return w.withFreshIngest(func(fresh *ingestAcceptanceWorld) error {
		want, err := fresh.queryStrings(query)
		if err != nil {
			return err
		}
		if expected := []string{"1 2026-08-01T10:00:01Z sigue", "2 2026-08-01T10:00:02Z sigue"}; !slices.Equal(want, expected) {
			return fmt.Errorf("fresh ingest = %q, want %q", want, expected)
		}
		got, err := w.queryStrings(query)
		if err != nil {
			return err
		}
		if !slices.Equal(got, want) {
			return fmt.Errorf("repeated ingests = %q, fresh ingest = %q", got, want)
		}
		return nil
	})
}

func (w *ingestAcceptanceWorld) expectGrowingClaudeMatchesFresh() error {
	return w.withFreshIngest(func(fresh *ingestAcceptanceWorld) error {
		want, err := fresh.growingClaudeSnapshot()
		if err != nil {
			return fmt.Errorf("read fresh ingest: %w", err)
		}
		if expected := (growingClaudeSnapshot{"2026-08-01T10:05:30Z", 5, 1, 1, 9, 6, "rejected"}); want != expected {
			return fmt.Errorf("fresh ingest = %+v, want %+v", want, expected)
		}
		got, err := w.growingClaudeSnapshot()
		if err != nil {
			return fmt.Errorf("read repeated ingests: %w", err)
		}
		if got != want {
			return fmt.Errorf("repeated ingests = %+v, fresh ingest = %+v", got, want)
		}
		return nil
	})
}

func (w *ingestAcceptanceWorld) expectGrowingClaudeRetry() error {
	if err := os.WriteFile(w.fixturePath, []byte(growingClaudePrefix+growingClaudeFollowup), 0o600); err != nil {
		return err
	}
	db, err := w.openDB()
	if err != nil {
		return err
	}
	defer db.Close()
	// Keep the catalogue's column names valid and fail only a read of the stored tool.
	if _, err := db.Exec(`ALTER TABLE tool_uses RENAME TO pragma_saved_tool_uses;
		CREATE VIEW tool_uses AS SELECT id, session_id, exchange_number, tool_name,
			tool_params_summary, had_error, error_message,
			abs(-9223372036854775808) AS initiative_type, machine FROM pragma_saved_tool_uses`); err != nil {
		return err
	}
	if err := w.runIngest(false); err != nil {
		return err
	}
	if w.last.code == 0 || !strings.Contains(w.last.stdout, "read the attached tools") {
		return fmt.Errorf("ingest exit %d, want a stored tool read failure: %s%s", w.last.code, w.last.stdout, w.last.stderr)
	}
	if _, err := db.Exec(`DROP VIEW tool_uses;
		ALTER TABLE pragma_saved_tool_uses RENAME TO tool_uses`); err != nil {
		return err
	}
	if err := w.runIngest(false); err != nil {
		return err
	}
	skipped, failures, _, err := w.reportFileCounts()
	if err != nil {
		return err
	}
	if w.last.code != 0 || skipped != 0 || failures != 0 {
		return fmt.Errorf("ingest retry exit %d, skipped files %d, errors %d", w.last.code, skipped, failures)
	}
	got, err := w.growingClaudeSnapshot()
	if err != nil {
		return err
	}
	if got.tools != 1 || got.hadError != 0 || got.tokensIn != 9 || got.tokensOut != 6 {
		return fmt.Errorf("ingest retry lost the recorded call or its tokens: %+v", got)
	}
	return nil
}

type growingClaudeSnapshot struct {
	endedAt                   string
	duration, tools, hadError int
	tokensIn, tokensOut       int
	errorMessage              string
}

func (w *ingestAcceptanceWorld) growingClaudeSnapshot() (growingClaudeSnapshot, error) {
	var snapshot growingClaudeSnapshot
	db, err := sql.Open("sqlite", "file:"+w.corpusPath()+"?mode=ro")
	if err != nil {
		return snapshot, err
	}
	defer db.Close()
	err = db.QueryRow(`SELECT s.ended_at, s.duration_minutes,
		(SELECT COUNT(*) FROM tool_uses t WHERE t.session_id = s.session_id),
		COALESCE(t.had_error, -1), e.tokens_in, e.tokens_out, COALESCE(t.error_message, '')
		FROM sessions s JOIN exchanges e ON e.session_id = s.session_id
		LEFT JOIN tool_uses t ON t.session_id = s.session_id
			AND t.exchange_number = e.exchange_number AND t.tool_name = 'Read'
		WHERE s.session_id = ? AND e.exchange_number = 2`, w.sessionID).
		Scan(&snapshot.endedAt, &snapshot.duration, &snapshot.tools, &snapshot.hadError,
			&snapshot.tokensIn, &snapshot.tokensOut, &snapshot.errorMessage)
	return snapshot, err
}

func copyAnthropicExportFixture(target string) error {
	return copyExportFixture(target, "anthropic-export",
		[]string{"conversations.json", "memories.json"})
}

func copyOpenAIExportFixture(target, fixtureName string) error {
	fixture := filepath.Join("..", "..", "internal", "ingest", "testdata", fixtureName)
	entries, err := os.ReadDir(fixture)
	if err != nil {
		return err
	}
	var names []string
	for _, entry := range entries {
		if !entry.Type().IsRegular() {
			continue
		}
		names = append(names, entry.Name())
	}
	return copyExportFixture(target, fixtureName, names)
}

func copyExportTree(target, fixtureName string) error {
	fixture := filepath.Join("..", "..", "internal", "ingest", "testdata", fixtureName)
	return filepath.WalkDir(fixture, func(path string, entry os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(fixture, path)
		if err != nil {
			return err
		}
		if entry.IsDir() {
			return os.MkdirAll(filepath.Join(target, rel), 0o700)
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		return writeFixture(filepath.Join(target, rel), string(raw))
	})
}

func copyExportFixture(target, fixtureName string, names []string) error {
	fixture := filepath.Join("..", "..", "internal", "ingest", "testdata", fixtureName)
	for _, name := range names {
		raw, err := os.ReadFile(filepath.Join(fixture, name))
		if err != nil {
			return err
		}
		if err := writeFixture(filepath.Join(target, name), string(raw)); err != nil {
			return err
		}
	}
	return nil
}

func expectQueryCount(w *ingestAcceptanceWorld, query string, want int) error {
	got, err := w.queryInt(query)
	if err != nil {
		return err
	}
	if got != want {
		return fmt.Errorf("query %q returned %d, want %d", query, got, want)
	}
	return nil
}

func (w *ingestAcceptanceWorld) expectDelta(want map[string]int) error {
	delta, ok := w.last.doc["delta"].(map[string]any)
	if !ok {
		return fmt.Errorf("delta is not an object: %v", w.last.doc)
	}
	for _, key := range []string{"memories", "sessions", "exchanges", "thinking_blocks", "tool_uses"} {
		// An unchecked assertion here panicked inside the step, which reads as a
		// broken harness rather than the report field that is missing.
		number, ok := delta[key].(float64)
		if !ok {
			return fmt.Errorf("delta.%s is missing or not a number: %v", key, delta[key])
		}
		if got, expected := int(number), want[key]; got != expected {
			return fmt.Errorf("delta.%s=%d, want %d", key, got, expected)
		}
	}
	return nil
}
