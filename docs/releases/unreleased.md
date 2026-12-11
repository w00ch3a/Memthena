# Development / unreleased

This file tracks changes after v0.16.0. It is not a release, installation,
deployment or live-vault migration record. `VERSION` is the package-version
authority.

## 0.17.0 (unreleased): local models and local agents

Everything below is opt-in and works with no network. Unset, packs and MCP
tool lists are byte-identical to 0.16.0.

- **Local reflector included.** `reflect run PROJECT --provider local` (or
  `MEMTHENA_REFLECTOR=local`, or `work enqueue ... --provider local`) turns
  episodes into review candidates with a local model on any OpenAI-compatible
  server (Ollama, llama.cpp server, LM Studio, vLLM) using JSON-schema output.
  Set `MEMTHENA_LOCAL_LLM_URL` (default `http://localhost:11434/v1`) and
  `MEMTHENA_LOCAL_LLM_MODEL` (default: the first chat model the server
  lists; embedding models are skipped). Checked against qwen2.5 1.5B instruct
  on Ollama.
  Long episodes are split by speaker turn to fit `MEMTHENA_LOCAL_LLM_CONTEXT`
  (default 4096, with `MEMTHENA_LOCAL_LLM_MAX_OUTPUT` 1024 kept for the
  reply). Only loopback addresses are used unless
  `MEMTHENA_LOCAL_LLM_ALLOW_HOSTS` names the host. Malformed model output
  writes nothing (exit 69). Candidates pass the same secret, policy and
  custody checks as any provider and record the model as
  `brain_writer_model`. Other knobs: `MEMTHENA_LOCAL_LLM_TIMEOUT`,
  `_MAX_CHUNKS`, `_FORMAT` and `_KEY_ENV`. Test:
  `tests/local-reflector-self-check.sh`.
- **Candidates must quote their evidence.** Local-reflector candidates carry a
  verbatim `brain_evidence_quote` from the episode or its stored source (at
  least `MEMTHENA_QUOTE_MIN_CHARS`, default 12). One that is not found is
  rejected (`review=rejected reason=quote-not-found`, audit
  `quote-not-found`). `MEMTHENA_REQUIRE_QUOTE=1` applies this to every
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
- **Local embedding servers.** `MEMTHENA_EMBED=local` embeds through the
  server's `/embeddings` endpoint (`MEMTHENA_LOCAL_EMBED_URL`,
  `MEMTHENA_LOCAL_EMBED_MODEL` default `nomic-embed-text`,
  `MEMTHENA_LOCAL_EMBED_DIMENSIONS`). The model and dimensions are part of
  the embedder version, so changing models builds new vectors. If the server
  is down, search falls back to lexical and says `degraded=true`. Test:
  `tests/local-embedder-self-check.sh`.
- **One offline switch.** `MEMTHENA_OFFLINE=1` turns updates off, keeps model
  addresses on loopback (allow lists ignored), skips the daily update job on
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
  has no `reflector: local` option; run `memthena reflect run PROJECT
  --provider local` yourself. Compact rendering is not yet used by `bridge
  recall` or the Hermes plugin. `doctor offline` does not inspect custom
  reflector or embedder executables or the Hermes `laya_url`.
- No vault migration. `VERSION` is still 0.16.0; it is bumped at release.

See the [v0.16.0 release notes](v0.16.0.md), the [v0.15.0 release notes](v0.15.0.md), the [v0.14.0 release notes](v0.14.0.md), the
[v0.13.0 release notes](v0.13.0.md), the [v0.12.1 release notes](v0.12.1.md), the
[v0.12.0 release notes](v0.12.0.md), the
[v0.11.0 release notes](v0.11.0.md) (which include [v0.10.0](v0.10.0.md)) for shipped changes and the
[evaluation guide](../evaluation.md) for measured versus unmeasured outcomes.
