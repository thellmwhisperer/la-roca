UPDATE exchanges SET human_text = 'different human question' WHERE session_id = 'ddddddddddddddddddddddddddddddddddd1';
UPDATE exchanges SET agent_text = 'sapphire ans' WHERE session_id = 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee0';
UPDATE exchanges SET exchange_number = 2 WHERE session_id = 'fffffffffffffffffffffffffffffffffff1';
UPDATE sessions SET title = 'different title' WHERE session_id = 'ggggggggggggggggggggggggggggggggggg1';
UPDATE sessions SET started_at = '2026-01-02' WHERE session_id = 'hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh1';
UPDATE exchanges SET human_text = NULL WHERE session_id = 'jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj0';
UPDATE exchanges SET human_text = '' WHERE session_id = 'jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj1';
UPDATE exchanges SET agent_text = 'sapphire answer with extra text', agent_timestamp = '2026-01-09T10:00:00Z'
		WHERE session_id IN ('iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii1', 'iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii2');
UPDATE thinking_blocks SET full_text = 'iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii2' WHERE session_id IN ('iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii1', 'iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii2');
UPDATE tool_uses SET tool_name = 'iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii2' WHERE session_id IN ('iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii1', 'iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii2');
UPDATE exchanges SET exchange_number = NULL, human_text = '', agent_text = 'sapphire subagent answer continued' WHERE session_id = 'lllllllllllllllllllllllllllllllllll0' AND exchange_number = 1;
UPDATE exchanges SET exchange_number = 21, agent_text = 'subagent answer' WHERE session_id = 'lllllllllllllllllllllllllllllllllll1' AND exchange_number = 1;
UPDATE exchanges SET exchange_number = NULL WHERE session_id = 'lllllllllllllllllllllllllllllllllll1' AND exchange_number = 2;
INSERT INTO sessions(session_id, source_agent, started_at, title, metadata) VALUES
		('opencode:ses_aaaaaaaaaaaaaaaaaaaaaaaaa0', 'opencode', '2026-01-01', 'OpenCode siblings', '{"copy":0}'),
		('opencode:ses_aaaaaaaaaaaaaaaaaaaaaaaaa1', 'opencode', '2026-01-01', 'OpenCode siblings', '{"copy":1}'),
		('opencode:ses_aaaaaaaaaaaaaaaaaaaaaaaaa2', 'pi', '2026-01-01', 'OpenCode siblings', '{"copy":2}');
INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text) VALUES
		('opencode:ses_aaaaaaaaaaaaaaaaaaaaaaaaa0', 1, 'sapphire question', 'sapphire answer'), ('opencode:ses_aaaaaaaaaaaaaaaaaaaaaaaaa1', 1, 'sapphire question', 'sapphire ans');
INSERT INTO sessions(session_id, started_at, title, metadata) VALUES ('short0', '2026-01-01', 'short', '{"copy":0}'), ('short1', '2026-01-01', 'short', '{"copy":1}');
INSERT INTO memories(layer, content, origin, source_session) VALUES ('discovery', 'retained reference', 'agent', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb1');
