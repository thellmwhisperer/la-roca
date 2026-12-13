-- Prefer the already indexed text. Recover missing tool-only answers and the
-- compaction marker, never overwrite a non-empty transcript with an empty one.
CREATE TEMP TABLE oc_fill AS
 SELECT x.target AS id, max(nullif(a.human_text,'')) AS human,
 max(nullif(a.agent_text,'')) AS agent, max(a.is_after_compaction) AS compacted
 FROM oc_x x JOIN exchanges a USING(id) WHERE x.target IS NOT NULL GROUP BY x.target;
UPDATE exchanges AS e SET
 human_text=CASE WHEN coalesce(e.human_text,'')='' THEN coalesce(f.human,e.human_text) ELSE e.human_text END,
 agent_text=CASE WHEN coalesce(e.agent_text,'')='' THEN coalesce(f.agent,e.agent_text) ELSE e.agent_text END
 FROM oc_fill f WHERE e.id=f.id AND
 ((coalesce(e.agent_text,'')='' AND f.agent IS NOT NULL) OR
  (coalesce(e.human_text,'')='' AND f.human IS NOT NULL));
UPDATE exchanges AS e SET is_after_compaction=1 FROM oc_fill f
 WHERE e.id=f.id AND f.compacted=1 AND coalesce(e.is_after_compaction,0)=0;
UPDATE thinking_blocks AS b SET is_after_compaction=1
 WHERE coalesce(b.is_after_compaction,0)=0 AND id IN
 (SELECT x.target FROM oc_b x JOIN thinking_blocks a ON a.id=x.id WHERE a.is_after_compaction=1);

-- Append unmapped historical exchanges with their own row IDs. Do not change
-- the numeric coordinates of native messages or the original position fields.
UPDATE exchanges AS e SET session_id=x.keep,exchange_number=x.dest
 FROM oc_x x WHERE x.id=e.id AND x.target IS NULL;
UPDATE thinking_blocks AS b SET session_id=x.keep,exchange_number=x.dest
 FROM oc_b x WHERE x.id=b.id AND x.target IS NULL;
UPDATE tool_uses AS t SET session_id=x.keep,exchange_number=x.dest
 FROM oc_t x WHERE x.id=t.id AND x.target IS NULL;
UPDATE memories AS m SET source_session=p.keep,
 source_sequence=coalesce((SELECT dest FROM oc_turn WHERE old=p.old AND num=m.source_sequence),m.source_sequence)
 FROM oc_pair p WHERE m.source_session=p.old;
UPDATE sessions AS s SET metadata=json_set(s.metadata,'$.parent_session_id',p.keep)
 FROM oc_pair p WHERE json_valid(s.metadata) AND json_extract(s.metadata,'$.parent_session_id')=p.old;

DELETE FROM tool_uses WHERE id IN (SELECT id FROM oc_t WHERE target IS NOT NULL);
DELETE FROM thinking_blocks WHERE id IN (SELECT id FROM oc_b WHERE target IS NOT NULL);
DELETE FROM exchanges WHERE id IN (SELECT id FROM oc_x WHERE target IS NOT NULL);
DELETE FROM sessions WHERE session_id IN (SELECT old FROM oc_pair);
