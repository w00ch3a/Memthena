# Changelog

## Unreleased

- **Recall & MCP degraded-mode metadata + CWD project fallback (agentmemory v0.9.38)**: MCP `brain_recall`/`brain_search` return machine-readable `applied_limit`, `dropped_below_vector_floor`, and `lookup_service_fallback` fields in `structuredContent`, and `bridge recall --metadata-file FILE` writes the search metadata on request (default stdout is unchanged); `MEMTHENA_PROJECT_FROM_CWD=1` enables optional CWD fallback when `--source-root` is omitted.
- **Deterministic retrieval benchmark framing (arXiv 2612.28614)**: `docs/evaluation.md` and `docs/real-eval-results.md` lead with deterministic offline LongMemEval-S and LoCoMo retrieval metrics (lexical-only alongside hybrid + vector floor) and note single-LLM-judge variance.
- **Trajectory-grounded decision-value re-ranking with VRA reliability gate (arXiv 2612.29081)**: `memory_signals value-rerank` re-ranks candidates by completed-task feedback utility only when Valuation Reliability Assessment (VRA) clears the minimum sample and distinct-pack thresholds (default `MEMTHENA_VRA_MIN_SAMPLES=5`, `MEMTHENA_VRA_MIN_PACKS=2`), staying strictly neutral otherwise with zero impact on held-out benchmarks.

## 0.20.1 - 2026-12-26

- **macOS fix.** On macOS, search could try to run the Linux `memthena-core`
  and print `cannot execute binary file` before falling back. The CLI now
  prefers the core built for this machine and skips any core this system
  cannot run. Results are unchanged. New test:
  `tests/macos-core-exec-self-check.sh`.
- **README.** Rewritten for 0.20: the Rust core, the speedups, which release
  archive to download for each use, and MCP, Hermes and plugin setup.

## 0.20.0 - 2026-12-23

- **Rust core.** `memthena-core` parses YAML frontmatter with one parser and
  decides principal visibility for a batch of records. Duplicate keys, unknown
  aliases, custom tags, and a misplaced BOM fail closed. The same binary runs
  search, the lookup service, the bundled embedder, the extractor, System One,
  and the MCP server. The `memthena` command stays Bash.
- **Batched index build.** A project scan is one process. The bundled embedder
  loads once per build instead of once per record.
- **Faster lexical search.** Search prepares eligibility and BM25F scores in
  the core process. `memthena-core` is required; a missing binary fails closed.
- **Packaging.** `doctor` reports the selected core binary. Archives include
  the binary built for that machine. CI builds Linux and macOS on x86_64 and
  arm64.

- **Source-aware revocation on multi-source merged records (arXiv 2612.28144)**: `retract --source` recognises embedded OKF `sources[]` and `brain_corroborating_sources`, strips only the revoked citation and its footnotes when another independent source remains (preventing over-redaction while keeping secret-bearing and scoped records byte-for-byte untouched), and purges or refreshes stale derived context packs/projections backed by the revoked source (preventing over-retention).
- **Multi-update four-stage supersession audit (arXiv 2612.28115)**: added `tests/multi-update-supersession-self-check.sh` covering detection, state rewrite (including OKF v0.3 `superseded_by`), retrieval suppression under the Monotonic Retrieval Paradox, and pack readout across chained updates.
- **Strength-gated contradiction resistance (Phil. Trans. R. Soc. B 2026)**: `belief_check` and `belief_support` weight independent source corroboration (including OKF `sources[]`, `brain_corroborating_sources`, `brain_supports`, and current human verification) and mark single-source tentative (`reverify`) records as `weak` so contradiction resistance is strictly strength-gated and age-invariant; thresholds unchanged (contradiction cosine 0.70, merge 0.85, tentative cap 0.79).
- **OKF v0.3 full conformance and v0.2 -> v0.3 migration**: upgraded canonical bundle producer and consumer to Open Knowledge Format v0.3 (`okf_version: "0.3"`), including YAML 1.2 frontmatter, RFC 3339 timestamps (date-time with offset or date-only UTC), general `<scheme>:<id>` actors (with `team:` as non-human), current-only verification for all trust tiers, lenient consumer handling of null/empty/single-item fields and unknown vocabulary with validator warnings, skipping non-concept `.md` files without `type`, self-describing root `index.md` metadata/licensing (`title`, `description`, `license`, extensions), `superseded_by` lifecycle with `okf retire` and `okf move`, file-relative path resolution with v0.2 root fallback, idempotent `migrate check`/`stage`/`apply`/`verify` rewriting v0.2 bare paths while keeping secrets byte-for-byte, and mixed-version (0.2/0.3) replication support.

## 0.19.0 - 2026-12-23

- **OKF v0.3 conformance.** Canonical knowledge is now produced and read as
  [Open Knowledge Format v0.3](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md).
  New bundles declare `okf_version: "0.3"`, and the root `index.md` can carry
  bundle metadata (`title`, `description`, `license` and extension keys),
  which is kept when the index is regenerated. Frontmatter uses the YAML 1.2
  core schema and rejects duplicate keys. Timestamps are RFC 3339 (a date-time
  with an offset, or a date-only value read as UTC); naive date-times are
  rejected. Actors use the general `<scheme>:<id>` form, and only `human:`
  counts as human-reviewed. Verification counts only when it is current
  (`at >= generated.at`) for every trust tier. Freshness (`stale_after`) is
  compared as an absolute UTC instant, and an unparseable value is reported as
  malformed, never as fresh. Consumers are lenient: null, empty and
  single-item values are accepted, unknown `status` values are kept but left
  out of current knowledge, and extension keys are kept, with validator
  warnings. Markdown files without a `type` (for example a `README.md`) are
  skipped with a warning, and symlinks that leave the bundle are refused.
  `superseded_by` is followed for lifecycle, with new `okf retire` and
  `okf move` helpers. Paths are resolved relative to the file, with the v0.2
  bundle-root fallback for v0.2 bundles.
- **v0.2 -> v0.3 migration.** `migrate check` is read-only and reports
  `okf_v02_bundles` and `bare_path_fields`. `migrate stage`,
  `migrate apply --all` and `migrate verify` set `okf_version` to `"0.3"`,
  rewrite v0.2 bare paths to the bundle-root form, keep root `index.md`
  metadata and licensing, keep secrets byte for byte and owner-only, keep the
  backup snapshot and rollback, and are idempotent. Run `migrate check` first.
  Installing 0.19.0, or `update apply`, does not migrate anything: existing
  v0.2 bundles stay v0.2 and readable until you migrate them. `upgrade apply`
  stages the vault through the migration, so it converts v0.2 bundles to
  v0.3.
- **Mixed-version replication.** Replication produces OKF v0.3 manifests and
  accepts v0.2 and v0.3 manifests, reporting a mixed version on stderr;
  other versions are rejected with a clear message.
- New test: `tests/okf-v03-self-check.sh`. The full CHANGELOG history is restored.

### Earlier notes (before 0.16.0)

- Development continues after the v0.7.1 release; no live-vault mutation is
  implied.
- Documented the shipped schema-3/OKF-v0.2 lifecycle, provenance and independent-root accounting.
- Documented opt-in receipts and preview/confirm tombstone retraction; no automatic forgetting or receipt writes.
- Clarified Hermes' unchanged factual-prefetch/native-compressor defaults and evaluation-only experimental boundaries.

## 0.18.0 - 2026-12-17

- **Memthena's own embedder is on by default.** The bundled 4 MB
  `lbembed-v2-int4` model now indexes records, and `search` and `pack build` are hybrid
  unless you pass another `--strategy`. It is on by default and can be turned off with
  `MEMTHENA_EMBED=0` (lexical only, as in 0.17). A missing model file leaves search
  lexical; a model that fails at run time falls back to lexical and reports
  `degraded=true`. A vault whose index has no vectors yet searches lexically (not
  degraded) until the next `index build`, which is slower than lexical-only and
  stores more vectors. An explicit `--strategy hybrid` still reports degraded when
  vectors are missing.
- **Vector floor.** Hybrid search no longer pads results and packs with weak vector-only neighbours: with Memthena's embedder a record only the vector search found is dropped below cosine 0.30 or more than 0.30 under the best cosine (`MEMTHENA_VECTOR_MIN`, `MEMTHENA_VECTOR_MARGIN`, `--vector-min`, `--vector-margin`; `off` disables). Lexical hits are never dropped. New test: `tests/vector-floor-self-check.sh`.
- **Chunked embedding.** Records longer than 128 tokens also get one vector per
  overlapping window and score by their best window; hybrid fusion defaults to
  always fuse with alpha 0.5 for Memthena's embedder. New tests:
  `tests/embed-chunking-self-check.sh`, `tests/embed-default-self-check.sh`.
