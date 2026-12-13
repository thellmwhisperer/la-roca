    WITH RECURSIVE links(parent, child) AS (
        SELECT (CASE WHEN substr(s.session_id, 1, length(s.machine) + 1) = s.machine || '/'
            THEN s.machine || '/' ELSE '' END) || ancestor.key, s.session_id
        FROM sessions s, json_each(CASE WHEN json_valid(s.metadata) THEN s.metadata END, '$.desktop_rewind_parents') ancestor
        WHERE s.source_agent = 'claude-desktop'
    ), lineage(parent, child) AS (
        SELECT parent, child FROM links
        UNION
        SELECT lineage.parent, links.child FROM lineage JOIN links ON links.parent = lineage.child
    )
    SELECT lineage.parent, MIN(lineage.child) AS child,
        json_array(p.source_agent, p.project, p.started_at, p.ended_at,
            p.duration_minutes, p.title, p.metadata, p.source_surface, p.machine) AS payload
    FROM lineage JOIN sessions p ON p.session_id = lineage.parent
    WHERE p.source_agent IN ('claude', 'claude-desktop')
        AND lineage.child NOT IN (SELECT parent FROM links)
    GROUP BY lineage.parent
    HAVING COUNT(*) = 1 AND EXISTS (SELECT 1 FROM exchanges WHERE session_id = lineage.child)
    ORDER BY lineage.parent
