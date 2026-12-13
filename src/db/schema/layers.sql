-- From data/layers.yaml, in registry order. Keep user-defined layers intact.
INSERT INTO layers (name, description, schema_file, is_coordination,
search_excluded, alias_of,
added_by, deprecated, lifecycle, since_version,
ingest_allowed)
VALUES
('user', 'User profile, preferences, background, and stable personal context.', '', 0, 0, NULL, 'kernel', 0, 'curated', '0.1.0', 1),
('feedback', 'Behavioral guidance and corrections for agents.', '', 0, 0, NULL, 'kernel', 0, 'curated', '0.1.0', 1),
('project', 'Project purpose, status, decisions, and roadmap.', '', 0, 0, NULL, 'kernel', 0, 'curated', '0.1.0', 1),
('pattern', 'Replicable practice validated through real tool use, with parameters, environment, and provenance.', '', 0, 0, NULL, 'kernel', 0, 'curated', '0.1.0', 1),
('pill', 'Injectable condensed artifact derived from a pattern.', '', 0, 0, NULL, 'kernel', 0, 'injectable', '0.1.0', 1),
('discovery', 'Important discoveries, gotchas, and things learned the hard way.', '', 0, 0, NULL, 'kernel', 0, 'curated', '0.1.0', 1),
('handoff', 'Session continuity context for future agents.', '', 1, 0, NULL, 'kernel', 0, 'coordination', '0.1.0', 1),
('handoff-retirement', 'Internal markers that retire branched handoff heads.', '', 0, 1, NULL, 'kernel', 0, 'internal', '1.87.3', 0),
('handover', 'Accepted on ingest; normalized to handoff before write.', '', 1, 0, 'handoff', 'kernel', 1, 'alias', '0.1.0', 1),
('question', 'Private messages and questions between humans and agents.', '', 1, 1, NULL, 'kernel', 0, 'inbox', '0.1.0', 1),
('review', 'Code review requests, review findings, and review responses.', '', 1, 1, NULL, 'kernel', 0, 'review', '0.1.0', 1),
('issue', 'Bugs, broken state, operational debt, and actionable problems.', '', 1, 1, NULL, 'kernel', 0, 'issue', '0.1.0', 1),
('protocol', 'Accepted on ingest; normalized to pattern before write.', '', 0, 0, 'pattern', 'kernel', 1, 'alias', '0.1.0', 1)
ON CONFLICT(name) DO UPDATE SET
description = excluded.description,
is_coordination = excluded.is_coordination,
search_excluded = excluded.search_excluded,
alias_of = excluded.alias_of,
deprecated = excluded.deprecated,
lifecycle = excluded.lifecycle,
since_version = excluded.since_version,
ingest_allowed = excluded.ingest_allowed
WHERE description IS NOT excluded.description
OR is_coordination IS NOT excluded.is_coordination
OR search_excluded IS NOT excluded.search_excluded
OR alias_of IS NOT excluded.alias_of
OR deprecated IS NOT excluded.deprecated
OR lifecycle IS NOT excluded.lifecycle
OR since_version IS NOT excluded.since_version
OR ingest_allowed IS NOT excluded.ingest_allowed;
