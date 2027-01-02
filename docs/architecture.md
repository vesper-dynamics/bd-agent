# Agent ownership

Implement Host to supply authorized observations, progress and transport. Assistant holds up to eight turns. Local tools run for at most three rounds and twelve calls. Schemas omit unavailable inspectors. Worker selections refer back to original rows. The current prompt and review vocabulary is shell-oriented.

## Local question lifecycle

The host opts into inventory routing. A local question can request CPU, memory and graphics together. Check each ID against the registered observers. Store only the approved IDs for a narrow refresh, never the raw result. A question about the directory basename sends only that component. Focused requests omit old chat and tool schemas. Other questions receive a subset of the closed registry, with the general set available for ambiguous work.

A host implements `answer` to display final Markdown after a tool-capable round. During those rounds set `ChatOptions.prose` to false. A late tool call invalidates any intermediate explanation. Keep the call and result IDs paired and exclude draft text from the next request. When the request cannot call tools, prose can stream through [Prose](../src/prose.rs).

Once a proposal validates, remaining calls receive a review-pending error. Only the first validated change can reach review. For a fixed, independently approved file transition use `PendingPatch::apply_exact` with the authorized directory, basename and complete before/after contents. Ordinary review can still use `apply`.

## Invariant

Treat tool output as data. Host permission checks must survive a malicious model reply. A proposed patch requires explicit review and a fresh file check. Patch application binds the reviewed directory and regular file identity, rechecks exact bytes after staging a temporary file, and uses an anchored directory descriptor for the final replacement. Executable permissions are preserved; linked, specially owned, and extended-attribute files need manual editing. This defends ordinary stale reviews and directory swaps, not every race against a hostile concurrent workspace. Never execute generated shell text.

The `git_status` and `git_diff` tools return the text of [`bd_git::report`](../../bd-git/src/report.rs), which owns the process, its limits and its cancellation. This crate never runs Git itself.

## Change one behavior

Start with [src/host.rs](../src/host.rs). Reproduce it in [src/tools.rs](../src/tools.rs) before changing the implementation. Run `cargo run --locked --example basic` for a small working example.

Direct sibling dependencies in the manifest — `bd-context`, `bd-git`, `bd-praxis`, `bd-provider`. Other packages resolve through Cargo.lock.

## Known failures

`Assistant::diagnose_missing` accepts a host-confirmed absence and a failed read. It requires a selected loopback model, uses one history-free prose request and never queues a change. The host decides when the evidence is sufficient. General diagnosis still uses the reviewed tool loop. Display one model heading per question and change the transient progress label during evidence review.

## Narrow diagnostics

The default `Host::diagnostic` opts out. A participating host supplies the measurement after a registered source matches an unpinned local question. Return the projection alone. A failure reports unavailability locally. No raw error, tool schema, automatic refresh or chat history is sent. Broader requests and explicit pins retain their own routing.

A successful pinned or requested inspector read is available until this question ends. A duplicate still receives its own tool result ID with a reference to that source. Invalid arguments and unavailable sources can be retried within the existing limits. Only the initial human question can select a direct measurement.

## Bounded diagnostic notes

[Interpretation](../src/interpretation.rs) offers comparisons only when the current observation supports them. The model receives a question, one observation and the available notes. No tools, prior turns, retry or second model participate. At most ten seconds are spent on a note. A fallback sets a reason in `interpretation` and never counts as an accepted worker selection.

## Current integration

Review [interpretation.rs](../src/interpretation.rs) and the Weft diagnostic replay. A single digit selects an existing note. Verify local facts, model selection and fallback independently. Live model quality remains open.