- Fix: automatic merge, contradiction and title-duplicate checks now only match records with the same audience (owner-only status, principal, audience, share scope). Before, a write from one audience could merge into, retire or learn the path and similarity score of a record that audience may not see. Test: `tests/audience-scoped-match-self-check.sh`.
- Fix: `reflect run` no longer waits at least a second for every provider
  call (the timeout loop now starts at 0.05 s and backs off to 1 s); the
  model-runtime probe runs once per command and skips a Python without
  onnxruntime, tokenizers and numpy without importing them.
- Fix: `doctor` no longer says Hermes `plugins.enabled` lacks `llm-brain`
  when a comment line (even a column-0 banner) sits inside the `plugins:`
  block. Test: `tests/host-plugin-health-self-check.sh`.
- Tests and CI: macOS fixes (bash 3.2 and BSD `sed`, `stat`, `wc`), slower
  start-up allowed for the loopback stub servers,
  `autonomous-decisions-self-check` split in two (contradictions are now
  `autonomous-contradictions-self-check`), and the quick gate shares one
  bytecode cache outside the repository. CI is green on Ubuntu and macOS.
- No third-party or cloud model is used for ingestion, retrieval, answering
  or judging. The embedder is about 4 MB (3,993,449 bytes), 7.4M 4-bit
  parameters, pure Python standard library, about 20–25 MB of RAM and about
  30 ms per 512-token window; the first index build with it takes about 0.4 s
  per record (CI). Held-out offline retrieval recall (R@5, hybrid vs lexical):
  LongMemEval-S session 0.945 vs 0.912, round 0.937 vs 0.906, turn 0.792 vs
  0.751; LoCoMo 0.558 vs 0.545. Not LLM-judged answer accuracy.
- No vault migration. See [v0.18.0](docs/releases/v0.18.0.md).

## 0.17.1 - 2026-12-14

- **Vault lock race fixed.** Stale-lock recovery could delete a live lock:
  a waiter could judge the lock abandoned just after its writer released it,
  while a third writer re-created it, so two writers ran at once (lost
  updates, a broken audit chain, "owner: No such file or directory"). Only one
  process at a time may now clear a stale lock, and it re-checks the owner
  before removing anything; the owner file goes in without ever replacing
  another writer's; a lock that vanished or can't be read is never judged
  stale; release only removes a lock this process owns. New test:
  `tests/lock-race-self-check.sh`. Upgrade every install that writes to a
  shared vault: older builds keep the old race.
- **CI, linters and ratchets.** `scripts/quick-gate.sh` runs on Ubuntu
  (blocking) and macOS (reporting only); ruff, mypy and shellcheck run in the
  gate; ratchets stop new lint suppressions, swallowed errors, dated code
  comments, raw file-time probes and stray copies of shared text.
- **Secret scan across lines.** One secret-pattern table
  (`lib/secret_patterns.py`); replication and batch capture also catch a key
  and value split across lines.
- **macOS test fix.** The concurrent-write test no longer trips on the padded
  `wc -l` output on macOS.
- No vault migration. See [v0.17.1](docs/releases/v0.17.1.md).

## 0.17.0 - 2026-12-12

- **Memthena extractor (Memthena's own model).** `reflect run PROJECT
  --provider memthena` (`--provider local` is the same; also
  `MEMTHENA_REFLECTOR=memthena` and `work enqueue ... --provider memthena`)
  turns episodes into memories with Memthena-trained models only and decides
  them itself (see the next item).
  The extractor, a small int8 ONNX sentence classifier fine-tuned from the
  17M-parameter Ettin encoder (about 17 MB, CPU only, no network), splits the
  episode into sentences, scores each as memory-worthy or not and gives it a
  kind (fact, decision, preference, constraint, procedure or reference). The
  candidate text is the sentence itself, so it is always a verbatim quote.
  System One then merges duplicates and may only lower confidence: when it is
  very sure (0.90) a candidate is not worth keeping, confidence is capped just
  below the auto-promotion floor and the memory becomes tentative (no model rates itself). It runs on the same `onnxruntime`,
  `tokenizers` and `numpy` runtime as System One (`MEMTHENA_MODEL_PYTHON`
  picks the interpreter). Install it with `memthena models install
  extractor`; without it the provider fails closed (exit 69, "run: memthena
  models install extractor") and never falls back to another model.
  `MEMTHENA_EXTRACT_MAX` (default 24) caps candidates per episode. Test:
  `tests/extractor-self-check.sh`.
- **Memthena decides; no person is involved.** Every candidate is decided
  automatically, whichever provider wrote it: `--provider memthena` (or
  `local`), a bring-your-own model (`openai-compatible`), a command provider
  or an agent's `reflect submit` (`MEMTHENA_DECISIONS=autonomous`, the
  default; `review` keeps the old review queue as an explicit opt-in).
  Candidates from other providers get Memthena's own decision first: System
  One, the security-topic rule, a high-risk label and the provider's own doubt (a confidence
  below 0.80, or an `ask`/`reverify` action) can make them tentative. Their
  confidence is capped at 0.89, since no outside model rates itself. Nothing
  is left waiting for a person:
  - *Confirmed.* The extractor is confident and System One is not strongly
    against it: the memory is committed at once through the ordinary promotion
    gate (`brain_commitment_action: persist`), with its quote, episode and
    model versions as provenance.
  - *Tentative.* System One is at least 0.90 sure it is not worth keeping, or
    it is a security topic: it is still committed, as a tentative memory
    (`brain_commitment_action: reverify`, `brain_reverify_after`), at
    confidence 0.79 at most, ranked lower in search, recall and packs
    (`MEMTHENA_TENTATIVE_WEIGHT`, default 0.5). When an independent episode
    repeats it, it is confirmed. Otherwise, after `MEMTHENA_TENTATIVE_DAYS`
    (default 30) it is fully forgotten: retracted (tombstone, derived stores
    cleared), then deleted with an audit row. The sweep runs before each
    reflection and in `work run-once`; `memthena work decisions sweep
    PROJECT [--now ISO]` runs it on demand.
  - *Merged.* A repeat of an existing record (same text, Memthena-embedder
    cosine at least `MEMTHENA_MERGE_COS`, default 0.85, or System One
    duplicate at least 0.90) is merged into it, and its episode is added to
    `brain_corroborating_sources`.
  - *Replaced.* A free-text fact (no state key) that contradicts a current
    one replaces it. The Memthena embedder finds near neighbours (cosine at
    least `MEMTHENA_CONTRADICT_COS`, default 0.70). A deterministic check then
    decides: one side negates the same words, the newer fact says the old one
    "no longer" holds, or only a small value changed (a number or version, a
    day or month, a name, an identifier, or a plain word when the newer fact
    says "now", "moved" or "switched" about the same subject). "Also", "too"
    and "as well" mean compatible. The newer fact names the older one in
    `brain_supersedes` and goes through the gate below. It wins unless the
    older fact has more independent sources; then it is contested and decays.
    The older fact becomes history (out of search, packs and recall), kept so
    a later reversal is caught. Audit: `contradiction-detected`,
    `contradiction-replaced`. Two compatible facts both stay.
    Three structural rules run on every same-subject record, with no cosine
    floor, so a change is caught even when the wording drifts: a single-holder
    role (owns, leads, manages, maintains, is responsible for, is in charge
    of, is on-call for) passing to a different person for the same thing; a
    person moving team ("moved", "switched", "transferred", "joined" replacing
    "works on/in/with" a team); and a changed set of days or months
    ("Tuesdays" against "Tuesdays and Thursdays"). Co-holders ("Jules and Tom
    own X"), "also"/"too"/"as well", one person on two things and negated
    blackout days ("nothing ships on Mondays") stay compatible. When a fact is
    replaced, tentative memories about the same subject and attribute that
    still carry the old value (an assistant echo, for example) are forgotten
    with it (audit `tentative-contradicted`, `decision=forgotten-stale`). A
    reversal back to a replaced value is `contradiction-kept-current`, not a
    rejected duplicate.
  - *Contradictions.* State-key changes, replacements and reversals go through
    the promotion gate's own automatic rules (belief check, superseded repeat,
    flip-flop guard). A reversal keeps the current value
    (`flip-flop-kept-current`). A contested value is parked (not queued); it
    is still counted when later candidates agree, and decays like a tentative
    memory.
  - *Agent captures.* A note saved through `mcp serve` (`brain_capture`) or
    the bridge capture is custody plus an episode, then reflected and decided
    the same way in the background by `MEMTHENA_REFLECTOR` or, when it is
    installed, the Memthena extractor (`MEMTHENA_WORK_AUTORUN=0` leaves the
    job for the next `work run-once`). No proposed review item is created,
    and a custody marker is `captured`, even under
    `MEMTHENA_REVIEW_POLICY=strict` (strict keeps its proposed markers only
    with `MEMTHENA_DECISIONS=review`). The `brain_capture` tool description
    now says so (decided automatically, no review queue, secrets dropped,
    `MEMTHENA_WORK_AUTORUN=0` defers); it is the only MCP tool-list change
    from 0.16.
  - *Secrets and policy.* A secret-bearing candidate is dropped (audit
    `reflection-blocked`, `decision=dropped`), from any provider; a source
    blocked by the secret scanner at ingest is dropped the same way (audit
    `ingest-blocked decision=dropped`). It is never copied into review
    or memory, and its episode and source keep their bytes, owner-only. Health,
    privacy, legal and finance memories are committed owner-only (`private`).
    Anything the gate still cannot decide is parked with a decay date, never
    queued.
  Each decision prints a `decision=` line and writes an `autonomous-decision`
  audit row. Test: `tests/autonomous-decisions-self-check.sh`.
- **Bring your own model (not recommended).** `--provider openai-compatible`
  sends episodes to a chat model on an OpenAI-compatible server with
  JSON-schema output. There is no default model: `MEMTHENA_LOCAL_LLM_MODEL`
  is required. `MEMTHENA_LOCAL_LLM_URL` defaults to `http://localhost:11434/v1`;
  only loopback is used unless `MEMTHENA_LOCAL_LLM_ALLOW_HOSTS` names the
  host. Long episodes are split by speaker turn to fit
  `MEMTHENA_LOCAL_LLM_CONTEXT` (default 4096, `MEMTHENA_LOCAL_LLM_MAX_OUTPUT`
  1024). Malformed output writes nothing (exit 69). Other knobs:
  `MEMTHENA_LOCAL_LLM_TIMEOUT`, `_MAX_CHUNKS`, `_FORMAT` and `_KEY_ENV` (the
  name of a variable holding a bearer key; the key is never printed). Test:
  `tests/local-reflector-self-check.sh`.

- **Candidates must quote their evidence.** Extractor and bring-your-own-model
  candidates carry a verbatim `brain_evidence_quote` from the episode or its stored source (at
  least `MEMTHENA_QUOTE_MIN_CHARS`, default 12). One that is not found is
  rejected automatically (`review=rejected reason=quote-not-found`, audit
  `quote-not-found`; nothing is queued). `MEMTHENA_REQUIRE_QUOTE=1` applies this to every
  provider, `=0` turns it off. `--action-risk high` packs show the quote.
  Test: `tests/quote-grounding-self-check.sh`.
- **Budgets follow the model's context window.** `--context-window N` (or
  `MEMTHENA_CONTEXT_WINDOW`) on `pack build`, `bridge recall` and `brief`
  sizes the default budget to `MEMTHENA_MEMORY_SHARE` (default 15) percent of
  the window, at least 300 tokens; `--budget-tokens` and `--max-bytes` still
  win, and the pack footer names the window. MCP tools follow the variable;
  the Hermes plugin's new `context_window` option caps recall and
  post-compaction budgets. Unset, output is unchanged. Test:
  `tests/context-window-self-check.sh`.
