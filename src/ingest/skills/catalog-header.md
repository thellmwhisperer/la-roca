---
name: roca-semantica
description: >
  Generated catalog of the plugin databases La Roca queries: what each
  knows, its tables, and its example questions. Load it only when you
  need to know which tables or domains exist, or when you will write
  exact SQL yourself. This catalog is for authors of `roca exec` SELECTs.
  `roca query` is the zero-inference hybrid search. `roca explore` is last resort.
---

# La Roca semantic catalog

Composed from the semantic fragments of every installed plugin manifest,
the same fragments natural-language search composes its catalog from.
`roca skill install` regenerates this file, and every `roca plugin
install`, `update` and `uninstall` refreshes it. Reach a table through
its database's attach alias, for example alias.table in a `roca exec`
SELECT.

For the zero-inference hybrid loop, `roca vector query --databases ...`
discovers nearby rows across the selected federated databases; then FTS
counts and SQL frames the claim in each hit's database. A `Vector:` line
below names the stable source id and opt-in prose columns. Without one,
the table keeps exactly its existing FTS/SQL behavior.
