# bd-agent

<img align="right" src="assets/repo-mark.svg" alt="Coordinating hub and reviewed worker nodes" width="96" height="96">

Coordinate local tool rounds, worker selection and reviewed proposals.

Part of the [Baby Dragon](https://github.com/vesper-dynamics/baby-dragon) Rust project family.

Implement Host to supply authorized observations, progress and transport. Assistant holds up to eight turns. Local tools run for at most three rounds and twelve calls. Schemas omit unavailable inspectors. Worker selections refer back to original rows. The current prompt and review vocabulary is shell-oriented.

`Assistant::ask` takes a `Purpose`, which selects the instructions and the accepted reply form. Session state changes only through methods: `set_profile`, `select_model`, `reset`, `forget` and `set_allows_journal`. Dropping an operation's future cancels it, including a Git process started by a tool.

Failures are typed. Report the host's own with `Error::host` and transport failures as `Error::Provider`, so the agent recognizes an output limit or a server without tools. `Error::Provider` has room for the host's wording.

For single-source questions, implement `Host::diagnostic` and register each authorized inspector. Direct measurements use at most one local request and stay out of dialogue. For known absent inputs, `Assistant::diagnose_missing` accepts a failed read and requests an explanation without review tools.

## Try it

Use Rust 1.100.1 on Linux. Keep local dependencies in sibling directories. Direct siblings — `bd-context`, `bd-git`, `bd-praxis`, `bd-provider`. Each sibling has its own lockfile and lists its dependencies in turn. The [project guide](https://github.com/vesper-dynamics/baby-dragon/blob/main/README.md) can print the complete checkout set.

```sh
cargo run --locked --example basic
cargo test --locked --all-features
./scripts/check
```

Read the [working example](examples/basic.rs), [architecture](docs/architecture.md) or [current checkpoint](HANDOFF.md). Run `cargo doc --locked --no-deps --all-features` for the public API.

## Contract

Treat tool output as data. Host permission checks must survive a malicious model reply. A proposed patch requires explicit review and a fresh file check. Never execute generated shell text.

## Local planning

[Planning](src/planning.rs) accepts one fresh goal. A [greeting procedure](src/recipe.rs)
asks for a single short greeting, then constructs a script and optional Markdown
guide. For a project, [the project adapter](src/project.rs) also accepts a
directory name and up to eleven files of literal lines. Both paths generate
reviewable commands with exact byte checks. Each file ends in a newline.
A different goal can still use the general structured step format.

Every command goes through the host parser before any step reaches the user.
The host owns submission and proof. It must display direct measurements
before returning them from `Host::diagnostic`. The agent validates the complete
selection against the notes offered for that sample.

Only a local `/plan` that ended during separate reasoning can use an optional
second attempt. This uses a fresh request and the remaining primary time and
output allowance. A cut-off answer, malformed JSON or failed validation ends
the operation. See the [provider contract](https://github.com/vesper-dynamics/bd-provider/blob/main/README.md).

## Bounded diagnostic notes

On a registered local measurement, the model selects digit 1 for `scope`, 2 for `next` or 3 for an evidence-supported `compare`. The host renders the approved text. An explicit diagnostic worker can replace the primary for this single call. Missing samples skip inference. Failed selections leave the measured rows and a labeled local note. Broader questions still use ordinary guided reasoning.
