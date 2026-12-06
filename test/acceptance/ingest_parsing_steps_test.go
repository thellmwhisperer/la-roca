//go:build acceptance

package acceptance

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/cucumber/godog"
)

const instructionSentinel = "instruction sentinel must never enter memory"

func registerIngestParsingSteps(ctx *godog.ScenarioContext, w *ingestAcceptanceWorld) {
	ctx.Given(`^a Claude session with reasoning and a tool call is ready to ingest$`, func() error {
		return w.seedClaudeSession("parsing", 1, true, "")
	})
	ctx.Given(`^a "([^"]*)" memory file with durable content is ready to ingest$`, w.seedMemoryFile)
	ctx.Given(`^a Codex session is ready to ingest$`, func() error { return w.seedCodexSession("") })
	ctx.Given(`^an OpenCode session with message content and telemetry is ready to ingest$`,
		w.seedOpenCodeSession)
	ctx.Given(`^a ZCode desktop session is ready to ingest$`, w.seedZCodeSession)
	ctx.Given(`^an Antigravity transcript in "([^"]*)" is ready to ingest$`, w.seedAntigravityTranscript)
	ctx.When(`^a second Antigravity turn is appended with "([^"]*)" and I run ingest again$`, w.appendAntigravityTurn)
	ctx.Given(`^the Antigravity root keeps the conversation's "([^"]*)"$`, w.seedAntigravityMetadata)
	ctx.Then(`^the dry-run detects Antigravity and reports one transcript$`, w.expectAntigravityDryRun)
	ctx.Then(`^the Antigravity session is titled "(.*)" in project "([^"]*)"$`, func(title, project string) error {
		got, err := w.queryInt(`SELECT COUNT(*) FROM sessions
			WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND title = ? AND COALESCE(project, '') = ?`, title, project)
		if err == nil && got != 1 {
			err = fmt.Errorf("Antigravity session is not titled %q in project %q", title, project)
		}
		return err
	})
	ctx.Then(`^the Antigravity exchange has its visible text, tools, thinking and provenance$`, w.expectAntigravityExchange)
	ctx.Then(`^the second Antigravity exchange has the appended text$`, func() error {
		return expectQueryCount(w, `SELECT COUNT(*) FROM exchanges
			WHERE session_id = 'antigravity:synthetic-antigravity-session' AND exchange_number = 2
			AND human_text = 'Chart the invented moon.'
			AND agent_text = 'I will check the chart.' || char(10) || 'The moon is cobalt.'
			AND human_timestamp = '2026-08-01T00:01:00Z' AND agent_timestamp = '2026-08-01T00:01:02Z'
			AND tokens_in IS NULL AND tokens_out IS NULL`, 1)
	})
	ctx.Given(`^a markdown memory with declared metadata is ready to ingest$`, func() error {
		workspace := filepath.Join(w.home, "workspace")
		if err := w.writeConfig(workspace); err != nil {
			return err
		}
		path := filepath.Join(w.home, ".claude", "projects", encodeAgentPath(filepath.Join(workspace, "metadata")), "memory", "declared.md")
		return writeFixture(path, "---\nname: declared-name\ntype: feedback\ndescription: declared-description\n---\nDurable markdown body.\n")
	})
	ctx.Given(`^a malformed Claude session file is ready to ingest$`, w.seedMalformedClaude)
	ctx.Given(`^instruction files and one ordinary session are present$`, w.seedInstructionFiles)
	ctx.When(`^I run ingest$`, func() error { return w.runIngest(false) })
	ctx.Then(`^one session, one exchange, one thinking block and one tool call exist$`, func() error {
		want := map[string]int{"sessions": 1, "exchanges": 1, "thinking_blocks": 1, "tool_uses": 1}
		for table, expected := range want {
			got, err := w.queryInt("SELECT COUNT(*) FROM " + table)
			if err != nil {
				return err
			}
			if got != expected {
				return fmt.Errorf("%s=%d, want %d", table, got, expected)
			}
		}
		return nil
	})
	ctx.Then(`^one memory from "([^"]*)" exists$`, func(family string) error {
		pattern := family
		if family == "claude" {
			pattern = "claude%"
		}
		got, err := w.queryInt("SELECT COUNT(*) FROM memories WHERE source_agent LIKE ? AND content = 'durable family memory'", pattern)
		if err != nil {
			return err
		}
		if got != 1 {
			return fmt.Errorf("%s durable memories=%d, want 1", family, got)
		}
		return nil
	})
	ctx.Then(`^one Codex session and one exchange exist$`, func() error {
		got, err := w.queryInt(`SELECT COUNT(*) FROM sessions s JOIN exchanges e USING (session_id) WHERE s.source_agent = 'codex'`)
		if err != nil {
			return err
		}
		if got != 1 {
			return fmt.Errorf("Codex session/exchange pairs=%d, want 1", got)
		}
		return nil
	})
	ctx.Then(`^every finished OpenCode message and its content exists once$`, func() error {
		checks := []struct {
			query string
			want  int
		}{
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'`, 3},
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND model IN ('synthetic-opencode-a','synthetic-opencode-b')`, 2},
			{`SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND full_text = 'synthetic reasoning'`, 1},
			{`SELECT COUNT(*) FROM tool_uses WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND tool_name = 'read' AND tool_params_summary = '{"filePath":"synthetic.txt"}'`, 1},
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'opencode:opencode-acceptance-session'
			  AND agent_text LIKE '%synthetic-hash%' AND agent_text LIKE '%synthetic.txt%'`, 1},
			{`SELECT json_array_length(json_extract(metadata, '$.todos')) FROM sessions
			  WHERE session_id = 'opencode:opencode-acceptance-session'`, 1},
		}
		for _, check := range checks {
			got, err := w.queryInt(check.query)
			if err != nil {
				return err
			}
			if got != check.want {
				return fmt.Errorf("OpenCode content query returned %d, want %d: %s",
					got, check.want, check.query)
			}
		}
		return nil
	})
	ctx.Then(`^the OpenCode report names its message coverage$`, func() error {
		seen, err := ingestJSONNumber(w.last.doc, "message_coverage", "opencode", "seen")
		if err != nil {
			return err
		}
		converted, err := ingestJSONNumber(w.last.doc, "message_coverage", "opencode", "converted")
		if err != nil {
			return err
		}
		if seen != 3 || converted != 3 {
			return fmt.Errorf("OpenCode coverage seen/converted=%d/%d, want 3/3", seen, converted)
		}
		return nil
	})
	ctx.Then(`^no OpenCode telemetry entered the corpus$`, func() error {
		got, err := w.queryInt(`SELECT
			(SELECT COUNT(*) FROM exchanges WHERE COALESCE(human_text,'') LIKE '%OPENCODE-%-SENTINEL%'
			 OR COALESCE(agent_text,'') LIKE '%OPENCODE-%-SENTINEL%') +
			(SELECT COUNT(*) FROM thinking_blocks WHERE COALESCE(full_text,'') LIKE '%OPENCODE-%-SENTINEL%') +
			(SELECT COUNT(*) FROM tool_uses WHERE COALESCE(tool_params_summary,'') LIKE '%OPENCODE-%-SENTINEL%')`)
		if err != nil {
			return err
		}
		if got != 0 {
			return fmt.Errorf("OpenCode telemetry rows=%d, want zero", got)
		}
		return nil
	})
	ctx.Then(`^the ZCode session and every exchange carry their recorded provenance$`, func() error {
		checks := []struct {
			query string
			want  int
		}{
			{`SELECT COUNT(*) FROM sessions WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND source_agent = 'zcode' AND source_surface = 'ZCode'`, 1},
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'`, 2},
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND model = 'synthetic-zcode-model' AND provider = 'synthetic-zcode-provider'`, 2},
			{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND ((human_text IS NOT NULL AND human_timestamp IS NOT NULL)
			    OR (agent_text IS NOT NULL AND agent_timestamp IS NOT NULL))`, 2},
			{`SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'zcode:zcode-acceptance-session'`, 1},
			{`SELECT COUNT(*) FROM tool_uses WHERE session_id = 'zcode:zcode-acceptance-session'
			  AND tool_name = 'Read'`, 1},
			{`SELECT COUNT(*) FROM ingest_file_state WHERE source_agent = 'zcode'
			  AND source_kind = 'zcode_database'`, 1},
			{`SELECT COUNT(*) FROM exchanges WHERE COALESCE(human_text, '')
			  LIKE '%ZCODE-HIDDEN-ACCEPTANCE-SENTINEL%'`, 0},
		}
		for _, check := range checks {
			got, err := w.queryInt(check.query)
			if err != nil {
				return err
			}
			if got != check.want {
				return fmt.Errorf("ZCode content query returned %d, want %d: %s",
					got, check.want, check.query)
			}
		}
		return nil
	})
	ctx.Then(`^its content and declared metadata exist on one memory$`, func() error {
		got, err := w.queryInt(`SELECT COUNT(*) FROM memories WHERE content = 'Durable markdown body.' AND layer = 'feedback' AND json_extract(metadata, '$.memory_name') = 'declared-name' AND json_extract(metadata, '$.memory_description') = 'declared-description'`)
		if err != nil {
			return err
		}
		if got != 1 {
			return fmt.Errorf("markdown memories with declared metadata=%d, want 1", got)
		}
		return nil
	})
	ctx.Then(`^the command succeeds and counts one malformed file$`, func() error {
		errors, err := ingestJSONNumber(w.last.doc, "errors")
		if err != nil {
			return err
		}
		details, _ := w.last.doc["error_details"].([]any)
		if w.last.code != 0 || errors != 1 || len(details) != 1 {
			return fmt.Errorf("code=%d errors=%d details=%d: %s", w.last.code, errors, len(details), w.last.stderr)
		}
		return nil
	})
	ctx.Then(`^no instruction file is recorded as content or ingest state$`, func() error {
		memories, err := w.queryInt("SELECT COUNT(*) FROM memories WHERE content LIKE ?", "%"+instructionSentinel+"%")
		if err != nil {
			return err
		}
		states, err := w.queryInt("SELECT COUNT(*) FROM ingest_file_state WHERE path LIKE '%CLAUDE.md' OR path LIKE '%AGENTS.md'")
		if err != nil {
			return err
		}
		if memories != 0 || states != 0 {
			return fmt.Errorf("instruction memories=%d ingest states=%d, want zero", memories, states)
		}
		return nil
	})
}

