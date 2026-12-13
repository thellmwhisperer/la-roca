    CREATE TEMP TABLE rewind_turns AS
    WITH turns AS (
        SELECT id, session_id, exchange_number, human_text, agent_text, human_timestamp,
            CASE WHEN human_timestamp IS NULL THEN agent_timestamp END AS fallback_timestamp,
            row_number() OVER (PARTITION BY session_id, human_text, agent_text, human_timestamp,
                CASE WHEN human_timestamp IS NULL THEN agent_timestamp END
                ORDER BY exchange_number, id) AS occurrence
        FROM exchanges WHERE session_id IN ($parent, $child)
    )
    SELECT p.id AS old_id, p.exchange_number AS old_number, c.id AS keep_id,
        COALESCE(c.exchange_number,
            (SELECT COALESCE(MAX(exchange_number), 0) FROM exchanges WHERE session_id = $child)
            + SUM(c.id IS NULL) OVER (ORDER BY p.exchange_number, p.id)) AS new_number
    FROM turns p LEFT JOIN turns c ON c.session_id = $child
        AND c.human_text IS p.human_text AND c.agent_text IS p.agent_text
        AND c.human_timestamp IS p.human_timestamp AND c.fallback_timestamp IS p.fallback_timestamp
        AND c.occurrence = p.occurrence
    WHERE p.session_id = $parent;

    UPDATE OR IGNORE thinking_blocks AS p SET session_id = $child,
        exchange_number = (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
    WHERE session_id = $parent;
