# IC2 completion research

Sources read: illuminatedcloud.com feature pages (Code Completion and Live Templates; the live-template and postfix tables are embedded and did not load over plain HTTP), JetBrains completion model (from the IntelliJ platform behaviour), forcedotcom/salesforcedx-vscode SOQL language server README. IC2 is closed source; items marked (obs) are observed behaviour from usage and the platform, not quoted from docs.

## What the IC2 docs state
- "comprehensive keyword and identifier completion, even for complex chained expressions".
- Understands embedded SOQL/SOSL, type parameters of collections, compile-time SObject type and field references.
- SObject types and fields are inferred from the assignment and parameter context of embedded queries (`List<Account> a = [SELECT ...` knows Account).
- Smart completion and statement completion for Apex. Identifier-name suggestions. Namespace prefixes are added automatically.
- Live templates and postfix templates for collection iteration, SOQL generation and unit-test authoring.

## JetBrains model (obs)
- Basic completion (Ctrl-Space) lists everything that fits the position; Smart completion (Ctrl-Shift-Space) filters to the expected type.
- Contributors are position-aware: keywords come from pattern contexts (statement start, class body, after `new`, after `@`, inside `[ ]`), not from a global list.
- Matching: case-insensitive prefix first, then camel-hump (`CD` -> `CreatedDate`), then "middle" substring matches. Non-matching items are dropped; there is no loose fuzzy scatter match.
- Ranking: exact match, then prefix match, then expected type, then proximity/recently used. A keyword never outranks an item that matches the typed prefix better; keywords are lookups with lower weight.
- Popup opens automatically while typing identifier characters, after `.`, and after `@`. After a space it does not open by itself, except where a keyword insertion handler re-invokes completion.
- Keyword insertion handlers add a trailing space and re-open the popup for keywords that must be followed by something (`new `, `return `, `throw `, `extends `, `FROM `, `WHERE `, `ORDER BY `).

## IC behaviours by position (target list)
### Apex
| Position | Offered |
|---|---|
| top level / class body member start | annotations via `@`, modifiers `public private protected global static final abstract virtual override transient webservice testMethod`, `with sharing`, `without sharing`, `inherited sharing`, `class interface enum void`, types |
| after `class Name` | `extends`, `implements`; after `extends X`: `implements` |
| after `with` / `without` / `inherited` | `sharing` |
| statement start inside a method | `if for while do try return throw break continue switch on insert update delete upsert undelete merge final static new this super`, types, locals; `else` only right after an `if` block, `catch`/`finally` right after `try`/`catch` block |
| expression position (after `=`, `(`, `,`, `return`, operators) | `new null true false this super`, identifiers, types |
| after `new` | instantiable types only, collection constructors `List<T>()`, `Set<T>()`, `Map<K, V>()` with cursor inside `<>` |
| inside `<` `>` | types only |
| after `[` | `SELECT`, `FIND` |
| after `@` | annotations: `AuraEnabled`, `AuraEnabled(cacheable=true)`, `IsTest`, `IsTest(SeeAllData=true)`, `TestSetup`, `TestVisible`, `InvocableMethod(label=,description=,category=)`, `InvocableVariable`, `Future`, `Future(callout=true)`, `RemoteAction`, `ReadOnly`, `Deprecated`, `SuppressWarnings`, `HttpGet/Post/Put/Patch/Delete`, `RestResource(urlMapping=)`, `NamespaceAccessible`, `JsonAccess` |
| after `.` | members only, no keywords |
| in a property body `{ }` | `get`, `set`, modifiers |

### SOQL (also what salesforcedx-vscode soql-language-server does; keywords upper case)
| Position | Offered |
|---|---|
| after `SELECT` / `,` | fields of the FROM object (looked ahead), relationship names (`Owner.`), `COUNT()`, aggregate/format functions, `TYPEOF`, child-relationship subqueries `(SELECT Id FROM Contacts)` |
| after select list | `FROM` |
| after `FROM` | sObjects only (no keywords); in a subquery: child relationship names |
| after `FROM X` | `WHERE WITH USING SCOPE GROUP BY ORDER BY LIMIT OFFSET FOR` |
| WHERE start / after `AND OR NOT` / after `(` | filterable fields, `NOT` |
| after field | operators by field type (`= != < <= > >=`, `LIKE` for text, `IN (` / `NOT IN (`, `INCLUDES (` / `EXCLUDES (` for multipicklist) |
| after operator | picklist values, `TRUE FALSE`, date literals (`TODAY`, `LAST_N_DAYS:`), `NULL`, `:` binds |
| after a complete condition | `AND OR` then following clauses |
| `ORDER BY` | fields, then `ASC DESC`, `NULLS FIRST/LAST`, then `LIMIT OFFSET` |
| `GROUP BY` | fields, then `HAVING`, `ORDER BY`, `LIMIT` |
| `LIMIT` / `OFFSET` | numbers or binds, no keywords |
| `WITH` | `SECURITY_ENFORCED USER_MODE SYSTEM_MODE DATA CATEGORY` |
| `FOR` | `UPDATE VIEW REFERENCE` |
| `USING` | `SCOPE` |
| SOSL after `[FIND '...'` | `IN ALL FIELDS`, `IN NAME FIELDS`, `RETURNING`, `WITH`, `LIMIT` |

## Ranking rules adopted
1. Tiers on the typed prefix: exact (case-insensitive) > prefix > camel-hump > substring. Items matching none are dropped.
2. A keyword (or other non-field item) is kept only if its tier is at least as good as the best field/identifier tier; so `Name` typed never lists `NULLS FIRST` above `Name`.
3. Within a tier: fields, relationships, functions, keywords.
4. Keywords insert with a trailing space and re-open the popup, except terminal ones (`ASC`, `DESC`, `true`, `null`, ...).
5. The menu is marked incomplete so it is re-ranked on every keystroke.
6. Zed orders by fuzzy score before `sort_text`, so the pruning in (2) is what enforces the rule.

## Auto-popup
Triggers: identifier chars, `.`, `@`, `[`, and space after a word that has a continuation (`new`, `return`, `throw`, `extends`, `implements`, `instanceof`, modifiers, `with`, `without`, `inherited`, `else`, and every SOQL keyword position).