func (w *ingestAcceptanceWorld) seedAntigravityTranscript(root string) error {
	const name = "transcript_full.jsonl"
	transcript, err := os.ReadFile(filepath.Join("..", "..", "pkg", "parsers", "testdata", "conformance", "antigravity-session", name))
	if err != nil {
		return err
	}
	w.fixturePath = filepath.Join(w.home, ".gemini", root, "brain",
		"synthetic-antigravity-session", ".system_generated", "logs", name)
	return writeFixture(w.fixturePath, string(transcript))
}

func (w *ingestAcceptanceWorld) seedAntigravityMetadata(metadata string) error {
	root := filepath.Dir(filepath.Dir(filepath.Dir(filepath.Dir(filepath.Dir(w.fixturePath)))))
	db, err := openFixtureDB(filepath.Join(root, "conversation_summaries.db"))
	if err != nil {
		return err
	}
	defer db.Close()
	statements := []struct {
		query string
		args  []any
	}{
		{`CREATE TABLE conversation_summaries (conversation_id text PRIMARY KEY,
		   title text NOT NULL DEFAULT "", preview text NOT NULL DEFAULT "",
		   workspace_uris text NOT NULL, last_modified_time integer)`, nil},
		{`INSERT INTO conversation_summaries VALUES ('another-conversation', 'Another title',
		   'Another preview', '["file:///elsewhere/another-project"]', 1)`, nil},
	}
	switch metadata {
	case "summary":
		statements = append(statements, struct {
			query string
			args  []any
		}{`INSERT INTO conversation_summaries VALUES ('synthetic-antigravity-session', '',
		   'Chart the invented moon.', ?, 2)`,
			[]any{`["file://` + filepath.ToSlash(filepath.Join(w.home, "workspace", "moon-atlas")) + `"]`}})
	case "annotation":
		if err := writeFixture(filepath.Join(root, "annotations", "synthetic-antigravity-session.pbtxt"),
			`title:"Invented \"Moon\" Chart" last_user_view_time:{seconds:1795400967 nanos:337000000}`+"\n"); err != nil {
			return err
		}
	default:
		return fmt.Errorf("unknown Antigravity metadata %q", metadata)
	}
	return execFixtureSQL(db, statements)
}