- **Lean MCP tools.** `mcp serve --tools core` (or `MEMTHENA_MCP_TOOLS=core`)
  lists only `brain_recall`, `brain_search` and `brain_capture` with short
  schemas (about 1.6 KB of tools/list instead of about 9 KB). `full` stays the
  default and matches 0.16 apart from the new `brain_capture` description. Test: extended
  `tests/mcp-self-check.sh`.
- **Memthena embedder for local search.** `MEMTHENA_EMBED=local` (or `=1`)
  uses Memthena's own bundled embedder (`lbembed-v2-int4`, pure Python, no
  network). Bring your own embedding server (not recommended) with
  `MEMTHENA_EMBED=openai-compatible`; `MEMTHENA_LOCAL_EMBED_MODEL` is then
  required (no default), with `MEMTHENA_LOCAL_EMBED_URL` (default the
  reflector URL) and optional `MEMTHENA_LOCAL_EMBED_DIMENSIONS`. The model and
  dimensions are the embedder version, so changing either builds new vectors.
  If that server is down, search falls back to lexical and says
  `degraded=true`. Test: `tests/local-embedder-self-check.sh`.
- **One offline switch.** `MEMTHENA_OFFLINE=1` turns updates off, keeps
  bring-your-own model addresses on loopback (allow lists ignored), skips the daily update job on
  first run and refuses the runtime build that needs PyPI. New read-only
  `memthena doctor offline` lists each network endpoint and exits 1 if an
  active one is not loopback. Test: `tests/offline-self-check.sh` (also runs
  the core suites with no network when the host allows it).
- **Compact packs.** `pack build --render compact` (or
  `MEMTHENA_PACK_RENDER`) prints one line per record (claim, date, freshness,
  source count, path) and keeps the conflict, evidence and re-verify flags and
  the footer. It selects the same records as full rendering. A context window
  of 8192 or less picks compact unless `--render full` is given. Test:
  `tests/pack-render-compact-self-check.sh`.
- **Evaluate with a local agent.** `evals/real/run.sh OUT --runner command
  --agent-command CMD` runs the memory on/off suite with any local agent
  (`--agent-label`, `--model`, `--context-window` are recorded);
  `--budget-sweep B1,B2,...` compares injected pack budgets in `sweep.md`.
  Test: extended `tests/real-eval-self-check.sh`.
- **Not in this release.** The Hermes plugin does not run reflection, so it
  has no reflector option; run `memthena reflect run PROJECT
  --provider memthena` yourself. Compact rendering is not yet used by `bridge
  recall` or the Hermes plugin. `doctor offline` does not inspect custom
  reflector or embedder executables or the Hermes `laya_url`.
- No vault migration.

## 0.16.0 - 2026-12-09

