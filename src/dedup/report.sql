SELECT json_object('applied', json(CASE WHEN ? THEN 'true' ELSE 'false' END), 'groups', json_group_array(json(group_report)))
  FROM (SELECT json_object('stem', stem, 'started_at', started_at, 'title', title,
    'session_ids', json_group_array(session_id), 'keep', keep_id,
    'status', CASE WHEN MAX(uncontained) THEN 'uncontained' WHEN differs THEN 'different' ELSE 'collapse' END,
    'remove', json_group_array(session_id) FILTER (WHERE session_id <> keep_id AND NOT whole),
    'exchanges_to_remove', SUM(CASE WHEN session_id <> keep_id AND NOT whole THEN turns ELSE 0 END)
      - (SELECT COUNT(*) FROM session_exchange_moves moves WHERE moves.keep_id = plan.keep_id)) AS group_report
  FROM (SELECT * FROM sibling_plan ORDER BY session_id) plan
  GROUP BY keep_id ORDER BY stem, started_at, title, id_length, source_agent);
