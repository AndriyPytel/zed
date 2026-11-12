# Apex Replay Debugger outside VS Code (ZED-21)

## Verdict

**Yes.** `lineBreakpointInfo` can be built without VS Code and without the Apex Language Server. A hand-built value and one generated from the debug log alone both made the adapter stop at a breakpoint.

A real FSL_Playground log was also replayed to a breakpoint (see "Real log replay").

## What the adapter needs

Source: `forcedotcom/salesforcedx-vscode` master (adapter 65.7.0), BSD-3-Clause.

- `LaunchRequestArguments` (`salesforcedx-apex-replay-debugger/src/adapter/types.ts`): `logFileContents`, `logFilePath`, `logFileName`, optional `stopOnEntry`, `trace`, `lineBreakpointInfo`, `sourceUriMapping`.
- `lineBreakpointInfo` is `{ uri, typeref, lines[] }[]` (`salesforcedx-utils/src/types/debugger.ts`).
- Without it, `launch` fails: "Apex language server could not provide information about valid breakpoints." (verified). `sourceUriMapping` alone does not replace it (verified).
- `typeref` is the class name as the log prints it in `METHOD_ENTRY` / `CODE_UNIT_STARTED` (`Demo`, `Outer$Inner`, `ns/Demo`). It maps to `uri`, the file the frame source points to.
- `lines[]` are the lines a breakpoint may verify on. `setBreakpoints` marks a line verified only if it is in `lines[]` for that `uri` (`BreakpointUtil.canSetLineBreakpoint`). A frame stops when its line is in the verified set.
- In VS Code the value comes from the Apex Language Server request `debugger/lineBreakpoints` (`languageClientManager.getLineBreakpointInfo`). The server is the closed apex-jorje jar. We do not depend on it.
- Log levels: first log line must contain `APEX_CODE,FINEST` and `VISUALFORCE,FINER` (or `FINEST`), else launch is rejected.

## Data sources without VS Code

| Field | Source | Notes |
| --- | --- | --- |
| `uri` | workspace file path of the `.cls` / `.trigger` | `file://` URI. `setBreakpoints` path must convert to the same URI. |
| `typeref` | name of the class in the log frames; file name for top-level class | Inner classes: `Outer$Inner` with the same `uri`. Namespaced: `ns/Name`. Triggers: `__sfdc_trigger/Name`. |
| `lines[]` (a) | `STATEMENT_EXECUTE|[n]` lines of the log, per frame class | Exact for replay: only executed lines can stop. Needs no parser. Lines never executed in this log stay unverified. |
| `lines[]` (b) | tree-sitter statement lines via `apex_assist` | Needed to verify gutter breakpoints before the first run. Not tried (follow-up). An over-approximation (every non-blank line) is harmless: extra lines never match a log frame. |

## Experiment

Setup: adapter built from master with esbuild into one `adapter.js` (workspace packages aliased to `src`, `effect@3`, `@vscode/debugadapter@1.68.0`), driven over stdio DAP by a small Python client: `initialize`, `launch`, `setBreakpoints`, `configurationDone`, then wait for `stopped`.

Log: hand-written in the real log format (FINEST header, `CODE_UNIT_STARTED`, `METHOD_ENTRY`, `STATEMENT_EXECUTE`, `VARIABLE_*`) for class `Demo.run()`, breakpoint on line 5.

| Run | `lineBreakpointInfo` | Result |
| --- | --- | --- |
| 1 | none | launch fails (message above) |
| 2 | none, `sourceUriMapping={Demo: uri}` | launch fails (same) |
| 3 | hand-built `[{uri, typeref:"Demo", lines:[2,3,4,5,7]}]` | launch ok, line 5 verified, `stopped` reason `breakpoint`, top frame `Demo.run()` line 5 in `Demo.cls` |
| 4 | generated from the log (`typeref` from `METHOD_ENTRY`, `lines` from `STATEMENT_EXECUTE`): `lines:[3,4,5,7]` | same as run 3 |
| 5 | all non-blank lines `[1,2,3,4,5,7]`, breakpoints on 1, 5, 6 | verified `[true, true, false]`; stops at line 5 |

Real FSL_Playground facts checked (read-only): org has 0 `ApexClass` rows with no namespace and 0 debug logs. `sf apex run` returns a log at `APEX_CODE,DEBUG`, which the adapter rejects.

## Real log replay (FSL_Playground, 2026-11-12)

- Deployed `ZedDemoService` (with inner class `Helper`) and `ZedDemoLogTest`. TraceFlag with `APEX_CODE=FINEST`, `APEX_PROFILING=FINEST`, `DB=FINEST`, `SYSTEM=DEBUG`, `VISUALFORCE=FINER`.
- `sf apex run test --tests ZedDemoLogTest.queriesAccounts`, then `sf apex get log`: 6 KB log; the test method calls `ZedDemoService.add`.
- Adapter: `dist/apexReplayDebug.js` from the open-vsx `.vsix` of `salesforce.salesforcedx-vscode-apex-replay-debugger` 68.11.7. It is self-contained; `node apexReplayDebug.js` speaks DAP on stdio. No build needed.
- `lineBreakpointInfo`: `typeref` `ZedDemoService`, `ZedDemoLogTest`, `ZedDemoService$Helper`; `lines[]` = all `STATEMENT_EXECUTE` lines of the log.
- Result: `launch` ok. `setBreakpoints` `ZedDemoService.cls:3` verified. After `configurationDone`: `stopped` reason `breakpoint`. `stackTrace`: `ZedDemoService.add(Integer, Integer)` line 3 in `ZedDemoService.cls`, then `ZedDemoLogTest.queriesAccounts()` line 7. `variables` (Local): `a=2`, `b=3`.
- The org prints test code units as `Class.method()` (with parentheses) and writes one log per test class run, not per method.

## Not proven

- `lines[]` from tree-sitter (source b).
- Breakpoints inside the inner class `Helper`, triggers and namespaces against a real log (the real log only exercised the outer class).

## How to start the adapter from Zed's DAP

The adapter is a Node DAP server on stdio (`DebugSession.run(ApexReplayDebug)`). It is not on npm; the `.vsix` of `salesforce.salesforcedx-vscode-apex-replay-debugger` ships it at `out/src/adapter/apexReplayDebug.js`. Zed side: a debug adapter that runs `node <path>/apexReplayDebug.js` and sends the `launch` arguments above. Our host reads the log (`sf apex get log`), builds `lineBreakpointInfo`, and passes both in `launch`.

## Follow-up Debug ticket scope

- Ship or download the adapter JS (BSD-3-Clause, keep the licence file).
- Debug adapter entry in the fork: run with `node`, send `launch` with `logFileContents`, `logFilePath`, `logFileName`.
- Build `lineBreakpointInfo`: `typeref` + `lines[]` from the log (source a); add `apex_assist` statement lines (source b) for gutter verification.
- Trace flag with `APEX_CODE=FINEST`, `VISUALFORCE=FINER` for the test run, then fetch the log.
- Verify first against a real FSL_Playground class (needs approval for the org writes).
