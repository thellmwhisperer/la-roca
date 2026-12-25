# Adjacent-feature dragons

One YAML record per recorded adjacent feature or accepted follow-up residue.
The shape matches [slopslint#4](https://github.com/thellmwhisperer/slopslint/issues/4):
`category: adjacent_feature`, `status: removed|accepted`, and the incident
fields (`intent`, `what_was_built`, `justifying_sentence`, `source`, `cost`),
plus `rule` and `forbid`.

Until slopslint lands that category, `cargo test` (and so `make test`) runs
the dependency-free `TestRemovedDragons` in `tests/port/dragons.rs`. A
`removed` record whose `forbid` path, symbol or string is present in the tree
fails the gate. `accepted` records are
documented and still in the product; later wave tickets flip them to
`removed` only when the forbid is actually gone.

`forbid.strings` may use `prefix**suffix::text` to restrict a literal to
matching paths; `**` crosses directory boundaries (D1 scopes published-binary
lookups to internal test files). Unscoped literals keep their global scope.

The gate reads the YAML subset the registry uses: plain, single- and
double-quoted scalars with escapes, block lists and inline lists. Every removed
record must have a non-empty forbid. It scans Git-tracked
files in the source/fixture roots declared once in `tests/port/dragons.rs`, including
Makefile and extensionless sources. The register and dive evidence documents
are outside that product scope; a source directory named `dragons` is still
checked. There is no scan-root argument. The synthetic test executes the same
gate on clean and reintroduced content.

Mark `removed` only when the forbid is absent from the tree being checked.
[CONTRIBUTING.md](../../CONTRIBUTING.md#build-and-test) owns cost-check
mechanics, including the separate synthetic vector tests.

D-series records cite `INFORME-SLOP-ADYACENTE.md` (dive of 2026-09-08):
section 3 describes the dragon; section 6 is the dismantling order.
R-series records cite the follow-up issue and its residue heading.
