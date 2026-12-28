# bd-agent checkpoint · 2026-12-17

Review [interpretation.rs](src/interpretation.rs) and the Weft diagnostic replay. A single digit selects an existing note. Verify local facts, model selection and fallback independently. Live model quality remains open.

**Development branch.** Coordinate local tool rounds, worker selection and reviewed proposals.

Read [src/host.rs](src/host.rs) and [src/tools.rs](src/tools.rs) for the current contract. Use `./scripts/check` for formatting, type checks, Clippy, tests, Rustdoc and the example. The ecosystem [verification record](../baby-dragon/HANDOFF.md) distinguishes exercised paths from pending work.

Start in [grounding](src/grounding.rs) for host-approved questions, [routing](src/routing.rs) for tool selection or [chat](src/chat.rs) for turn boundaries. The Weft consumer exercises both a late tool call and a split protocol marker. Raw fragments stay in the opt-in trace. Check with `python3 scripts/followup-test.py` in Weft after running the 17 agent tests.

For direct measurements see `Host::diagnostic`. Pinned sources and successful tool reads are tracked only through the current question. Check the Weft replay for duplicate reads, privacy and a tool-free missing-entry explanation.

For new goals start at [planning](src/planning.rs). Follow [project](src/project.rs) or [recipe](src/recipe.rs) for data-only replies and [reply](src/reply.rs) for general steps. Run `python3 scripts/replay-test.py` in Weft for cutoff recovery, literal quoting and proof. Use `python3 scripts/auto-session-test.py` for the terminal measurements and provider requests.

Check [interpretation.rs](src/interpretation.rs) for comparisons and the note allowlist. Run the consumer's `python3 scripts/followup-test.py` and `python3 scripts/auto-session-test.py` after a Weft debug build.

**Next investigation.** Exercise a second host with a minimal inspector set. Separate the bundled Linux and Bash instructions from generic orchestration as that contract becomes clear.

## 2026-12-28 reviewed patch safety audit

Patch proposals now bind the parent directory and regular-file identity.
Apply verifies the canonical parent and read bytes again after staging,
preserves ordinary permission bits, refuses hard links/ACLs and special
ownership, and anchors temporary creation and atomic replacement to the
verified directory descriptor. A symlinked replacement directory cannot
redirect a previously reviewed write. The check suite covers stale and swapped
directories, identical-byte inode replacement, mode preservation, and exact
creation approval. This is not a guarantee against every malicious
concurrent workspace mutation. No consumer API changed.
