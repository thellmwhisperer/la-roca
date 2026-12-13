CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT);
CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT,
	              directory TEXT, version TEXT, time_created INTEGER, time_updated INTEGER, agent TEXT);
CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT,
	              time_created INTEGER, time_updated INTEGER, data TEXT);
CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT,
	              time_created INTEGER, time_updated INTEGER, data TEXT);
INSERT INTO project VALUES ('pr1', '/w/demo');
INSERT INTO session VALUES ('oc1','pr1',NULL,'/w/demo', '1.0', 1785542400000, 1785542520000, 'build');
INSERT INTO message VALUES ('m1','oc1',1785542400000,1785542400000,
	              '{"role":"user","time":{"created":1785542400000}}');
INSERT INTO message VALUES ('m2','oc1',1785542401000,1785542402000,
	              '{"role":"assistant","parentID":"m1","time":{"created":1785542401000,"completed":1785542402000},
	                "modelID":"fixture-opencode-model","providerID":"fixture-opencode-provider","cost":0.5,
	                "tokens":{"input":40,"output":11,"reasoning":6,"cache":{"read":2,"write":1}}}');
INSERT INTO part VALUES ('p1','m1','oc1',1785542400000,1785542400000,
	              '{"type":"text","text":"what remains in the fixture"}');
INSERT INTO part VALUES ('p2','m2','oc1',1785542401500,1785542402000,
	              '{"type":"text","text":"the verification"}');
INSERT INTO part VALUES ('p3','m2','oc1',1785542401600,1785542402000,
	              '{"type":"reasoning","text":"measurement remains"}');
INSERT INTO part VALUES ('p4','m2','oc1',1785542401700,1785542402000,
	              '{"type":"tool","tool":"bash","state":{"status":"completed"}}');
