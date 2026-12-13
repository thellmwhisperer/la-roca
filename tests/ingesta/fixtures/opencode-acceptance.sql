CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT);
CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT, directory TEXT, version TEXT, time_created INTEGER, time_updated INTEGER, agent TEXT);
CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
CREATE TABLE todo (session_id TEXT, content TEXT, status TEXT, priority TEXT,
		   position INTEGER, time_created INTEGER, time_updated INTEGER,
		   PRIMARY KEY (session_id, position));
CREATE TABLE event (id TEXT PRIMARY KEY, aggregate_id TEXT, seq INTEGER,
		   type TEXT, data TEXT);
INSERT INTO project VALUES ('project-1', '@cwd@');
INSERT INTO session VALUES ('opencode-acceptance-session','project-1',NULL,'@cwd@','1',1785542400000,1785542460000,'build');
INSERT INTO message VALUES ('m1','opencode-acceptance-session',1785542400000,1785542400000,'{"role":"user","time":{"created":1785542400000}}');
INSERT INTO message VALUES ('m2','opencode-acceptance-session',1785542401000,1785542402000,'{"role":"assistant","parentID":"m1","time":{"created":1785542401000,"completed":1785542402000},"modelID":"synthetic-opencode-a"}');
INSERT INTO message VALUES ('m3','opencode-acceptance-session',1785542401500,1785542402000,'{"role":"assistant","parentID":"m1","time":{"created":1785542401500,"completed":1785542402000},"modelID":"synthetic-opencode-b"}');
INSERT INTO part VALUES ('p1','m1','opencode-acceptance-session',1785542400000,1785542400000,'{"type":"text","text":"question"}');
INSERT INTO part VALUES ('p2','m2','opencode-acceptance-session',1785542401000,1785542402000,'{"type":"text","text":"answer"}');
INSERT INTO part VALUES ('p3','m2','opencode-acceptance-session',1785542401100,1785542401100,'{"type":"reasoning","text":"synthetic reasoning"}');
INSERT INTO part VALUES ('p4','m2','opencode-acceptance-session',1785542401200,1785542401200,'{"type":"tool","tool":"read","state":{"status":"completed","input":{"filePath":"synthetic.txt"}}}');
INSERT INTO part VALUES ('p5','m2','opencode-acceptance-session',1785542401300,1785542401300,'{"type":"patch","hash":"synthetic-hash","files":["synthetic.txt"]}');
INSERT INTO part VALUES ('p6','m2','opencode-acceptance-session',1785542401400,1785542401400,'{"type":"step-start","snapshot":"OPENCODE-TELEMETRY-SENTINEL"}');
INSERT INTO part VALUES ('p7','m3','opencode-acceptance-session',1785542401500,1785542402000,'{"type":"text","text":"second answer"}');
INSERT INTO todo VALUES ('opencode-acceptance-session','synthetic task','pending','high',0,1785542400000,1785542401000);
INSERT INTO event VALUES ('event-1','opencode-acceptance-session',1,'telemetry','{"payload":"OPENCODE-EVENT-SENTINEL"}');
