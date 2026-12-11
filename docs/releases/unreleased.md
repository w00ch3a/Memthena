# Development / unreleased

This file tracks changes after v0.16.0. It is not a release, installation,
deployment or live-vault migration record. `VERSION` is the package-version
authority.

## 0.17.0 (unreleased): local models and local agents

Everything below is opt-in and works with no network. Unset, packs and MCP
tool lists are byte-identical to 0.16.0.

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
  - *Contradictions.* State-key changes, replacements and reversals go through
    the promotion gate's own automatic rules (belief check, superseded repeat,
    flip-flop guard). A reversal keeps the current value
    (`flip-flop-kept-current`). A contested value is parked (not queued); it
    is still counted when later candidates agree, and decays like a tentative
    memory.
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
  default and is byte-identical to 0.16. Test: extended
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
- No vault migration. `VERSION` is still 0.16.0; it is bumped at release.

See the [v0.16.0 release notes](v0.16.0.md), the [v0.15.0 release notes](v0.15.0.md), the [v0.14.0 release notes](v0.14.0.md), the
[v0.13.0 release notes](v0.13.0.md), the [v0.12.1 release notes](v0.12.1.md), the
[v0.12.0 release notes](v0.12.0.md), the
[v0.11.0 release notes](v0.11.0.md) (which include [v0.10.0](v0.10.0.md)) for shipped changes and the
[evaluation guide](../evaluation.md) for measured versus unmeasured outcomes.