func (w *ingestAcceptanceWorld) appendAntigravityTurn(boundary string) error {
	file, err := os.OpenFile(w.fixturePath, os.O_WRONLY|os.O_APPEND, 0)
	if err != nil {
		return err
	}
	var preface string
	if boundary == "system note" {
		preface = `{"type":"SYSTEM_MESSAGE","content":"Synthetic system notice.","created_at":"2026-08-01T00:00:59Z"}` + "\n"
	}
	_, err = file.WriteString(preface + `{"type":"USER_INPUT","content":"<USER_REQUEST>Chart the invented moon.</USER_REQUEST>","created_at":"2026-08-01T00:01:00Z"}
{malformed transcript step}
{"type":"PLANNER_RESPONSE","content":"I will check the chart.\nThe moon is cobalt.","created_at":"2026-08-01T00:01:02Z"}
`)
	if err := errors.Join(err, file.Close()); err != nil {
		return err
	}
	return w.runIngest(false)
}

func (w *ingestAcceptanceWorld) expectAntigravityDryRun() error {
	if w.last.code != 0 || !strings.Contains(w.last.stdout, "agents detected: antigravity ·") {
		return fmt.Errorf("dry-run did not detect Antigravity:\n%s%s", w.last.stdout, w.last.stderr)
	}
	line, err := agentSourceLine(w.last.stdout, "antigravity")
	if err != nil {
		return err
	}
	if !strings.Contains(line, "1 file seen · 1 parsed") {
		return fmt.Errorf("unexpected Antigravity source row: %s", line)
	}
	return nil
}

