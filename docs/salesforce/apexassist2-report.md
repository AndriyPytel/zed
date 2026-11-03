# apexassist2 — plan and checklist

## Plan
- Research: docs/salesforce/ic-completion-research.md.
- `apex.rs`: position analysis for plain Apex (class body, statement start, expression, after `new`, after `@`, after `[`, SOSL, after `class X`), brace-header classification.
- `rank.rs`: IC-style tiers (exact > prefix > camel-hump > substring), keyword pruning, trailing-space keywords.
- Provider: Apex positions replace aer's keyword noise, keep aer types and member access, dedupe. `new List<>()` constructor snippets, annotation snippets.
- SOQL: TYPEOF, subquery items, NOT, IN (, WITH/FOR/USING keyword sets, ranking.
- Triggers: `@`, `[`, space after continuation keywords.

## Checklist
- [x] research doc
- [x] apex.rs + fixture tests
- [x] rank.rs + tests
- [x] provider wiring, triggers
- [x] SOQL gaps
- [x] cargo test -p apex_assist
- [x] full zed build
- [x] commit

## Decisions
- Zed sorts by fuzzy score before `sort_text`, so IC ranking is done by pruning in `rank::rank`: unmatched items dropped, keywords/operators kept only when their tier is at least as good as the best field-like item. Responses are `is_incomplete: true` so the menu is re-queried per keystroke.
- Apex positions come from `apex::analyze` (token + brace-header scan, no parser). aer keyword items are dropped at statement/expression/class-body positions and replaced by ours; aer types, members and locals stay. Member access (`obj.`) keeps aer unchanged; duplicates removed by (label, new_text).
- `new List<` gives `List<$1>($2)`, `Map<$1, $2>($3)`; annotations are snippets with parameters; keywords insert with a trailing space and re-open the menu (terminal ones: break, continue, true, false, null, this, super; `if/for/while/catch` insert ` (`).
- Triggers added: `@`, `[` (only when a query can start), space after a word when a keyword set follows.
- SOQL additions: `NOT`, `TYPEOF`, `(SELECT`, child-relationship subquery items (after typing a prefix), `IN (` / `INCLUDES (`, FOR/USING/WITH keyword sets.
- Not done: picklist values while typing inside quotes (analysis returns no context inside an open string); SOSL beyond the keyword tail; live templates.
- Tests: 46 pass (`cargo test -p apex_assist`); full zed build passes. Not launched.