- **Removed: the Hermes context engine.** `MemthenaContextEngine` (and its
  `LLMBrainContextEngine` alias) and the `context_engine_registration` option
  are gone, because the engine subclassed Hermes' private `ContextCompressor`
  and Hermes 1.0 only supports its public plugin API. Recall and capture come
  from the memory provider as before. If a Hermes config still says
  `context.engine: memthena` (or `llm-brain`) the plugin warns once on stderr;
  restore Hermes' built-in engine with `hermes config set context.engine
  compressor`. Hermes' second egress redaction pass in 1.0 cannot be reversed,
  so tokens it hits stay redacted and are counted as unresolved.
- **Changed defaults.** Lessons are narrowed to their evidence's audience
  (`audience-narrowing = off` turns it off), packs keep at most 2 records per
  session, pack records show their independent source count, and common query
  words count less. Each has an off switch (see below). No vault migration;
  existing records are not changed.

- **Hermes 1.0 public plugin API.** The Hermes plugin now imports only names on
  Hermes 1.0's `plugin_api.json`: egress-scrub restoration uses the public
  `agent.redact.redact_sensitive_text` (both URL modes), and the
  `post_compaction` hook no longer reads the private `VALID_HOOKS`. The optional
  `MemthenaContextEngine` (a subclass of the private `ContextCompressor`) and its
  `context_engine_registration` option are retired; recall comes from the memory
  provider. Fallbacks and a still-selected old engine warn on stderr. New
  `tests/hermes-public-api-self-check.sh` (vendored 1.0 list, plus Hermes' own
  validator when a checkout is available).

- **Neural Expansion privacy fix (HIGH).** Exports and the pending-review layer
  now use `okf.disclosed()` with the secret scan, so owner-only, secret-bearing
  and `this-owner` records no longer reach other principals (Hermes exports as
  `default` unless set). A malformed link is dropped instead of failing the
  whole export; `[[Title]]`, `[[stem]]` and record-relative links become edges;
  the export version comes from `VERSION`. Tests in
  `neural-expansion/tests/test_export_graph.py`.

- **Lessons inherit their evidence's narrowest audience.** At promotion and merge
  a lesson whose evidence (provenance chain, source ref, merge / compression /
  version inputs) is owner-only, secret-bearing or this-owner becomes
  this-owner; principal-scoped evidence limits `brain_audience` to the shared
  identities; restricted evidence makes it restricted (audited
  `scope-narrowed`, `brain_scope_narrowed_from`). `brain_owner_only` now carries
  to the canonical record. Default on; per vault `audience-narrowing = off` in
  `<vault>/memthena.conf` (or `MEMTHENA_AUDIENCE_NARROWING=0`). New report-only
  `memthena doctor share scope-check PROJECT` lists existing over-wide records and
  changes nothing. Test `tests/scope-narrowing-self-check.sh`.

- **No lost updates under 8 parallel writers, and complete forgetting with the
  lookup service running.** New `tests/concurrent-write-self-check.sh` (8
  parallel promotions, 8 racing on one candidate, 8 parallel bridge captures,
  then a retraction while the resident service is up). The test found a gap:
  the parsed-record cache (`~/.cache/llm-brain/records`) kept the retracted
  record's text. `retract` now drops any record-cache file naming the record
  (store `record-cache`, fails closed), and the cache never stores a record
  that has a tombstone.

- **Flip-flop guard.** A reworded candidate that swaps a state key back to an
  earlier value (A -> B -> A) is held for review (`promotion=held
  reason=flip-flop`, audit `flip-flop-held`, `brain_flip_flop`) instead of
  auto-resolving; values are compared on the terms that tell the key's records
  apart. A new value still promotes; `review decide ... --restore-superseded`
  (or `--overrule-belief`) promotes the revert on purpose. Exact replays are
  still rejected by the superseded-repeat guard. Test
  `tests/flip-flop-self-check.sh`.

- **Merges keep their sources.** The merge preservation screen also refuses a
  consolidation merge or compression that drops an original's source
  (`brain_source_ref`, `brain_source_evidence`, `brain_corroborating_sources`
  or a non-internal `sources` resource); the refusal names `source=...`. List
  kept sources in the merge's `brain_corroborating_sources`, which promotion now
  carries to the record. `--accept-merge-loss` still overrides. Test: extended
  `tests/memory-credit-merge-self-check.sh`.

- **Common search words count less.** A query word found in more than 60% of
  a project's records (with at least 5 records) now counts a quarter as much in
  BM25 scoring, so a rare word that names the record wins. No stopword list.
  `MEMTHENA_COMMON_TERM_SHARE` sets the share (0 turns it off). The raw
  baseline eval is unchanged. Test: `tests/common-term-self-check.sh`.
- **Pack session cap and source count on by default.** A context pack keeps at
  most 2 records from one capture session or episode (`MEMTHENA_PACK_GROUP_CAP`,
  0 = off) and says how many it left out. Each pack record now shows its
  independent source count by default; `MEMTHENA_PACK_SOURCE_COUNT=0` turns
  that off. Test: `tests/pack-session-cap-self-check.sh`.

- **Premise check before risky actions.** In a `--action-risk high` pack, a
  record whose `brain_code_anchors` file changed (or vanished) since the
  anchored commit is marked "re-verify before acting (premise changed)". It
  reuses the maintenance code-drift check (new read-only
  `memory_signals premise-check`). Test: extended
  `tests/pack-action-risk-self-check.sh`.

- **Writer model and hidden characters.** `bridge capture --writer-model NAME`
  (or a record's own `brain_writer_model`; the Hermes plugin passes Hermes'
  model) is recorded on the episode. Captures with zero-width or bidi control
  characters (U+200B-U+200F, U+202A-U+202E, U+2066-U+2069) are flagged
  (`brain_hidden_unicode`, a stderr warning, a `hidden-unicode` JSON warning
  and an audit row). Content is never changed. Test:
  `tests/capture-provenance-self-check.sh`, plus a Hermes integration check.
- **Scheduled and sub-agent sessions are read-only.** `bridge capture
  --session-kind interactive|scheduled|subagent` (or `MEMTHENA_SESSION_KIND`).
  Scheduled and subagent captures are skipped (`status: skipped`,
  `read-only-session`) unless the caller passes `--allow-write` or sets
  `MEMTHENA_NONINTERACTIVE_WRITES=1`. The Claude Code sub-agent hook says so,
  and the generic adapter documents it for Codex, Gemini CLI, Grok Bot, Grok
  Build and Antigravity. Hermes already skips non-primary (cron, subagent)
  turns. Test: `tests/capture-provenance-self-check.sh`.
- **Google Workspace 30-day rule.** `bridge capture --origin gmail|google-drive|google-workspace`
  (or the record's `brain_origin`) tags the episode with `brain_expires_at`
  30 days out (`MEMTHENA_WORKSPACE_RETENTION_DAYS`). Lessons promoted from
  that evidence inherit the origin and the earliest expiry. Such content is
  kept out of knowledge-catalog and bundle exports, replication, Neural
  Expansion exports and the personal eval set. `doctor workspace purge PROJECT`
  lists expired content (dry run by default); `--apply` retracts expired
  lessons and deletes them with their episodes, stored sources and source
  reviews, plus derived copies and record caches. This is a reading of
  Google's API user-data terms, not legal advice. Test:
  `tests/workspace-retention-self-check.sh`.

## 0.15.0 - 2026-11-30

- **Renamed to Memthena** (formerly LLM-Brain). `memthena` is the command and
  `llm-brain` stays as a working alias: `bin/llm-brain` is a byte-identical
  copy of `bin/memthena` (in the checkout and in every archive), because older
  CLIs that upgrade from a checkout install that one file on its own. Settings are
  `MEMTHENA_*`; the former `LLM_BRAIN_*` names are still read (`MEMTHENA_*`
  wins) and mirrored to child processes for older builds. Unchanged, so
  existing and other users' installs keep working: on-disk folders
  (`~/.local/state/llm-brain`, `~/.config/llm-brain`, `~/.cache/llm-brain`,
  `~/.local/lib/llm-brain`), host plugin, provider, skill and tool ids
  (`llm-brain`, including the Hermes provider), release archive names and the
  vault format. MCP `serverInfo.name` is `memthena`. Repository links point
  at `github.com/w00ch3a/Memthena`, and a clone of the renamed repository
  keeps the project id its older clones registered. Fresh README.
- The first command run from a per-user standalone install creates any
  missing `~/.local/bin/memthena` / `llm-brain` launcher and sets up the daily
  update job once (respects `update unschedule`; no network), so installs
  unpacked by hand or by an older `upgrade` get the job too.

- Added `scripts/quick-gate.sh`, a fast per-change gate (syntax check,
  `git diff --check`, `tests/self-check.sh`, and a curated subset of
  self-checks in parallel; target under two minutes). The full
  `tests/release-readiness-self-check.sh` gate stays for releases.

- `doctor` warns when Hermes (including `$HERMES_HOME/profiles/*`), Codex,
  Claude Code or Gemini CLI is installed but the Memthena/llm-brain plugin, or
  the Hermes memory provider, is missing, or the plugin is older than
  `VERSION`. `doctor health --hosts auto` includes the same findings in the
  score. The check is read-only: it inspects local files only, never calls a
  host CLI, never uses the network, and never fails `doctor` (the vault result
  is unchanged).

- Neural Expansion "My brain" pages now show every current record. The export
  used the last `index build`, so records approved or edited since then were
  missing, and editing an indexed record made the export (or that project in
  View all) fail as a stale index. It now scans the canonical records
  read-only into a private temporary index; the vault is not written.

- Signed self-update for per-user installs: `update check|apply|rollback|off|on`.
  Fetches a minisign-signed manifest from memthena.com (plain GET, no IDs or
  vault data), verifies the signature, sequence, expiry, sha256 and size,
  installs side by side, runs a post-install check on a throwaway vault and
  rolls back by itself on failure. Off switch: `update off` or
  `MEMTHENA_UPDATE=0`. Host plugins are not touched. See README "Updates".
  Publishing: `scripts/build-update-site.sh` and the static `site/` folder.
  0.15.0 ships with the production update key pinned in `lib/self_update.py`.
- Updates run by themselves: a per-user daily job (macOS LaunchAgent,
  systemd `--user` timer, or a crontab line) runs `update apply --scheduled`
  at a random time with up to 30 minutes' jitter. It is installed by the
  per-user install/upgrade path and after each update, never system-wide or
  for checkouts and host plugins. `update off` makes it send nothing;
  `update unschedule` removes it; `update status` shows the job, last check
  and last result.
- `upgrade` standalone installs, `upgrade repair-standalone` and the plugin
  and standalone packages now ship every `lib/*.py` helper, derived from
  `lib/` instead of hand-kept lists (`lookup_service.py`, `memthena_s1.py`
  and `host_plugin_health.py` were missing from one or more of them).
  `tests/shipped-helpers-self-check.sh` fails if any helper is left out.
- A human review counts only while it is current: `verified.at` must be at or
  after the record's last edit (`generated.at`). An older review stays in the
  file as history, but the trust tier drops (`unverified`, or
  `machine-confirmed` when a current non-human event exists) and doctor/health
  report `human-review-lapsed`. `memthena verify PROJECT REF --reason TEXT
  --actor human:NAME` re-verifies. A record can be put under a governance hold
  (`hold set|clear|list`): non-human actors cannot replace, revise, merge,
  retract, re-date or label it, and neither the hold nor a verification can be
  set or cleared over MCP. An agent's change to a held record is refused on
  the spot (`promotion=refused ... reason=governance-hold`, the review is
  rejected with `brain_review_reason: governance-hold-refused`, audit
  `governance-refused`); nothing waits for a person.
- When a value changes, every prior current copy is retired, not only the
  last one. Default packs already dropped older values of a state key; bridge
  recall (and so Hermes and MCP `brain_recall`) now does the same, reports
  `superseded_omitted` and says what was left out. `search --current-only`
  applies the same filter, and MCP `brain_search` uses it (plain `search`
  now does too; see below). `search --all-versions`, `--intent historical`
  recall and history/as-of packs still show every version.
- Record ids are scope-checked. With `--principal`, `retract --preview/--confirm`,
  `lineage show --ref`, `stability show REF` and `state open REF` error (exit
  66, the same message as an unknown id) on a record that principal cannot
  see, instead of reading or changing it. At promotion, an unknown
  predecessor or dependency (`brain_supersedes`, `brain_version_of`,
  `brain_merge_of`, `brain_compressed_from`, `brain_depends_on`), or one the
  review's principal cannot see, is never linked: the bad link is dropped
  (`link=dropped ... reason=unknown-reference` or `out-of-scope-reference`,
  audit `scope-link-dropped`, kept on the record as `brain_dropped_refs`) and
  the record is promoted without it. No review is held for a person.
- **First-seen dates don't move on re-ingest.** Episodes record `brain_first_seen_at`; re-ingesting identical bytes on a later day keeps the earliest date of any episode with the same source hash. Promotion writes `brain_first_seen_at` on the canonical record as the earliest of the review's own value, its provenance episode, earlier episodes of the same source, and existing canonical records with the same normalised body (a re-extracted fact). The timeline and current-first pack layouts date records by it (after `brain_observed_at` / `brain_valid_from`), and `bridge recall` shows "First seen" when there is no observed date. Supersession order (latest write wins) still uses the write date.
- **Belief-check covers state-key changes, with no human in the loop.** A review that only shares `brain_state_key` with the current value (no `brain_supersedes`) used to become current on its date alone, even when it had one source and the current value had several. Promotion now challenges it. The current value's support counts the independent sources of the current record, the records it supports, the records supporting either, and earlier records it restates word for word. When the new value has fewer independent sources it is kept as a contested candidate: `promotion=contested ... reason=belief-outlier-state-key`, `review decide` exits 0, the review stays `proposed` with `brain_review_reason: contested-state-key` and `brain_contested: target=... support=N sources=M` (audit `belief-contested`), and no review item is raised for a person. The well-supported value stays current; packs and bridge recall add a short note under "Disputed values": "disputed by a newer, less-supported value (M vs N independent sources); this value stays current" (counts only, never the disputing text). Each further candidate with the same key and wording from another source corroborates it; once their independent sources reach the current value's, the newest one is promoted automatically, the agreeing candidates are closed (`state-key-corroborated`, audit `belief-corroborated`) and their sources are kept on the new record (`brain_corroborating_sources`) as its support. Restating the current value is a reconfirmation and goes straight through. `--overrule-belief` stays an optional manual path. The 0.10 hold for an explicit `brain_supersedes` outlier is unchanged.
- **Plain `search` is current-only by default.** CLI `search` now drops older values of a changed state key and revised copies, matching MCP search, packs and recall. `--all-versions` shows every version; `--historical` / `--as-of` are unchanged; `--current-only` is still accepted.
- **Faster lookups.** A resident per-user lookup service keeps lookup
  answers in memory (`memthena service start|stop|status`). On a
  5,000-record bench vault (warm p50), a repeated `search` answers in about
  32 ms instead of about 2.2 s (2.8 s in 0.14.0), MCP `brain_search` in about
  1 ms, and `brief` / `browse show` in about 35 ms (18.7 s / 16.8 s in
  0.14.0). Across the lookup commands that is about 112x faster than 0.14.0
  (geometric mean; 23x at 600 records, 10x on a real vault). The file path
  itself is faster too: `pack build` 39.7 s to 7.0 s, `brief` 18.7 s to
  1.9 s, `search` 2.8 s to 2.2 s at 5,000 records. Pack and recall still
  write, so only their search step is served from memory (2-3x). Every
  equivalence run gave output identical to the file path.
- The resident lookup service now starts on its own with the MCP server and
  the Hermes plugin; there is no opt-in setting and no off-switch
  (`MEMTHENA_SERVICE=0`, `MEMTHENA_SERVICE_AUTOSTART` and the Hermes
  `lookup_service` option are gone). If it cannot start, lookups read the
  files as before. A miss now costs one service call instead of two (MCP
  included), a short-lived MCP process no longer stores an empty answer when
  its scratch folder disappears before the hand-over, and the service exits
  when its socket file is removed.
- No human holds left in promotion. Every screen now resolves on the spot
  (exit 0, audited) instead of parking a review for a person (exit 75) or
  opening a conflict item (exit 73): an explicit `brain_supersedes` outlier is
  kept as a contested candidate like a state-key one (target stays current,
  packs and recall note the dispute, promoted once support catches up); a
  repeat of a replaced version, a content-losing merge, an unscoped
  safeguard-relaxing lesson, a same-title duplicate and a canonical-id
  collision are rejected; a look-alike entity loses its link to the other
  entity and becomes its own record; a same-title record with different text
  is stored with `brain_conflicts` so it is labelled conflicting. The
  override flags (`--overrule-belief`, `--restore-superseded`,
  `--accept-merge-loss`, `--applies-when`, `--same-entity`) remain optional
  manual paths and also revive a rejected review.
- Derived indexes (search, graph, vectors, evidence views, embeddings, folder
  summaries) now live in each user's cache instead of the vault, so a shared
  or synced vault carries no machine's derived files and building an index
  writes nothing to the vault (no `index-build` audit rows; the generation
  records the audit sequence it reflects). `index path PROJECT` shows where.
  An older in-vault `indexes/` folder is still read until the cache has an
  index, is never written, and is still cleared by forgetting.
  `doctor --remove-vault-indexes [--dry-run]` moves old ones out to a backup
  (locked and audited); `doctor --restore-vault-indexes STAMP` undoes it.
- **Fewer switches.** The eight experiment gates (prediction-error, goal-allocation, procedure-replay, causal-selection, learned-routing, latent-adapter, KV-adapter, multimodal-reconstruction), the `experiment` command and the prediction scan on ingest are removed; none showed a win in evaluation. Off-switches for default-on behaviour are gone (`MEMTHENA_PY_LAUNCHER`, `LOCK_HEARTBEAT`, `PACK_EVIDENCE_FLAGS`, `REFLECTION_SCHEDULE`, `RECONCILIATION`, `INDEX_ONE_PASS`, `LEXICAL_ANCHORS`, `LEXICAL_STATE_ORDER`, `SEARCH_PREP_FIELDS`, `PACK_FRESHNESS`, `PACK_CURRENT_ONLY`, `PACK_NAMESAKE_LABELS`, `DOCTOR_AUDIT_REPLAY`, `BRIEF_COMPACT`, `REVIEW_CLOSEOUT`, `COUNTERFACTUAL`), and safety guards can no longer be switched off (`WRITER_GUARD`, `SAFEGUARD_SCOPE`, `SHARE_SCOPE_STAMP`, `SHARE_SCOPE_ENFORCE`). Setting one of these now does nothing. User-facing opt-ins, security opt-ins and tuning values stay.
- **About 20 commands.** `memthena help` lists about 20 grouped commands (21 with the new `update`) instead of about 60: record views under `memory`, `hold`/`conflict`/`verify`/`validate` under `review`, `share`/`custody`/`stats`/`health`/`lint`/`secret-scan` under `doctor`, `topic`/`detect`/`root` under `project`, `reflect`/`maintenance` under `work`, host tools under `host`. Every older name is a hidden alias, so Hermes, MCP, skills and scripts are unaffected. `map` and `reconcile`, which nothing called, are removed.
- **Upgrade keeps indexes working.** `upgrade apply` rebuilds each project's cache index after the vault cutover (the copies built for the staging vault are keyed to its path), and vault hashes ignore the lookup service's `.locks/generation` write counter, so `upgrade verify` and `rollback` no longer report a changed vault after a read or an index rebuild; receipts from earlier releases still verify.
- **One privacy check.** Every path that decides who may see a record now
  asks the same rule: `okf.disclosed` in Python (search fast path, the graph
  behind packs, recall, briefs, lineage and Neural Expansion; MCP and the
  lookup service replay CLI answers) and its shell twin `principal_visible` /
  `record_disclosed` (pack evidence, recall evidence, capsules, maintenance,
  lifecycle bundles). Exports and share audits use one owner-only test
  (`record_owner_only` / `record_exportable`), and the secret screen on these
  paths is one pattern (`okf.SECRET_BEARING`, the twin of `secret_scan_file`).
  `tests/disclosure-equivalence-self-check.sh` holds the two together record
  for record. The old copies disagreed on a few unusual records; where they
  did, the record is now hidden whenever either copy hid it, so nothing
  became visible to anyone new: a private record that claims `all-agents` is
  owner-only everywhere (the Python search path showed it to its audience);
  a share scope spelt differently (`This-Owner`) fails closed everywhere;
  `brain_owner_only` counts in any case or quoting (`TRUE`, `"True"`); and an
  owner-only record with no share scope belongs to
  `MEMTHENA_OWNER_PRINCIPAL` only (no fallback to `brain_share_owner`).
- No vault migration. See docs/releases/v0.15.0.md.

## 0.14.0 - 2026-11-17

- Memories that relax a safeguard (skip a test or confirmation, auto-approve,
  `--no-verify`, weaken a check) are tagged `brain_relaxes_safeguard`, held at
  promotion until they name a task (`review decide ... --applies-when
  'task=TYPE'`), and packed only for that task. `LLM_BRAIN_SAFEGUARD_SCOPE=0`
  turns this off.
- Lessons carry a share scope (`brain_share_scope: this-agent | this-owner |
  all-agents`, set with `review decide ... --share-scope`). A lesson captured
  for a named principal is `this-owner` by default; owner-only records
  (`brain_owner_only`, private, secret-bearing) can never be `all-agents`.
  Packs, search, recall, briefs, exports and replication honour it, and
  `share audit PROJECT --as PRINCIPAL...` probes for leaks (read-only).
- Ingest records every transform: episodes carry `brain_source_transforms`
  (core custody is a plain copy, so `[]`), `brain_source_bytes_identical`,
  and any `brain_upstream_transforms` an adapter declared (the Hermes plugin
  and MCP capture now declare rendering, redaction, truncation and role-label
  escaping). `custody verify PROJECT` re-hashes every stored source and lists
  what changed on the way in (read-only).
- Packs hold part of the budget (`LLM_BRAIN_PACK_CONFLICT_RESERVE`, default
  20%) for open conflicts touching the task and show both sides together,
  so a tight budget can't cut them first. Packs without an open conflict
  are unchanged; `=0` turns it off.
- Lessons record how the task they came from ended (`brain_source_outcome:
  success | failure | unknown`, from a run outcome, the episode's
  `brain_task_outcome`, or `review decide ... --source-outcome`; partial
  counts as failure) and the evidence path (`brain_source_evidence`). Packs
  and recall mark failure-derived or conflicting lessons "Check evidence
  before acting" with that path. `LLM_BRAIN_PACK_EVIDENCE_FLAGS=0` hides the
  marks.
- Packs can be laid out to suit the question (`pack build --layout auto`, or
  `LLM_BRAIN_PACK_LAYOUT`): a timeline for "when / what changed", the current
  value first with replaced versions in a footnote, open conflicts side by
  side, or steps first for "how do I". Same records, different order and a
  short lead section. Off by default (`ranked`, the 0.13 layout);
  `personal-eval.py --layout-ab` compares the two on a copy of a brain.
- Look-alike names never merge. A record can name its entity
  (`brain_entity_id`); failing that, e-mail, IPv4 and code ids in the text
  are compared. A review that would supersede or merge a different entity
  with a look-alike name is held (`review decide ... --same-entity` confirms
  on purpose; `LLM_BRAIN_NAMESAKE_GUARD=0` turns it off). A second person
  with the very same name gets their own record instead of a conflict
  review. Triage, doctor and health stop suggesting such merges, and packs
  label look-alikes with what tells them apart (entity id, project, date;
  `LLM_BRAIN_PACK_NAMESAKE_LABELS=0` hides it). The lifecycle eval gains a
  namesake set (`tests/fixtures/lifecycle/namesakes.v1.json`) and treats a
  held review as a valid step outcome.
- `eval run` reports leak-free scores: a case whose answer shares a source
  group with a near-duplicate record is marked leaky, cases fold into
  dev/test by source group, and each case's retrieval margin (top-1 against
  the next) is recorded in `fairness.tsv`. `--margin-log FILE` appends the
  margin and brain size per run so a shrinking margin shows before hit rate
  drops.
- No vault migration. See docs/releases/v0.14.0.md.

## 0.13.0 - 2026-11-13

- Hermes 0.23 provider contract: resume-aware `initialize`, `on_turn_start`,
  a prefetch deadline, and non-blocking subagent checkpoints. Opt-in
  `raw_secret_custody` and `snapshot_host_memory` (both off by default).
- Stale writes are refused (exit 75) and the refused version is kept as a
  unique conflict copy.
- Counterfactual check before cascading invalidation.
- Fired intentions are assessed as ACT or WAIT.
- As-of packs abstain when the records don't settle a value.
- Credit goes only to records that were used; rarely retrieved records get
  exploration; lossy merges are held.
- New `pack judge` and an eval "Point of use" table.
- Replaced versions are not promoted again.
- Current packs carry only current versions, with change notices.
- Quoted or forwarded preferences bind to their source (`claims-v3`).
- Sources are counted, not voices.
- The pack footer reports what was omitted.
- Nested projects, with `inherits:`.
- Conflict decisions re-open when either side changes.
- `host-memory snapshot|list|diff`.
- No vault migration. See docs/releases/v0.13.0.md.

## 0.12.1 - 2026-10-26

- `doctor` no longer reports the per-folder OKF `index.md` pages written by
  `migrate okf-backfill --apply` (or a plain `log.md`) as records missing a
  validation timestamp in pre-schema-3 projects. Files with those reserved
  names are still checked when they carry record frontmatter.

## 0.12.0 - 2026-10-26

- LLM-Brain is now Memthena. `memthena` and `MEMTHENA_*` are aliases for
  `llm-brain` and `LLM_BRAIN_*` (`MEMTHENA_*` wins); nothing is renamed on disk.
  Message prefixes are now `memthena:`; exit codes unchanged.
- Much faster on large and network-shared vaults: batched index builds, a
  per-machine stat-checked record cache (`MEMTHENA_CACHE=0`), macOS bulk folder
  checks (`MEMTHENA_BULK_STAT=0`), host-aware locks, a cached brief in the
  session hook, and an optional trust window (`MEMTHENA_NAS_TRUST_SECONDS`,
  default off). Search output unchanged.
- Bundled 4 MB `lbembed-v2-int4` embedder for hybrid search (`MEMTHENA_EMBED=1`).
- Opt-in System One review model (`MEMTHENA_S1=1`): can only make an outcome
  more cautious, never promotes; fails open. Optional 32m model as a separate
  release asset (`memthena models install|status|remove system-one-32m`).
- `migrate okf-backfill [--check|--apply|--undo ID]`: adds OKF `description:`
  lines and generated folder `index.md` files; check is read-only, apply is
  audited and byte-for-byte undoable; restricted, secret and owner-only records
  are skipped.
- `eval run` raw-history baseline arms (`raw-bm25`, `raw-embed`) and a "Raw-history baseline" report table; default reports unchanged.
- `doctor` replays `audit.v2.tsv` against canonical frontmatter and the current index (read-only; `--no-audit-replay`, `MEMTHENA_DOCTOR_AUDIT_REPLAY=0`, `MEMTHENA_DOCTOR_AUDIT_MAX_EVENTS`).
- `pack build --action-risk low|medium|high` (`MEMTHENA_PACK_ACTION_RISK`): at high, stale or single-source premises are marked "re-verify before acting"; other levels are byte-identical to the default.
- `scripts/personal-eval.py`: copy-only personal eval kit that outputs hashes and scores only.
- Packs escape role-label lines in recalled text (`brain_role_labels_escaped`); the Hermes plugin re-injects a size-capped pack after compaction (`post_compaction_reinject`).
- Packs show index freshness (`Index freshness: ...`, `brain_index_audit_seq`, `brain_unindexed_captures`; `LLM_BRAIN_PACK_FRESHNESS=0` turns it off).
- Optional `brain_applies_when` scope on preferences and constraints: packs, standing constraints, Hermes bridge recall, `brief` (`--host`, `--task-type`) and the session-start hook honour it; plain `search` lists scoped records with an `[out of scope: ...]` note. Scope fails open: it hides a record only when the caller's host, task or project is known and different, so an unidentified caller (including MCP with no `LLM_BRAIN_HOST`) sees all memory; malformed scopes are shown with a `memthena:` warning.
- `retract --source` writes a receipt tombstone while another independent source still backs the claim; full retraction purges derived stores and `retract --finish` re-checks an incomplete one.
- MCP `brain_pack_build` takes an optional `action_risk` (`low`, `medium`, `high`); omitted gives the default pack.
- The lifecycle evaluation allows each CLI step up to 180 seconds
  (`LLM_BRAIN_EVAL_CLI_TIMEOUT`), up from 60, so a busy machine no longer
  fails release checks on a stalled call.
- No vault migration; schema 3, OKF v0.2 and writer format level 1 unchanged.

## 0.11.0 - 2026-10-20

- Includes all 0.10.0 changes below (0.10.0 was not published on its own).
- Lexical profile v2 is the default; link anchors and state order are on by
  default (`LLM_BRAIN_LEXICAL_ANCHORS=0`, `LLM_BRAIN_LEXICAL_STATE_ORDER=0`).
- Tiered review policy by default (`LLM_BRAIN_REVIEW_POLICY=strict` keeps the
  old behaviour); captured custody markers; `brain_received_at` cool-off.
- `review sweep` with counts-only dry run, token-confirmed apply and
  byte-for-byte undo; `--scan-sources` secret census (counts only).
- Secret-bearing records stay as written, owner-only and out of exports;
  owner-only `private` tier for health, privacy, legal and finance facts.
- Secret-scan key-prefix detectors match only at a word start.
- No vault migration; schema 3 and OKF v0.2 unchanged. No model bundled.

## 0.10.0 - not published separately (shipped in 0.11.0)

- Fixed evidence views splitting on `---` inside values or bodies (run
  `index build` once to refresh cached views).
- Historical/as-of packs label resolver state (HISTORICAL, superseded by X).
- Session handover in `brief --since/--session` and the Claude hook.
- `ruled-out` ledger surfaced in packs and bridge recall.
- `forgotten` report; `LLM_BRAIN_RECEIPTS=1`.
- `health` checks with a 0-100 score; `doctor --fail-under`.
- Automatic fact/hypothetical/proposal capture tags; only facts promote.
- Writer format guard (`writer.format`): older 0.10+ builds refuse to write a
  vault a newer build has written. Upgrade machines sharing a vault together.
- Gate reports respect principals; opt-in `LLM_BRAIN_STRICT_PRINCIPAL=1`.
- Retraction now also clears summaries, derived packs and projections; preview
  lists inferable neighbours.
- Belief holds: an outlier cannot supersede a better-supported fact.
- Pack re-attach after compaction; opt-in SubagentStart brief.
- Derived procedure lifecycle (`procedures`), `brain_contrasts` warnings.
- `attempt record|list|show` keeps diffs of reverted attempts.
- Eval control arms (`--controls`) and per-step store checks (`--step-checks`).
- Neural Expansion for Hermes Desktop (page, project picker, View all, pending
  items) and the `reflection/commitments/` fix.
- No vault migration; schema 3 and OKF v0.2 unchanged.

## 0.9.2 - 2026-10-12

- Documentation only: short new README with measured results and Hermes
  screenshots; the full reference moves to `docs/guide.md`; real-agent results in
  `docs/real-eval-results.md`; Hermes profile note for the Neural Expansion tab.

## 0.9.1 - 2026-10-12

- Hermes Neural Expansion writes to a private local `$HERMES_HOME/neural-expansion/`
  and refuses output inside the vault or on filesystems that ignore 0700/0600
  modes. No vault migration.

## 0.9.0 - 2026-10-12

- Label lineage: append-only, hash-chained label ledger (`label add|remove|list`),
  derived lifecycle labels, `lineage show` decision tree/timeline with change
  points, and `--label`/`--without-label` filters on search and packs.
- Cascading invalidation (`invalidate preview|apply`): KEEP/STALE/REPLACE/UNKNOWN
  adjudication over supersession, shared state keys and dependency topology,
  recorded as `outcome:*` labels; nothing is retracted or edited.
- Named-gate abstention (`gates`, `abstain_gate=` metadata, pack "Recall Gates").
- Sufficiency-gated recall (`recall-check`, `pack build --sufficiency`).
- Opt-in access-recency re-rank (`--recency-boost`, `LLM_BRAIN_RECENCY_BOOST`).
- Brief compact-on-limit (default on only when items would be dropped; `--no-compact`).
- Standing-constraint re-injection (`brain_constraint`, `constraint:*` labels,
  `pack build --turn N`, `LLM_BRAIN_CONSTRAINT_EVERY`, `constraints`).
- Intentions: `--once` aftereffect quieting, `quiet`, `revise` typed patches,
  `board`, `observe`; packs name completed intentions ("do not repeat").
- Working memory (`working add|list|done|drop`), in briefs and packs.
- Derived folder summaries (`browse build|show`) and progressive state
  (`state index|open`, `--since`, `pack build --state-index`).
- Real eval: Memory-Gym family (`evals/real/tasks/memorygym.py`, 9 tasks).
- Hermes: `/neural-expansion` slash command and a Neural Expansion dashboard
  page; real-brain export opt-in via `neural_expansion_export`. Exports carry
  lineage labels.
- New helper `lib/memory_lineage.py`; standalone installs upgraded by a 0.8.x
  CLI need `upgrade repair-standalone` once. Upgrade from 0.7.6 and 0.8.2 tested.

## 0.8.2 - 2026-10-10

- Packs and briefs now carry a "Corrections and Retractions" section: active
  records that supersede another record, and retractions with their reason,
  are surfaced regardless of lexical match with the task (most task-relevant
  first, capped by `LLM_BRAIN_PACK_NOTICES`, default 6), with guidance that a
  local copy of a corrected or retracted document is the outdated version.
  Superseded/retracted content and principal-hidden targets are not shown.
- Brief summaries keep whole leading sentences up to the cap instead of only
  the first sentence, so "Correction: X corrects Y." keeps the corrected
  value; brief retraction lines name the retracted record and the reason.
- Brief header: current sources outrank memory except where memory records a
  later correction or retraction of that same source.
- Keyword intentions also match simple inflections ("recommend" fires a
  `keyword:recommendation` trigger; reported as `keyword-stem~`).
- Real eval: r10's "does not cite MF-S03" check now allows citing the
  withdrawn dataset when the answer says it is withdrawn (it penalised
  correct answers; r09's reference answer does the same).
- Evidence recall without an embedder-built evidence index no longer opens
  every source file on every recall: source metadata is read in one pass and
  cached in the derived `indexes/evidence-sources-meta.tsv`, refreshed only
  for new or modified sources. On a 1,305-source project on a CIFS NAS,
  bridge recall fell from 19-33 s to 3-5 s with identical output.
- Fixed `index build` on filesystems without symlink support (CIFS/SMB
  mounts without `mfsymlinks`): compatibility aliases fall back to copies
  instead of aborting after publication and leaving rebuild state stuck at
  `building`.
- Fixed `index build` (and other audited writes) aborting on legacy projects
  that have no `audit.v2.tsv` yet; the hash chain now starts fresh.
## 0.8.1 - 2026-10-09

- Fixed stale-lock recovery on GNU/Linux: `lock_mtime` mixed `stat -f`
  filesystem output into the timestamp, so ownerless locks were never stale.
- Fixed `pack build` failing with "File name too long" for long `--task` text.
- Hermes plugin: opt-in local Laya recall filter (`laya_url`, fail-open,
  local/private endpoints only); bridge timeouts now stop the whole process
  group, and lock waits are capped at 2 seconds by default;
  `context_engine_registration: when-selected`; setup keeps other
  integrations' keys in `llm-brain.json`; AWS key redaction. The six selector
  keys are unchanged.
- Added `scripts/package-hermes-archive.sh` for a reproducible Hermes release
  archive, checked by the release gate.
- Added the repository-only real-agent evaluation suite in `evals/real/`.

## 0.8.0 - 2026-10-09

- Added deterministic stdlib BM25F lexical scoring (legacy scorer kept behind
  `LLM_BRAIN_LEXICAL_SCORER=legacy`) and `brain_paths` glob recall via task
  text or `--path`.
- Added a size-capped `brief` command, injected read-only by the SessionStart
  hook (`LLM_BRAIN_SESSION_BRIEF=0` opts out).
- Added operational intentions with date, path, keyword and state triggers;
  due intentions lead context packs.
- Added `usage`, advisory maintenance signals (retention, orphans, duplicates,
  oversized, spaced review) and `path@commit` code anchors with code-drift
  re-verification findings.
- Added FSRS-style `stability show` and audited `stability apply`.
- Added co-use `association propose`, schema-fit `review triage`, and an opt-in
  usage boost with a diversity guard.
- Added `mcp serve` (stdio MCP, review-only capture), the outcome harness
  `scripts/eval-outcome.py`, and a lifecycle interference family.
- Added Neural Expansion, an offline read-only memory-graph viewer
  (`neural-expansion demo|path`, alias `viewer`). It ships only a synthetic
  demo. Private, principal-filtered real-vault export is experimental and needs
  `LLM_BRAIN_NEURAL_EXPANSION_EXPORT=1`.
- MCP servers are pinned to one brain: `mcp serve --brain PATH [--project-id
  ID]`. Root-override arguments, foreign-owned or group/world-writable roots,
  symlinked roots and traversal ids are refused. Documented the "two people,
  one server, two brains" SSH setup.
- Added `upgrade repair-standalone --source DIR`. It completes standalone
  trees written by 0.7.6-or-older upgraders, which copy only `lib/okf.py`.
  Core commands now fail open when a newer helper is missing.
- Fixed upgrade re-staging, which minted a duplicate, double-prefixed custody
  copy for sources already in `sources/`.
- Fixed an unbound variable in `import replication --dry-run`.
- Preserved schema 3, OKF v0.2, review gates and dependencies; no vault
  migration.

## 0.7.6 - 2026-10-02

- Batched request-local OKF facts during index preparation with source-byte
  binding and under-lock inventory, path, visibility and hash rechecks.
- Added search help and clean missing-argument diagnostics.
- Added retrieval guidance for exact names, aliases, root/index coverage,
  evidence recency and current execution-context access checks.
- Preserved schema 3, OKF v0.2 and existing dependencies; no vault migration.


# 0.7.1 - 2026-09-13

- Added governed maintenance previews, status, derived reports and explicit
  host-native schedule declarations without automatic deletion, promotion or
  scheduler installation.
- Added visibility-filtered freshness, work, receipt, index, provenance and
  retraction diagnostics, plus a progressive-disclosure maintenance skill.
- Refreshed the README with a navigation bar, documentation map, release
  guidance and privacy-safe public examples.
- Preserved schema 3, OKF v0.2, factual retrieval defaults, Hermes contracts,
  fail-open behaviour and migration-free upgrades.

# 0.7.0 - local candidate

- Added migration-free release documentation for opt-in receipts and
  preview/confirm tombstone retraction interfaces.
- Documented portability and evaluation limits, including unmeasured
  model-answer accuracy without a trusted local answer runner.
- Preserved Hermes defaults and fail-open boundaries; no published release is
  claimed.

# 0.6.3 - 2026-09-07

- Prepared the candidate release with version-controlled package metadata and
  release checks that derive the moving release path from `VERSION`.
- Preserved the filesystem-first, schema-3, Hermes-compatible lifecycle and
  migration-free upgrade boundaries.

# 0.6.2 - 2026-09-06

## Research-driven lifecycle safety

- Added deterministic current-state resolution with bounded dependency,
  supersession, validity, visibility and conflict handling.
- Added hash-bound commitment decisions, independent-source accounting and
  target-bound procedure capsules with read-only validation.
- Added explicit lifecycle evidence bundles, warning-first incomplete results,
  poisoning/repair regressions and the repository-only longitudinal evaluator.
- Preserved schema 3, factual retrieval defaults, Hermes provider/context-engine
  contracts, fail-open behaviour and migration-free upgrades.

## Release verification

- Added release-readiness checks for compatibility, safe upgrades, package
  reproducibility, documentation, supported Hermes source and version parity.
- No live-vault migration, daemon, database, model training or new runtime
  dependency is introduced.

# 0.6.1 - 2026-08-25

- Packaged the state-safe memory, commitment-policy and target-bound procedure work with the complete release-readiness gate.
- Preserved schema 3, factual Hermes defaults, native compressor behaviour, legacy bridge fields and migration-free upgrades.
- Added deterministic compatibility, upgrade, packaging and presentation checks for local and Hermes installations.

# 0.6.0 - 2026-08-25

- Added opt-in state resolution, independent-source accounting, commitment policies and target-bound procedure capsules.
- Preserved schema 3, factual Hermes defaults, native compressor behaviour and legacy bridge fields; no migration or new dependency.
- Added release gate and compatibility documentation for the Hermes memory selector.

## 0.5.3 - 2026-08-13

- Improved Hermes conflict retrieval by indexing user content separately from assistant text, preserving temporal alternatives and principal boundaries, and rebuilding stale derived evidence indexes from source custody.
- Added dynamic, static and conditional answer guidance plus bridge provenance fields for observed time, source hash, principal and user-only excerpts.
- Extended Hermes regression coverage for employer, employment, marital, children and sibling conflicts, repeated evidence caps, lexical fallback and deterministic index rebuilds.

## 0.4.0 - 2026-07-31

See the [v0.4.0 release review](docs/releases/v0.4.0.md) for defect classification, root causes, verification and lessons learned.

- Upgraded canonical storage to schema 3 and Google Open Knowledge Format v0.2.
- Added strict PyYAML validation, legacy timestamp/citation migration, standard trust/lifecycle/freshness fields and Attested Computation interoperability.
- Added automatic Codex, Claude Code, Gemini CLI and generic-agent integration, giving users hands-off memory with an explicit opt-out.
- Added the callable `llm-brain-upgrade` skill and deterministic package-and-all-vault upgrade, verification and rollback commands.
- Blocked normal vault writes while an upgrade or migration owns the vault-wide transition lock.
- Preserved terminal unrecoverable source-reconciliation records exactly when migration rebuilds project ledgers.
- Made Codex upgrades source-aware: local marketplaces consume the verified plugin archive, Git marketplaces refresh natively, and failed host inspection aborts safely.
- Clarified in every host manifest that LLM-Brain operates automatically while only the user experience is passive.
- Added reproducible polyglot-plugin and standalone archives with pinned dependency checksums.
- Removed machine-specific paths from public defaults and release documentation.

## 0.3.0 - 2026-07-14

- Made index freshness and retrieval metadata truthful.
- Added optional deterministic graph expansion, historical retrieval and explain output.
- Added opt-in hybrid lexical/semantic retrieval with explicit query embedders and visible lexical fallback.
- Added retrieval regression fixtures for ranking, graph links, conflicts, supersession and pack metadata.

## 0.2.0 - 2026-07-10

- Replaced the minimal reference CLI with a schema-v2 filesystem lifecycle.
- Added trusted-provider reflection, custody-backed automatic promotion, review/retraction controls and hash-chained audit records.
- Added lexical/graph indexes, validated optional embeddings, context packs, adapters and portable exports/imports.
- Added staging/rollback migration tooling with exact scaffold reconciliation, legacy-MD5 custody recovery, current-authority canonical revalidation and audited unrecoverable source-gap finalisation.
- Added v2 runtime coverage, deterministic standalone packaging and release documentation.

## 0.1.0

- Initial filesystem-first skill and v0.1-compatible custody CLI.
