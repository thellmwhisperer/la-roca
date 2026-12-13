CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT, model TEXT, cwd TEXT,
	              title TEXT, started_at REAL, ended_at REAL, end_reason TEXT,
	              message_count INTEGER, tool_call_count INTEGER, input_tokens INTEGER,
	              output_tokens INTEGER, reasoning_tokens INTEGER, actual_cost_usd REAL,
	              billing_provider TEXT);
CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT,
	              content TEXT, reasoning_content TEXT, tool_calls TEXT, tool_name TEXT,
	              timestamp REAL, active INTEGER, finish_reason TEXT);
INSERT INTO sessions VALUES ('h1','tui','test-model','/w/demo','a session',
	              1785542400, 1785542700, 'stop', 4, 1, 120, 33, 8, 0.75, 'fixture-hermes-provider');
INSERT INTO messages VALUES (1,'h1','user','how many sources does it ingest',NULL,NULL,NULL,1785542400,1,NULL);
INSERT INTO messages VALUES (2,'h1','assistant','nine','we have to count',
	              '[{"function":{"name":"grep","arguments":"{\"pattern\":\"source\"}"}}]',NULL,1785542401,1,'stop');
INSERT INTO messages VALUES (3,'h1','tool','{"ok":true}',NULL,NULL,'grep',1785542402,1,NULL);
INSERT INTO sessions VALUES ('h2','tui','test-model','/w/demo','live',
	              1785542800, NULL, NULL, 1, 0, 10, 1, 0, NULL, 'fixture-hermes-provider');
INSERT INTO messages VALUES (4,'h2','user','in progress',NULL,NULL,NULL,1785542800,1,NULL);
