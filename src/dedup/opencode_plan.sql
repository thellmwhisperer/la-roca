-- Only local keys, one unambiguous native partner, matching creation time.
CREATE TEMP TABLE oc_pair(old TEXT PRIMARY KEY, keep TEXT NOT NULL UNIQUE);
INSERT INTO oc_pair
SELECT a.session_id, b.session_id
FROM sessions a JOIN sessions b
  ON b.session_id='opencode:'||json_extract(a.metadata,'$.native_session_id')
WHERE a.source_agent='opencode' AND b.source_agent='opencode'
 AND a.session_id GLOB 'opencode:?*' AND a.session_id<>b.session_id
 AND a.started_at=b.started_at AND a.started_at<>''
 AND b.session_id='opencode:'||json_extract(b.metadata,'$.native_session_id')
 AND length(a.session_id)=length(b.session_id)
 AND substr(a.session_id,1,length(a.session_id)-1)=substr(b.session_id,1,length(b.session_id)-1);

CREATE TEMP TABLE oc_scope(sid TEXT PRIMARY KEY);
INSERT INTO oc_scope SELECT old FROM oc_pair UNION ALL SELECT keep FROM oc_pair;
CREATE TEMP TABLE oc_msg(sid TEXT, mid TEXT, num INTEGER NOT NULL,
 PRIMARY KEY(sid,mid), UNIQUE(sid,num)) WITHOUT ROWID;
INSERT INTO oc_msg
SELECT p.sid,j.key,j.value FROM oc_scope p JOIN sessions s ON s.session_id=p.sid,
 json_each(s.metadata,'$.opencode.source_exchange_ids') j;

-- Exchange numbers are local to a session. Only native message keys bridge copies.
CREATE TEMP TABLE oc_turn(old TEXT, num INTEGER, keep TEXT NOT NULL, dest INTEGER NOT NULL,
 target INTEGER, PRIMARY KEY(old,num), UNIQUE(keep,dest)) WITHOUT ROWID;
INSERT INTO oc_turn
SELECT p.old,o.num,p.keep,n.num,e.id FROM oc_pair p
JOIN oc_msg o ON o.sid=p.old JOIN oc_msg n ON n.sid=p.keep AND n.mid=o.mid
JOIN exchanges e ON e.session_id=p.keep AND e.exchange_number=n.num;
-- Append historical combined turns without reusing, renumbering or inventing native keys.
WITH maxima AS MATERIALIZED (
 SELECT p.old,max(e.exchange_number) AS last FROM oc_pair p
 JOIN exchanges e ON e.session_id=p.keep GROUP BY p.old
)
INSERT INTO oc_turn
SELECT p.old,e.exchange_number,p.keep,m.last+row_number() OVER
 (PARTITION BY p.old ORDER BY e.exchange_number,e.id),NULL
FROM oc_pair p JOIN maxima m USING(old) JOIN exchanges e ON e.session_id=p.old
LEFT JOIN oc_msg k ON k.sid=p.old AND k.num=e.exchange_number WHERE k.mid IS NULL;

CREATE TEMP TABLE oc_x(id INTEGER PRIMARY KEY, target INTEGER, keep TEXT NOT NULL, dest INTEGER NOT NULL);
INSERT INTO oc_x
SELECT e.id,t.target,t.keep,t.dest FROM oc_turn t JOIN exchanges e
 ON e.session_id=t.old AND e.exchange_number=t.num;
CREATE INDEX oc_x_target ON oc_x(target);

CREATE TEMP TABLE oc_b(id INTEGER PRIMARY KEY,target INTEGER,keep TEXT NOT NULL,dest INTEGER NOT NULL);
INSERT INTO oc_b
SELECT a.id,b.id,t.keep,t.dest FROM oc_turn t JOIN thinking_blocks a
 ON a.session_id=t.old AND a.exchange_number=t.num
LEFT JOIN thinking_blocks b ON b.session_id=t.keep AND b.exchange_number=t.dest
 AND b.full_text IS a.full_text;

CREATE TEMP TABLE oc_t(id INTEGER PRIMARY KEY,target INTEGER,keep TEXT NOT NULL,dest INTEGER NOT NULL);
INSERT INTO oc_t
SELECT a.id,(SELECT min(b.id) FROM tool_uses b
 WHERE b.session_id=t.keep AND b.exchange_number=t.dest AND b.tool_name IS a.tool_name
 AND b.had_error IS a.had_error AND b.initiative_type IS a.initiative_type
 AND (a.tool_params_summary IS b.tool_params_summary OR
 (length(a.tool_params_summary)=500 AND a.tool_params_summary=substr(b.tool_params_summary,1,500)))
 AND (a.error_message IS b.error_message OR
 (length(a.error_message)=1000 AND a.error_message=substr(b.error_message,1,1000)))),
 t.keep,t.dest FROM oc_turn t JOIN tool_uses a
 ON a.session_id=t.old AND a.exchange_number=t.num;

CREATE INDEX oc_x_keep ON oc_x(keep,target);
CREATE INDEX oc_b_keep ON oc_b(keep,target);
CREATE INDEX oc_t_keep ON oc_t(keep,target);
CREATE TEMP TABLE oc_counts AS
SELECT p.old,p.keep,
 (SELECT count(*) FROM exchanges WHERE session_id=p.old) AS old_x,
 (SELECT count(*) FROM exchanges WHERE session_id=p.keep) AS keep_x,
 (SELECT count(*) FROM thinking_blocks WHERE session_id=p.old) AS old_b,
 (SELECT count(*) FROM thinking_blocks WHERE session_id=p.keep) AS keep_b,
 (SELECT count(*) FROM tool_uses WHERE session_id=p.old) AS old_t,
 (SELECT count(*) FROM tool_uses WHERE session_id=p.keep) AS keep_t,
 (SELECT count(*) FROM oc_x WHERE keep=p.keep AND target IS NULL) AS add_x,
 (SELECT count(*) FROM oc_b WHERE keep=p.keep AND target IS NULL) AS add_b,
 (SELECT count(*) FROM oc_t WHERE keep=p.keep AND target IS NULL) AS add_t
FROM oc_pair p;