func (w *ingestAcceptanceWorld) expectAntigravityExchange() error {
	checks := []struct {
		query string
		want  int
	}{
		{`SELECT COUNT(*) FROM sessions`, 1},
		{`SELECT COUNT(*) FROM sessions WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND source_agent = 'antigravity' AND source_surface = 'Antigravity'`, 1},
		{`SELECT COUNT(*) FROM exchanges`, 1},
		{`SELECT COUNT(*) FROM exchanges WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND human_text = 'Chart the invented moon.'
			AND agent_text = 'I will check the chart.' || char(10) || 'The moon is cobalt.'
			AND human_timestamp = '2026-08-01T00:00:01Z' AND agent_timestamp = '2026-08-01T00:00:04Z'
			AND model = 'synthetic-gemini' AND tokens_in = 18 AND tokens_out = 8`, 1},
		{`SELECT COUNT(*) FROM thinking_blocks`, 2},
		{`SELECT COUNT(*) FROM thinking_blocks WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND full_text IN ('Check the chart first.', 'Summarize the chart.')`, 2},
		{`SELECT COUNT(*) FROM tool_uses`, 1},
		{`SELECT COUNT(*) FROM tool_uses WHERE session_id = 'antigravity:synthetic-antigravity-session'
			AND exchange_number = 1 AND tool_name = 'read_file' AND tool_params_summary = '{"path":"chart.txt"}'`, 1},
	}
	for _, check := range checks {
		if err := expectQueryCount(w, check.query, check.want); err != nil {
			return err
		}
	}
	return nil
}

func (w *ingestAcceptanceWorld) seedMemoryFile(family string) error {
	switch family {
	case "claude":
		workspace := filepath.Join(w.home, "workspace")
		if err := w.writeConfig(workspace); err != nil {
			return err
		}
		return writeFixture(filepath.Join(w.home, ".claude", "projects", encodeAgentPath(filepath.Join(workspace, "memory-project")), "memory", "durable.md"), "durable family memory\n")
	case "codex":
		return writeFixture(filepath.Join(w.home, ".codex", "memories", "durable.md"), "durable family memory\n")
	default:
		return fmt.Errorf("no memory fixture for family %q", family)
	}
}

func (w *ingestAcceptanceWorld) seedMalformedClaude() error {
	w.sessionID = "99999999-8888-7777-6666-555555555555"
	w.fixturePath = filepath.Join(w.home, ".claude", "projects", "malformed", w.sessionID+".jsonl")
	return writeFixture(w.fixturePath, "this is not json\n{nor is this}\n")
}

func (w *ingestAcceptanceWorld) seedInstructionFiles() error {
	if err := w.seedClaudeSession("instructions", 1, false, ""); err != nil {
		return err
	}
	paths := []string{
		filepath.Join(w.home, ".claude", "CLAUDE.md"),
		filepath.Join(w.home, ".codex", "AGENTS.md"),
		filepath.Join(w.home, "workspace", "instructions", "CLAUDE.md"),
		filepath.Join(w.home, "workspace", "instructions", "AGENTS.md"),
	}
	for _, path := range paths {
		if err := writeFixture(path, "# Instructions\n\n"+instructionSentinel+"\n"); err != nil {
			return err
		}
	}
	return nil
}
