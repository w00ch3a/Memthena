# Development / unreleased

This file tracks changes after v0.17.1. It is not a release, installation,
deployment or live-vault migration record. `VERSION` is the package-version
authority.

## Fixes

- `reflect run` no longer waits at least a second for every provider call:
  the provider timeout loop polled once a second, and now starts at 0.05 s
  and backs off to 1 s.
- The model-runtime probe runs once per command, probes each Python once, and
  skips a Python that does not have onnxruntime, tokenizers and numpy without
  importing them.
- Tests: macOS fixes (bash 3.2 and BSD `sed`, `stat`, `wc`), slower start-up
  allowed for the loopback stub servers, `autonomous-decisions-self-check`
  split in two (the contradiction checks are now
  `autonomous-contradictions-self-check`), and the quick gate shares one
  bytecode cache outside the repository.

See the [v0.17.1 release notes](v0.17.1.md), the [v0.17.0 release notes](v0.17.0.md), the [v0.16.0 release notes](v0.16.0.md), the [v0.15.0 release notes](v0.15.0.md), the [v0.14.0 release notes](v0.14.0.md), the
[v0.13.0 release notes](v0.13.0.md), the [v0.12.1 release notes](v0.12.1.md), the
[v0.12.0 release notes](v0.12.0.md), the
[v0.11.0 release notes](v0.11.0.md) (which include [v0.10.0](v0.10.0.md)) for shipped changes and the
[evaluation guide](../evaluation.md) for measured versus unmeasured outcomes.
