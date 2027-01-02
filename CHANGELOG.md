# Change history

## 0.7.2 · Unreleased

- The notes on a CPU ranking describe use over about one second, which is what the host now measures.

## 0.7.1 · Unreleased

Requires bd-git 0.7. Nothing else changes.

## 0.7.0 · Unreleased

Typed requests and failures, and session state that changes only through methods. Prompts, packet bytes, tool rounds and reply checks are unchanged. There are no compatibility aliases.

| 0.6 | 0.7 |
| --- | --- |
| `anyhow::Result`, also in `Host` | `Result<T, Error>` |
| `ask(host, "/plan", …)`, `external(host, "/ask", …)` | `ask(host, Purpose::Plan, …)`, `external(host, Purpose::Ask, …)` |
| `Assistant::profile` field | `profile()`, `set_profile`, `select_model` |
| `Assistant::{stats, last_packet}` fields | `status()`, `set_summary`, `reset` |
| `Assistant::metrics` field | `metrics()`, `metrics_mut()`, `take_metrics()` |
| `Worker`, `Worker::command("test")` | `Assistant::{test_worker, worker_status}` |
| `worker.journal_enabled`, `Worker::command("journal on")` | `allows_journal`, `set_allows_journal` |
| `PendingPatch::{path, display, summary}` fields | `path()`, `label()`, `summary()` |
| `prompt`, `host`, `patch`, `worker` modules | the crate root |
| `preview` | print the result of `preview_data` |
| `explicit_guide` | private |

Corrections:

- `git_status` and `git_diff` use `bd_git::report`. Git stops when its tool times out or is cancelled. It previously kept running. The model sees the same text.
- Only a request that exceeds its budget is retried with fewer tools. Any other packet failure is reported.
- A server without tool support is recognized by its HTTP status, not by searching the message.

## 0.6.0 · Unreleased

The public API uses types from bd-context 0.6 and bd-provider 0.6. No name in this package changed, and neither did behavior.

## 0.5.0 · 2026-12-17 · unreleased

Select from numbered, evidence-supported diagnostic notes. Keep stable semantic event names and a labeled local fallback.

## 0.5.0-dev · 2026-12-16 · unreleased

- Display only validated diagnostic notes from one local endpoint. Keep failures visible as local notes and skip inference when a measurement is unavailable.

Derived from the tracked Weft source at `9ec77472c43c595b4a873b20128f6551098765f3`. Earlier history remains in the original repository.

Implement Host to supply authorized observations, progress and transport. Assistant holds up to eight turns. Local tools run for at most three rounds and twelve calls. Schemas omit unavailable inspectors. Worker selections refer back to original rows. The current prompt and review vocabulary is shell-oriented.

Preload narrow hardware evidence, reduce tool schemas, withhold draft tool prose and bind exact file approvals to complete snapshots.

Explain a known missing file in one local request. Show a single model heading across tool rounds. Suppress repeated successful inspector reads within one question, preserving protocol IDs. Opt into typed diagnostic projections through Host.

Build reviewed steps from literal file descriptions. Validate check labels against their typed conditions. Support one optional local retry for a plan exhausted during thinking. Hold diagnostic comments until complete and withhold additional figures.
