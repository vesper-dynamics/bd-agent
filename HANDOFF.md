# bd-agent · handoff

Updated 2027-01-02.

## True now

- Runs bounded tool rounds, picks workers and prepares reviewed patches.
- Patches bind the parent directory and file identity, and are rechecked before
  an atomic replacement. Hard links and special files are refused.
- Git text for the model comes from `bd_git::report`. Cancelling a request stops
  the Git process.
- Direct measurements and numbered notes keep host facts independent of the model.

## Broken or untested

- Live model quality is unmeasured on this revision.
- Patch checks cannot stop every hostile concurrent change to a workspace.

## Next

- Exercise a second host with a minimal inspector set. Separate the bundled Linux
  and Bash instructions from generic orchestration as that contract becomes clear.
