# Changelog

## Unreleased

- **OKF v0.3 full conformance and v0.2 -> v0.3 migration**: upgraded canonical bundle producer and consumer to Open Knowledge Format v0.3 (`okf_version: "0.3"`), including YAML 1.2 frontmatter, RFC 3339 timestamps (date-time with offset or date-only UTC), general `<scheme>:<id>` actors (with `team:` as non-human), current-only verification for all trust tiers, lenient consumer handling of null/empty/single-item fields and unknown vocabulary with validator warnings, skipping non-concept `.md` files without `type`, self-describing root `index.md` metadata/licensing (`title`, `description`, `license`, extensions), `superseded_by` lifecycle with `okf retire` and `okf move`, file-relative path resolution with v0.2 root fallback, idempotent `migrate check`/`stage`/`apply`/`verify` rewriting v0.2 bare paths while keeping secrets byte-for-byte, and mixed-version (0.2/0.3) replication support.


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