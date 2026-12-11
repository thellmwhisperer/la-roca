package ingest

import (
	"path/filepath"
	"testing"

	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

func TestOrphanSiblingFoldEveryAgent(t *testing.T) {
	for _, tc := range []struct {
		name, agent  string
		machine      any
		orphanAnswer string
		keepOrphan   bool
	}{
		{name: "opencode", agent: "opencode"},
		{name: "claude-code", agent: "claude-code"},
		{name: "pi", agent: "pi"},
		{name: "older machine name", agent: "opencode", machine: "previous-host"},
		{name: "hermes tool placeholder", agent: "hermes", orphanAnswer: "[tool use]"},
		{name: "hermes thinking placeholder", agent: "hermes", orphanAnswer: "[thinking only]"},
		{name: "hermes extra answer", agent: "hermes", orphanAnswer: "[tool use]\nA real answer", keepOrphan: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			w := &world{home: t.TempDir()}
			roots := ResolveRoots(Environment{Home: w.home, GOOS: "darwin", Hostname: "current-host"}, Settings{})
			var id, start, human, answer string
			var exchanges []parsers.Exchange
			switch tc.agent {
			case "opencode":
				roots.OpenCodeDB = syntheticOpenCodeContent(t)
				id, start = "opencode:synthetic-opencode-session", parsers.ISOFromEpochMS(1785542400000)
				human, answer = "map the synthetic beacon", "the beacon is mapped"
				exchanges = readSyntheticDatabase(t, roots.OpenCodeDB, ReadOpenCode).Sessions[0].Exchanges
			case "claude-code":
				claudeSessionFixture(t, w, roots, "/synthetic/demo")
				id, start = cwdFixtureSessionID, "2026-08-01T10:00:00Z"
				human, answer = "question", "answer"
			case "pi":
				w.write(t, filepath.Join(roots.PiSessions, "session.jsonl"), `{"type":"session","version":3,"id":"pi-1","cwd":"/synthetic/demo","timestamp":"2026-08-01T13:00:00Z"}
{"id":"p1","parentId":null,"type":"message","timestamp":"2026-08-01T13:00:00Z","message":{"role":"user","content":"question"}}
{"id":"p2","parentId":"p1","type":"message","timestamp":"2026-08-01T13:00:02Z","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"answer"}]}}
`)
				id, start = "pi:pi-1", "2026-08-01T13:00:00Z"
				human, answer = "question", "answer"
			case "hermes":
				const epoch = 1785542400
				id, start, human = "hermes-fixture-session-20260801-009", parsers.ISOFromEpochSeconds(epoch), "question"
				source := openSynthetic(t, roots.HermesDB)
				t.Cleanup(func() { source.Close() })
				exec(t, source, `CREATE TABLE sessions (id TEXT PRIMARY KEY, started_at REAL, ended_at REAL);
					CREATE TABLE messages (session_id TEXT, role TEXT, content TEXT, timestamp REAL)`)
				exec(t, source, `INSERT INTO sessions VALUES (?, ?, ?)`, id, epoch, epoch+60)
				exec(t, source, `INSERT INTO messages VALUES (?, 'user', ?, ?)`, id, human, epoch)
			}
			if exchanges == nil {
				exchanges = []parsers.Exchange{{HumanText: human, AgentText: answer}}
			}
			orphanAnswer := answer
			if tc.orphanAnswer != "" {
				orphanAnswer = tc.orphanAnswer
			}
			orphan := id[:len(id)-1] + "0"
			db := rocaDatabase(t)
			exec(t, db.SQL(), `INSERT INTO sessions (session_id, source_agent, started_at, machine) VALUES (?, ?, ?, ?)`, orphan, tc.agent, start, tc.machine)
			exec(t, db.SQL(), `INSERT INTO exchanges (session_id, exchange_number, human_text, agent_text)
				VALUES (?, 2, ?, ?)`, orphan, human, orphanAnswer)
			for pass := 1; pass <= 2; pass++ {
				if result := runIngestOn(t, db, roots); result.Errors != 0 {
					t.Fatalf("ingest %d: %+v", pass, result.ErrorDetails)
				}
				if tc.keepOrphan {
					if count := countRows(t, db.SQL(), "sessions"); count != 2 {
						t.Fatalf("ingest %d: sessions = %d, want 2", pass, count)
					}
					var saved string
					if err := db.SQL().QueryRow(`SELECT agent_text FROM exchanges WHERE session_id = ?`, orphan).Scan(&saved); err != nil || saved != orphanAnswer {
						t.Fatalf("ingest %d: orphan answer = %q, want %q: %v", pass, saved, orphanAnswer, err)
					}
					continue
				}
				var kept string
				if count := countRows(t, db.SQL(), "sessions"); count != 1 {
					t.Fatalf("ingest %d: sessions = %d, want 1", pass, count)
				}
				if err := db.SQL().QueryRow(`SELECT session_id FROM sessions`).Scan(&kept); err != nil || kept != id {
					t.Fatalf("ingest %d: session = %q, want %q: %v", pass, kept, id, err)
				}
				if count := countRows(t, db.SQL(), "exchanges"); count != len(exchanges) {
					t.Fatalf("ingest %d: exchanges = %d, want %d", pass, count, len(exchanges))
				}
				for _, exchange := range exchanges {
					var count int
					if err := db.SQL().QueryRow(`SELECT count(*) FROM exchanges WHERE session_id = ?
						AND COALESCE(human_text, '') = ? AND COALESCE(agent_text, '') = ?`, id, exchange.HumanText, exchange.AgentText).Scan(&count); err != nil || count != 1 {
						t.Fatalf("ingest %d: %d rows with source exchange %q / %q, want 1: %v", pass, count, exchange.HumanText, exchange.AgentText, err)
					}
				}
				if err := db.SQL().QueryRow(`SELECT canonical_id FROM session_id_remaps WHERE old_id = ?`, orphan).Scan(&kept); err != nil || kept != id {
					t.Fatalf("ingest %d: orphan remapped to %q, want %q: %v", pass, kept, id, err)
				}
			}
		})
	}
}
