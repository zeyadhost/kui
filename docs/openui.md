# OpenUI language reference

A window describes its controls, the data they read and the actions a user can request. Start with the [Pulse source](../bridge/examples/pulse.oui) or browse the [example programs](../bridge/examples/).

## Query a running task

`Query("sys.tasks", {}, null, 1)` returns parallel arrays of names, modules, target rates (`hz`), pause flags (`paused`) and call counts (`runs`). For one task, check `present` before reading its fields.

```text
root = Window("Pulse control", 480, 200, [status, control])
task = Query("sys.task", {name: "pulse"}, null, 1)
status = Text(task.present ? task.runs + " calls" : "No pulse task")
pause = Mutation("task.pause", {name: "pulse"})
control = task.present && !task.paused ? Button("Pause", @Run(pause)) : null
```

Every `task.pause`, `task.resume`, `task.rate` (integer `hz` from 1 to 100), `task.stop` and `pit.set_hz` (20 to 1000) needs a fresh native approval through either `@Run` or `@Syscall`. A rejected edit cancels the remaining actions. A task or module replacement invalidates an open review. These changes last until reboot. They affect kui's bytecode scheduler or system timer. The interface exposes no raw kernel memory, native code loading or disk writes.

## Queries and actions

Resuming skips the original kernel declarations and fetches named queries again. A query shows its default until data arrives, keeps its last value during refresh and reports failures in the status bar. Changed arguments, `@Run(queryName)` and an optional interval in seconds trigger refresh. Inline queries and built-in dashboards still sample the host directly.

A named `Mutation` runs only through `@Run`. Its `status`, `data` and `error` are available to the window. Success refreshes the window’s named queries in dependency order. Failure stops the rest of that action list. The desktop polls local tools in Ring 0. A slow host call can still delay a frame.

## Values and components

The Rust evaluator supports six pure calls in props, variables, action arguments and lazy query fallbacks. For example, `Text(Query("label", {}, @Upper("offline")))` displays **OFFLINE** when the host has no result.

| Call | Result |
|---|---|
| `@Upper(text)`, `@Lower(text)` | Unicode case conversion per character |
| `@Len(value)` | Unicode scalar count for text or item count for an array |
| `@Round(value, decimals?)` | Round a number or numeric list, ties away from zero. Decimal places default to zero and range from 0 to 15. |
| `@Join(strings, separator)` | Join an array of strings with a text separator |
| `@Contains(value, item)` | Case-sensitive substring test for text or exact membership for an array |

The [component table](../openui-core/src/contracts.rs) defines required positions and maximum counts. Optional arguments can be skipped with `null`. Widths, heights, slider and progress values require finite numbers. Text styles and window titles require strings. Display fields such as `Text` and `Stat` accept text, numbers and booleans. The evaluator also checks switches, chart series, scalar lists, children and button actions. Reserved slots and host-specific payload objects remain opaque.

Monitor reports `unknown-component`, `wrong-arity` or `unexpected-token` with the zero-based byte offset of the statement. Expanded text, including generated separators and case conversions, shares the 128 KiB evaluation limit. Exceeding it reports `budget-exceeded`. These calls run in the evaluator without registering custom functions or invoking the integer VM.

## Saved window format

kui stores one [framed message](https://github.com/thesysdev/openui/blob/59610d094a9075381c594b40d3d3753655df537e/spec/prompt.md#7-the-message-protocol) at `/home/.kui-openui/latest`. The program follows `]]>openui:content`. When there are variables, `]]>openui:context` carries their values as JSON under `formState`. The final line is `]]>openui:end`. The limits are 32 KiB of source, 16 KiB of JSON and 49 KiB for the whole message including framing. The file is root-only and unencrypted. Keep secrets out of generated fields. The next completed window replaces this one.
