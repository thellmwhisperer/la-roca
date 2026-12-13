CREATE TEMP TABLE session_collapse_map AS
SELECT session_id AS old_id, keep_id AS new_id, cross_id, uncontained FROM sibling_plan
WHERE session_id <> keep_id AND NOT whole;
UPDATE exchanges SET session_id = moves.keep_id, exchange_number = moves.new_number
FROM session_exchange_moves moves WHERE exchanges.id = moves.id;
UPDATE thinking_blocks SET session_id = moves.keep_id, exchange_number = moves.new_number
FROM session_exchange_moves moves WHERE thinking_blocks.session_id = moves.session_id
  AND thinking_blocks.exchange_number = moves.exchange_number;
UPDATE tool_uses SET session_id = moves.keep_id, exchange_number = moves.new_number
FROM session_exchange_moves moves WHERE tool_uses.session_id = moves.session_id
  AND tool_uses.exchange_number = moves.exchange_number;
