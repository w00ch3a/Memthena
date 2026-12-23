# Memthena full guide

**One intelligence. Infinite possibilities.** Memthena was formerly called LLM-Brain. The command is `memthena` and settings are `MEMTHENA_*`; the former `llm-brain` command and `LLM_BRAIN_*` settings still work (`MEMTHENA_*` wins when both are set). The vault format, on-disk folders and host plugin ids are unchanged.

This is the complete reference that used to be the README. The [README](../README.md) is the short introduction.

<p align="center">
  <img src="assets/memthena-logo.png" alt="Memthena" width="640">
</p>

[![Release](https://img.shields.io/github/v/release/w00ch3a/Memthena)](https://github.com/w00ch3a/Memthena/releases)
[![License](https://img.shields.io/github/license/w00ch3a/Memthena)](../LICENSE)
[![Storage](https://img.shields.io/badge/storage-Markdown-4B5563)](../references/architecture.md)

**Durable, inspectable, filesystem-first memory for AI agents.**

Memthena gives Codex, Claude Code, Gemini CLI, Hermes Agent and custom agents a shared project memory. It stores knowledge as Markdown, tracks the evidence behind each claim, and retrieves the right context before an agent starts work.

The infrastructure stays active. You do not have to invoke it, clear lock files or manage a memory queue during normal work.

<p align="center">
  <a href="#start-here">Start here</a> ·
  <a href="#why-agents-use-it">Why it matters</a> ·
  <a href="#a-60-second-cli-tour">CLI tour</a> ·
  <a href="#hermes-agent-memory-plugin">Hermes</a> ·
  <a href="#retrieval-and-memory-control">Retrieval</a> ·
  <a href="#governed-maintenance">Maintenance</a> ·
  <a href="#safety-boundaries">Safety</a>
</p>

## Start here

| If you want to… | Go to… |
|---|---|
| Install with safe defaults | [`install_prompt.md`](../install_prompt.md) |
| Understand the storage and authority model | [`references/architecture.md`](../references/architecture.md) |
| Connect Hermes memory | [`integrations/hermes/llm-brain/README.md`](../integrations/hermes/llm-brain/README.md) |
| Run a bounded health review | [`skills/llm-brain-maintenance/SKILL.md`](../skills/llm-brain-maintenance/SKILL.md) |
| Upgrade or publish safely | [`skills/llm-brain-upgrade/SKILL.md`](../skills/llm-brain-upgrade/SKILL.md) and [`RELEASING.md`](../RELEASING.md) |
| Contribute a docs or code change | [`CONTRIBUTING.md`](../CONTRIBUTING.md) |

The README is the versioned front door. The linked guides hold the detailed
workflows, so installation and release behaviour stay reviewable with the
code instead of drifting in an unversioned wiki. Examples use placeholders;
this public documentation contains no vault records, credentials, hostnames
or user-specific filesystem paths.

## What's new in 0.19

Canonical knowledge is now Open Knowledge Format v0.3, with an explicit v0.2
to v0.3 migration and mixed-version replication. Installing 0.19.0 or updating
with `update apply` leaves existing v0.2 bundles as they are; `upgrade apply`
stages the vault through the migration. Run `migrate check` first. See the
[v0.19.0 notes](releases/v0.19.0.md).

## What's new in 0.18

Search and packs are hybrid by default with Memthena's own embedder. No vault
migration: the next `index build` adds the vectors. `MEMTHENA_EMBED=0` keeps
0.17's lexical-only search.

- **Memthena embedder on by default**, **chunked embedding** and the
  **vector floor** (`MEMTHENA_VECTOR_MIN` and `MEMTHENA_VECTOR_MARGIN`, 0.30
  each): see [Retrieval and memory control](#retrieval-and-memory-control).
- **No third-party model.** No third-party or cloud model is used for
  ingestion, retrieval, answering or judging. Memthena's own models are
  optional; its embedder is on by default and tiny: `lbembed-v2-int4`, about
  4 MB on disk (3,993,449 bytes), 7.4M parameters at 4-bit, pure Python standard
  library, about 20–25 MB of RAM and about 30 ms per 512-token window on a CPU.
  The first `index build` with it is slower than lexical-only (about 0.4 s per
  record, measured in CI).
- **Owner-only leak fix.** Automatic merge, contradiction and title-duplicate
  checks only match records with the same audience (owner-only status,
  principal, audience and share scope). Before, a write from one audience
  could merge into, retire or learn the path and similarity score of a record
  that audience may not see. Test: `tests/audience-scoped-match-self-check.sh`.
- **Speed and CI fixes.** `reflect run` no longer waits at least a second for
  every provider call (the timeout loop now starts at 0.05 s and backs off to
  1 s), the model-runtime probe runs once per command, and the suite passes on
  macOS (bash 3.2 and BSD tools) as well as Ubuntu.
- **Doctor and Hermes comments.** `doctor` no longer reports that Hermes
  `plugins.enabled` lacks `llm-brain` when a comment line (even a column-0
  banner) sits inside the `plugins:` block.

Held-out offline retrieval recall, hybrid (default) against lexical only:

| Held-out benchmark | Hybrid (default) R@5 / R@10 / NDCG@10 / MRR | Lexical only (`MEMTHENA_EMBED=0`) |
|---|---|---|
| LongMemEval-S, session level (n=373) | 0.945 / 0.973 / 0.930 / 0.934 | 0.912 / 0.953 / 0.904 / 0.911 |
| LongMemEval-S, round level | 0.937 / 0.971 / 0.924 / 0.928 | 0.906 / 0.949 / 0.887 / 0.890 |
| LongMemEval-S, turn level | 0.792 / 0.900 / 0.735 / 0.721 | 0.751 / 0.857 / 0.702 / 0.694 |
| LoCoMo, turn level (n=1592) | 0.558 / 0.639 / 0.494 / 0.471 | 0.545 / 0.628 / 0.479 / 0.453 |

These are **offline retrieval scores**: whether the evidence for each
question is in Memthena's top results (recall at 5 and 10, NDCG@10, MRR). No
model answers or judges anything. They are not LLM-judged answer accuracy, so
they are not comparable with the answer-accuracy figures other memory systems
publish. Method: the questions were split into a dev set and a held-out set;
chunking, fusion and the vector floor were tuned on the dev set only, and the
table shows held-out results.

See the [v0.18.0 notes](releases/v0.18.0.md).

## What's new in 0.17

Version 0.17 is for local models and local agents. Memory decisions are
automatic by default (no review queue); everything else is opt-in and works
with no network: model addresses default to `localhost` and anything
else must be named in an allow list. Unset, packs are
byte-identical to 0.16 and MCP tool lists differ only in the `brain_capture`
description. No vault migration.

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
- **Candidates quote their evidence.** An extractor or bring-your-own-model candidate must carry
  `brain_evidence_quote`, a verbatim span of its episode or the episode's
  stored source (exact after Unicode NFC and whitespace collapsing, at least
  `MEMTHENA_QUOTE_MIN_CHARS`, default 12). A made-up, missing or too-short
  quote is rejected automatically and audited as `quote-not-found`
  (nothing is queued). `MEMTHENA_REQUIRE_QUOTE=1`
  applies the rule to every provider (`=0` turns it off). Packs built with
  `--action-risk high` show the quote.
- **Budgets follow the context window.** `--context-window N` (or
  `MEMTHENA_CONTEXT_WINDOW`) on `pack build`, `bridge recall` and `brief` sizes
  the default budget to `MEMTHENA_MEMORY_SHARE` percent (default 15) of the
  window, never below 300 tokens. `--budget-tokens` and `--max-bytes` still
  win. The pack footer states the window it assumed. MCP tools without an
  explicit budget follow `MEMTHENA_CONTEXT_WINDOW`; the Hermes plugin's
  `context_window` option caps recall and post-compaction budgets.
- **Lean MCP tools.** `mcp serve --tools core` (or `MEMTHENA_MCP_TOOLS=core`)
  lists only `brain_recall`, `brain_search` and `brain_capture` with short
  schemas: about 1.6 KB of tools/list instead of about 9 KB. `full` stays the
  default.
- **Memthena embedder for local search.** `MEMTHENA_EMBED=local` (or `=1`,
  the default since 0.18) uses Memthena's own bundled embedder (`lbembed-v2-int4`, pure Python, no
  network). Bring your own embedding server (not recommended) with
  `MEMTHENA_EMBED=openai-compatible`; `MEMTHENA_LOCAL_EMBED_MODEL` is then
  required (no default), with `MEMTHENA_LOCAL_EMBED_URL` (default the
  reflector URL) and optional `MEMTHENA_LOCAL_EMBED_DIMENSIONS`. The model and
  dimensions are the embedder version, so changing either builds new vectors.
  If that server is down, search falls back to lexical and says
  `degraded=true`. Test: `tests/local-embedder-self-check.sh`.
- **One offline switch.** `MEMTHENA_OFFLINE=1` turns updates off
  (`network=none`), keeps any bring-your-own model server on loopback (allow
  lists are ignored), skips setting up the daily update job on first run and
  refuses the OKF runtime build that would fetch PyYAML from PyPI.
  `memthena doctor offline` is read-only: it lists the update endpoint and the
  local model endpoints, and exits 1 if an active one is not loopback. A shell
  variable does not reach the scheduled update job, so `memthena update off`
  is the durable switch for it.
- **Compact packs.** `pack build --render compact` (or `MEMTHENA_PACK_RENDER`)
  prints one line per record (claim, date, freshness, source count, path) and
  keeps the conflict, check-evidence and re-verify flags and the footer. It
  selects the same records as full rendering. A context window of 8k tokens
  or less picks compact unless `--render full` is given.
- **Evaluate with a local agent.** `evals/real/run.sh OUT --runner command
  --agent-command 'my-agent --cwd {workdir} --prompt {prompt_file}'` runs the
  memory-on/off suite with any local agent; `--model` and `--context-window`
  are recorded. `--budget-sweep 500,1000,2000,4000` repeats it with injected
  packs of each budget and writes `sweep.json` and `sweep.md`, one row per
  budget. Published results still cover Codex CLI only; local numbers are
  added only after a real run.

See the [v0.17.0 notes](releases/v0.17.0.md) and the [v0.17.1 notes](releases/v0.17.1.md)
(lock race fix).

## What's new in 0.16

The Hermes plugin uses only Hermes 1.0's public plugin API (the optional
context engine is removed). Neural Expansion exports now respect owner-only,
secret and share-scope rules. Lessons are no wider than their evidence,
flip-flops are held, merges keep their sources, forgetting clears record
caches, packs cap records per session, and Gmail/Drive content expires after
30 days. No vault migration. See the [v0.16.0 notes](releases/v0.16.0.md).

## What's new in 0.15

Lookups are much faster, Neural Expansion shows every current record, and
memories that used to wait for a person now resolve on their own. Per-user
installs can update themselves from memthena.com. The command is `memthena`;
`llm-brain` still works. No vault migration. See the
[v0.15.0 notes](releases/v0.15.0.md).

## What's new in 0.14

Seven memory-quality and safety changes. No vault migration. See the
[v0.14.0 notes](releases/v0.14.0.md) and [Scope, custody and pack layout](#scope-custody-and-pack-layout-17-nov).

## What's new in 0.13

Fifteen memory-quality and safety changes, and support for Hermes 0.23. No
vault migration. See the [v0.13.0 notes](releases/v0.13.0.md).

## What's new in 0.12 (Memthena)

Memthena is now Memthena. No vault migration. See the
[v0.12.0 notes](releases/v0.12.0.md).


- **New name, same brain.** `memthena` runs the same CLI as `memthena`, and every `LLM_BRAIN_*` setting can also be written as `MEMTHENA_*` (when both are set, `MEMTHENA_*` wins). Vault layout, plugin ids, the Hermes provider id and release file names are unchanged, so nothing needs migrating.
- **Messages say Memthena.** Error and warning lines now start with `memthena:` instead of `memthena:`, and a few messages name Memthena; exit codes are unchanged.
- **Faster on a shared network drive.** Each machine keeps a local, stat-checked cache of record bytes outside the vault (`MEMTHENA_CACHE=0` turns it off), and it survives upgrades.
- **Bulk folder check on macOS.** Search checks every record against the local cache with one folder listing (macOS `getattrlistbulk`), not one network round trip per file. Each record is still judged by its own size and timestamps, so hand edits are seen by the next search. It falls back to per-file checks whenever the listing is unavailable. Turn it off with `MEMTHENA_BULK_STAT=0`.
- **Optional NAS trust window (`MEMTHENA_NAS_TRUST_SECONDS`, default `0` = off).** With bulk folder checks it is rarely needed. If you set it to a number of seconds, read-only search skips re-checking record files for that long after a full check, as long as nothing has been written. Any write made through Memthena (CLI, Hermes plugin or MCP server) ends the window at once. Only a file edited in place by another tool can go unseen, and only until the window ends.
- **OKF backfill (`migrate okf-backfill`).** `--check` (the default) is read-only and prints counts; `--apply` adds OKF `description:` lines and generated folder `index.md` files, with an audit row and a manifest; `--undo ID` restores the files byte for byte. Restricted, secret and owner-only records are skipped. Upgrade every machine that shares the vault before applying, because older builds rank the new field.
- **OKF descriptions.** After a backfill, newly promoted records get a one-line `description:` from their first sentence. Restricted, secret and owner-only records never get one, and search ranking ignores it.
- **Models, all optional and fail-open.**
  - Memthena's own bundled 4 MB `lbembed-v2-int4` embedder (pure Python) drives hybrid search, and search is hybrid by default. It is on by default and can be turned off with `MEMTHENA_EMBED=0`. With it off, or if the model file is missing, search is lexical only.
  - `MEMTHENA_S1=1` turns on System One, which can only make a review outcome more cautious (AUTO to WAIT). It never promotes, and protected items never reach it.
  - The base package includes the small linear model (duplicate check only).
  - The 32m model is a separate per-machine download: `memthena models install system-one-32m`. It needs `onnxruntime` and `tokenizers`, and adds keep and relevance decisions. Kind and triage answers stay advisory.
  - Check what's installed with `memthena models status`. Remove the 32m model with `memthena models remove system-one-32m`, and System One goes back to the linear model.
  - Hermes can use System One for recall through `memthena decide-serve` on localhost.
  - Since 0.17 the Memthena extractor (`--provider memthena`) is a second per-machine download: `memthena models install extractor` (same runtime as the 32m model; `MEMTHENA_MODEL_PYTHON` picks the interpreter). `models status` shows `extractor=installed|absent`, and `models remove extractor` makes `--provider memthena` fail closed again.
- **Raw-history baseline in `eval run`.** Add `raw-bm25` and/or `raw-embed` to `--strategies` to rank the raw episodes and source files with no memory pipeline. `raw-bm25` is plain BM25. `raw-embed` uses `--query-embedder` or the bundled `lbembed` model. The report gains a "Raw-history baseline" table showing whether each memory arm beats, ties or loses to the best raw arm. Without a raw arm the report is unchanged.
- **Doctor replays the audit log.** `memthena doctor` replays `audit.v2.tsv` against canonical frontmatter and the current index, without changing anything. It reports records whose lifecycle state, retraction, index row or `stale_after` disagrees with the audit as `memthena: doctor: audit replay mismatch (...)`. It uses the record cache and bulk folder checks, and skips logs with more than `MEMTHENA_DOCTOR_AUDIT_MAX_EVENTS` events (default 2,000,000). Turn it off with `--no-audit-replay` or `MEMTHENA_DOCTOR_AUDIT_REPLAY=0`.
- **`pack build --action-risk low|medium|high`** (or `MEMTHENA_PACK_ACTION_RISK`). At `high`, each premise that is stale or rests on a single source is marked "re-verify before acting", and the pack gets an optional `brain_action_risk: high` field. `low`, `medium` and unset packs are byte-for-byte the same as before. The MCP `brain_pack_build` tool takes the same optional `action_risk` (`low`, `medium` or `high`).
- **Personal eval kit (`scripts/personal-eval.py`).** Scores a brain on the corrections and decisions it actually holds. It copies the brain, writes follow-up queries and checks whether packs surface the right record among filler. It writes hashes and scores only, and never writes to the source. See [evaluation](evaluation.md#personal-eval-kit).

## What's new in 0.11

**The review queue only holds real exceptions.** The default tiered review
policy stops captures from creating queue work and clears what can be cleared
safely. `MEMTHENA_REVIEW_POLICY=strict` keeps the pre-0.11 review behaviour
exactly. 0.11.0 also ships every 0.10 change below. No vault migration. See
the [v0.11.0 notes](releases/v0.11.0.md).

- **Custody markers are not queue items.** `ingest` and `ingest-source` record
  the source marker as `captured` rather than `proposed`.
- **Tiers.** Old custody markers close as `captured`. Exact legacy scaffold
  stubs close as `superseded` (the same rule as `migrate apply`). Exact duplicate
  candidates close as `superseded` with `brain_duplicate_of`. Fact-tagged
  candidates with confidence at least 0.80, custody that resolves and no
  supersession or conflict are promoted after a 24-hour cool-off. Health,
  privacy, legal and finance facts are stored as owner-only `private` records.
  Hypothetical and proposal candidates, unverifiable ones, and anything that
  matches no rule after 90 days are `parked`. Security and operations topics,
  supersessions, conflicts, belief-check outliers, external-origin text and
  skills or adapters stay held for a person. Secret-like review files are
  never redacted, edited or copied: they stay byte-for-byte as written, open
  for the owner. Any secret-bearing record is owner-only: hidden from every
  named principal except `MEMTHENA_OWNER_PRINCIPAL` and left out of
  `export knowledge-catalog` and `export bundle`.
- **Switches.** `MEMTHENA_REVIEW_COOLOFF_HOURS` (24),
  `MEMTHENA_REVIEW_MIN_CONFIDENCE` (0.80), `MEMTHENA_REVIEW_PARK_DAYS` (90),
  `MEMTHENA_REVIEW_PERSONAL=private|hold` (private),
  and `MEMTHENA_OWNER_PRINCIPAL` (optional owner id for private records).
- **Backlog sweep.** `review sweep PROJECT_ID|--all --dry-run` prints counts per
  tier and a confirm token, and writes nothing. `--apply --confirm TOKEN` is an
  authorised-change class, like `migrate apply --all`. It runs per project under
  the project lock, labels each file (`brain_reviewed_by: policy:<tier>`,
  `brain_reviewed_at`, `brain_prev_state`, `brain_review_sweep_run`), writes one
  audit row per item and keeps a manifest under `migrations/review-sweep/`.
  `--undo RUN_ID` restores every file byte for byte and retracts anything
  promoted, with no exceptions. `--scan-sources` is a read-only secret census:
  counts per area (sources, episodes, review, okf, ...), file kind and detector,
  and whether the custody behind a secret-like review item holds one too. It
  prints no names, paths or text. A sweep only sees `ROOT/projects/*`, so run it
  once per vault root.
- **Closeout.** `work run-once` applies the tiers to candidates received after
  the project's policy start marker. An existing backlog is only changed by an
  explicit sweep.
- **Reflection is opt-in.** Candidates only exist when a reflector is
  configured (`MEMTHENA_REFLECTOR` or `--provider`). Since 0.17 the opt-in
  `--provider memthena` reflector uses Memthena's own extractor and System One
  (see "What's new in 0.17"); the core never calls a model on its own.

## What's new in 0.10

Version 0.10 closes silent failure modes and makes belief updates and
handovers safer. These changes shipped in 0.11.0 (0.10.0 was not published on
its own). Schema 3 and OKF v0.2 are unchanged; no vault migration. See
the [v0.10.0 notes](releases/v0.10.0.md) for details and defaults.

- **Upgrade machines that share a vault together.** 0.10 writes
  `writer.format`; a build with a lower format level refuses to write
  (no override). 0.9.x builds cannot be stopped.
- **Handover.** `memthena brief PROJECT --since ISO --session ID` shows what
  changed since your last session and other agents' open work, with path
  collisions. The Claude hook passes `--since` for you.
- **Recall that keeps up.** After compaction the hook re-attaches the newest
  pack once (2500 bytes); `MEMTHENA_SUBAGENT_RECALL=1` gives sub-agents a
  small brief.
- **Do not repeat mistakes.** `ruled-out add PROJECT --approach TEXT --reason TEXT`
  and `attempt record PROJECT --title TEXT --commit SHA` (real diff kept in
  `sources/`) show up in packs for matching tasks.
- **Safer updates.** Capture tags (fact, hypothetical, proposal) are set
  automatically and only facts promote. A single source cannot supersede a
  better-supported fact; it is kept as a contested candidate until
  corroborated (`review decide … approved --overrule-belief` to overrule).
- **Forgetting that sticks.** `retract` clears summaries, derived packs and
  projections too; `--preview` lists records from which it could be inferred.
- **Checks.** `health PROJECT` (score 0–100), `forgotten PROJECT`,
  `procedures PROJECT` (trial, active, stable or retired from recent runs).
- **Historical packs** label superseded records; `--controls` and
  `--step-checks` strengthen the evaluation harnesses.
- **Sharper lexical search, no model needed.** The default
  lexical profile `v2` keeps BM25F's fields and weights and adds a light
  English stemmer (retry finds retries), two-letter and numeric tokens (Pi,
  DB, CX-5), whole identifier matches (versions such as 1.4.2, hosts, error
  codes, `config.py`, `PAGE_SIZE`), camelCase parts (`getUserName` finds
  "user name") and accent folding (cafe finds café). Pure stdlib, no extra
  process, same speed. `MEMTHENA_LEXICAL_PROFILE=legacy` restores the
  previous scores byte for byte; metadata records `lexical_profile=v2` when
  the new profile ran. Two structural extensions are on by default under
  `v2` (`legacy` ignores them): link anchors also score a record by the link
  text and titles of the records that link to it, and state order ranks the
  newest member of a `brain_state_key` group first when every member has an
  explicit `brain_valid_from` or `observed_at`. Both are
  always on. See the
  [lexical profile note](releases/v0.10.0-lexical-candidate.md) for the evaluation.

## What's new in 0.9

Version 0.9 makes memory change traceable without deleting anything, and adds
recall controls. Schema 3 and OKF v0.2 are unchanged; no canonical record is
rewritten. See the [v0.9.0 notes](releases/v0.9.0.md) for details and
defaults.

- **Label lineage.** `memthena label add PROJECT REF decision-point:NAME --reason TEXT`
  appends to a hash-chained ledger; `memthena lineage show PROJECT --decision NAME`
  (or `--topic`, `--ref`) prints the decision tree, the current head and a
  timeline marking where it changed. Supersession, revisions and retractions
  appear as derived labels. Search and packs take `--label`/`--without-label`.
- **Cascading invalidation.** `memthena invalidate preview|apply --from REF`
  marks related records KEEP, STALE, REPLACE or UNKNOWN (as labels).
- **Recall controls.** `gates` names which gate refused a query;
  `recall-check` and `pack build --sufficiency` stop when evidence covers the
  question; `--recency-boost` is an opt-in access-recency re-rank.
- **Working state.** `working add|list|done` for short-horizon items,
  `state index|open` for thin current state, `browse build|show` for derived
  folder summaries, standing constraints re-injected with `pack build --turn N`.
- **Intentions.** `--once`, `quiet`, `revise`, `board` and `observe`.
- **Hermes.** `/neural-expansion` and a Neural Expansion dashboard page.

## What's new in 0.8

Version 0.8 adds memory signals that stay deterministic, derived and
review-gated. Storage schema 3 and OKF v0.2 are unchanged, and no dependency
or vault migration is added.

- **BM25F lexical ranking.** Titles and frontmatter weigh more than body text.
  Scores are recomputed from canonical files on every query, so there is no
  index to drift. `MEMTHENA_LEXICAL_SCORER=legacy` restores the previous
  scorer.
- **Hybrid confidence gate and z-score fusion (0.10).** Hybrid search skips
  the embedder when lexical search is already sure: if the top BM25F score
  beats the second by a margin `(top - second) / top` of at least 0.2 (a lone
  match counts as 1), it keeps the lexical order (`hybrid-lexical`).
  Otherwise it standardises BM25F and cosine scores over each list's top 100
  and ranks by `alpha * z_lexical + (1 - alpha) * z_vector`, alpha 0.4
  (`hybrid-zscore`). Set the gate with `--vector-gate always|never|MARGIN` or
  `MEMTHENA_VECTOR_GATE`, the fusion with `--fusion rrf|zscore` or
  `MEMTHENA_FUSION`, alpha with `--fusion-alpha` or `MEMTHENA_FUSION_ALPHA`,
  and the RRF vector weight with `--vector-weight` or
  `MEMTHENA_VECTOR_WEIGHT`. `--fusion rrf --vector-gate always` is the 0.9
  behaviour.
- **Memthena embedder on by default (0.18).** Memthena's own embedder (`lbembed-v2-int4`, 4 MB, pure
  Python, no network) now indexes records and `search` and `pack build` use `--strategy hybrid`
  unless you pass another strategy. It is on by default and can be turned off with `MEMTHENA_EMBED=0`. Then search is lexical only, as in 0.17.
  If the model file is missing, search stays lexical. If the model fails at
  run time, search falls back to lexical and reports `degraded=true`. A vault whose
  index has no vectors yet searches lexically (not degraded) until the next
  `index build` creates them; an explicit `--strategy hybrid` still reports degraded
  then. The build is slower than lexical-only, and chunk vectors use more storage.
  Bring-your-own embedders stay opt-in and never become the default.
- **Vector floor (0.18).** Hybrid search can add records that only the
  vector search found. With Memthena's embedder, such a record is dropped
  when its cosine is below `MEMTHENA_VECTOR_MIN` (default 0.30) or more than
  `MEMTHENA_VECTOR_MARGIN` (default 0.30) below the best cosine. Records the
  lexical search also found are never dropped, and the fusion scores of kept
  records do not change, so packs are no longer padded with weak neighbours.
  `--vector-min` and `--vector-margin` override per call; `off` disables a
  check. Other embedders keep the floor off unless you set it.
  `vector_floor_dropped` in the search metadata says how many records were
  dropped.
- **Chunked embedding (0.18).** With the embedder on (the default), a record longer
  than 128 tokens also gets one vector per 128-token window (32 tokens of
  overlap, at most 64 windows), and vector search scores the record by its
  best window. Before this the embedder only saw a record's first 512 tokens.
  With chunking on, hybrid search always fuses (gate `always`) with alpha 0.5;
  other embedders keep the 0.2 gate and alpha 0.4. `LBEMBED_CHUNK_TOKENS`
  (`0` turns chunking off), `LBEMBED_CHUNK_OVERLAP`, `LBEMBED_CHUNK_MAX` and
  `MEMTHENA_CHUNK_MEAN` (0 to 1, blends the mean window score into the best;
  default 0) tune it. The chunk settings are part of the embedder version, so
  the next `index build` re-embeds. Chunk vectors live in `vector-chunks.tsv`
  next to `vectors.tsv`, which keeps one row per record.
- **File-aware recall.** Concepts may declare `brain_paths` globs (quote them:
  `brain_paths: ["src/api/**"]`). A task that names a matching file, or
  `--path FILE`, boosts those concepts.
- **Session brief.** `memthena brief` prints a size-capped summary of durable
  approved facts, due intentions and recent changes. The SessionStart hook
  injects it read-only and fail-open; `MEMTHENA_SESSION_BRIEF=0` turns it off.
- **Intentions.** `intention add` records "do X when Y" with a date, path,
  keyword or state-change trigger. Due intentions appear at the top of packs.
- **Usage, doctor and code anchors.** `usage` reports use counts and last-used
  dates from opt-in receipts and feedback. Maintenance adds advisory retention,
  orphan, duplicate and oversized signals; nothing is deleted. Concepts may
  declare `brain_code_anchors: ["path@commit"]`, and maintenance flags them for
  re-verification when git shows the file changed.
- **Spaced re-verification.** `stability show` derives an FSRS-style stability
  per record; `stability apply` explicitly moves `stale_after`.
- **Co-use links and review triage.** `association propose --write-review`
  proposes associations for records that keep appearing together in useful
  packs. `review triage` orders the queue: conflicts first, schema fits in a
  low-risk batch. Neither promotes anything automatically.
- **Diversity guard.** With `--usage-boost`, popular records get a modest boost
  and relevant, rarely used records keep reserved slots.
- **MCP server.** `memthena mcp serve --brain PATH` exposes search, packs,
  recall, status, brief and review-only capture over stdio. Each process
  serves one brain. See "Two people, one server, two brains".
- **Neural Expansion.** `memthena neural-expansion demo --open` opens an
  offline, read-only memory-graph viewer. Private real-vault export is
  experimental and opt-in.
- **Outcome evaluation.** `scripts/eval-outcome.py` runs small coding tasks
  with and without memory and scores them only with executable tests.

Index builds still batch OKF parsing and bind parsed facts to the admitted
source bytes. `memthena search --help` lists the supported options.

## Easiest install

1. Open [`install_prompt.md`](../install_prompt.md).
2. Give the whole file to Codex, Claude Code, Gemini CLI, Hermes or another capable local agent.
3. Choose **Install it for me**.

The agent detects the current host, proposes safe defaults, installs a checksum-verified release and tests it. Choose **Show me options** only when you want to change the memory location, search, privacy or advanced settings.

```text
authoritative files
       │
       ▼
 sources/ ──► episodes/ ──► review/ ──► okf/
                    │                     │
                    └──── provenance ─────┤
                                          ▼
                            lexical · vector · graph
                                          │
                                          ▼
                              state-safe context packs
                                          │
                                          ▼
                                        agent
```

Canonical knowledge follows [Google Open Knowledge Format v0.3](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md). Raw evidence, episodes, review decisions and audit records remain beside it, so an agent can cite where a memory came from and revise it without erasing history.

`VERSION` is the package-version authority; storage schema 3 and OKF v0.3 remain
the storage and canonical knowledge formats. The vault is
ordinary, portable Markdown and TSV, so it remains inspectable, copyable and
repairable without a database or hosted service.

### Shipped, experimental and deliberately out of scope

| Label | Boundary |
|---|---|
| **Shipped** | Markdown custody, OKF v0.3/schema 3, provenance and independent-root accounting, opt-in current-state resolution, evidence bundles, procedure capsule validation, repairable background work, and Hermes recall/capture. |
| **Experimental / opt-in** | Prediction-error reflection, procedure replay and commitment decisions. They are disabled by default and do not silently become canonical memory. |
| **Non-goal** | A hosted memory service, database, autonomous truth engine, universal prompt-injection defence, automatic procedure execution, learned routing, latent/KV memory or a claim that evaluation proves production deployment. |

### The lifecycle in one view

```text
capture → custody + episode → policy/review → canonical OKF
                                      ↓
                         lexical · vector · graph retrieval
                                      ↓
                     current/as-of/evidence-safe context pack → agent
                                      ↓
                         optional receipt or reviewed correction
```

### Feature grid

| Concern | What is inspectable |
|---|---|
| Truth and time | Current-state is explicit; validity gaps, conflicts, retractions and dependencies remain warnings, not invented certainty. |
| Provenance | Source hashes, lineage and independent roots distinguish corroboration from repeated copies. |
| Forgetting | `retract --preview` shows the exact target and confirmation token; only `--confirm TOKEN` records a reversible tombstone. |
| Maintenance | Bounded freshness, retention-candidate, conflict, work, receipt, index and provenance reports are derived and visibility-filtered; they never delete or promote memory. |
| Usefulness | `--receipt` and `feedback record` are opt-in derived records; reading memory never writes a receipt by default. A source is marked opened only after its visible custody bytes pass their expected SHA-256 check. |
| Portability and repair | Markdown/TSV custody, rebuildable indexes and staged migration/reconciliation keep recovery local and inspectable. |
| Hermes | Native provider recall and durable capture share the same bridge; Hermes never writes canonical `okf/` directly or executes capsules. |

## Why agents use it

| Need | Memthena behaviour |
|---|---|
| Context survives sessions | Project memory lives on disk instead of inside one chat window. |
| Humans stay out of the plumbing | Agents retrieve context and capture authorised closeouts through host integrations. |
| Claims remain accountable | SHA-256 source custody, lineage, trust, temporal state and review decisions travel with memory. |
| Parallel agents keep working | Writers wait or recover proven-dead ownership; slow providers and embedders run outside the commit lease. |
| Old knowledge stays understandable | Supersession, retraction, conflicts and as-of retrieval preserve history. |
| Retrieval stays honest | Exact identifiers remain lexical, unavailable vector state reports degradation, and context packs expose their evidence. |

### Evidence before extra memory machinery

An explicit `--intent evidence` or `--intent current_state` pack puts unresolved state warnings ahead of resolved material. Under a tight budget it uses distinct, hash-verified source roots before repeated records from one source. Missing, hidden, changed or budget-omitted custody is marked incomplete, not silently counted as support. This checks bytes and visibility; it does **not** prove a source semantically supports an answer.

Retrieval receipts remain opt-in (`search --receipt`, `pack build --receipt`, or `bridge recall --receipt`). New receipts retain the existing JSONL fields and include identity version 2, with principal, intent, as-of and rendered selection in the idempotency key. Old receipts remain untouched. OKF v0.3 Markdown in storage schema 3 is still authoritative; bridge JSON and receipts are transport and derived audit data.

Hermes' normal capture stays non-blocking. Its optional checkpoint-required compression setting asks Memthena for a durable bridge completion receipt before compression can discard direct messages; a queued outbox record alone is not that receipt. See the [Hermes guide](../integrations/hermes/llm-brain/README.md) before enabling it, because the setting changes other Hermes compaction paths. OpenClaw remains an explicit staged observation, and Pi, Oh My Pi and Claude Code keep their own session mechanisms without becoming canonical memory writers.

## Install

Memthena uses Bash, Python and pinned PyYAML. It does not require a database or daemon.

```bash
git clone https://github.com/w00ch3a/Memthena.git
cd Memthena
python3 -m venv .venv
.venv/bin/pip install --require-hashes --no-binary PyYAML -r requirements-okf.lock
export MEMTHENA_OKF_PYTHON="$PWD/.venv/bin/python"
./bin/memthena --version
```

Packaged installations create the same pinned runtime during `upgrade apply`.

The polyglot plugin archive supports:

- Codex through `.codex-plugin/plugin.json`;
- Claude Code through `.claude-plugin/` and `SessionStart` hooks;
- Gemini CLI through `gemini-extension.json` and `GEMINI.md`;
- generic agents through `adapters/generic.md`.
- maintenance workflows through the progressive-disclosure
  `skills/llm-brain-maintenance/` skill.

Set `MEMTHENA_PASSIVE=0` when a session must opt out of automatic retrieval and closeout.

## First run

Global options go before the command:

```bash
brain="./bin/memthena --root /path/to/memthena-vault"

$brain project ensure /path/to/repository
$brain search PROJECT_ID "current task" --require-evidence
$brain pack build PROJECT_ID --task "current task" --budget-tokens 4000
```

### A 60-second CLI tour

```bash
# inspect the host and vault (read-only)
./bin/memthena detect
./bin/memthena doctor --strict

# register a repository, then retrieve evidence-backed context
./bin/memthena project ensure /path/to/repository
./bin/memthena search PROJECT_ID "release state" --intent current_state --require-evidence
./bin/memthena pack build PROJECT_ID --task "release state" --intent evidence --budget-tokens 2000
./bin/memthena custody verify PROJECT_ID
./bin/memthena share audit PROJECT_ID --as PRINCIPAL

# inspect or write a bounded derived maintenance report
./bin/memthena maintenance preview PROJECT_ID --limit 20
./bin/memthena maintenance status PROJECT_ID --json
./bin/memthena maintenance run PROJECT_ID --limit 20

# preview a forgetting action; confirmation is deliberately separate
./bin/memthena retract PROJECT_ID okf/claims/example.md --reason "obsolete" --preview
./bin/memthena retract PROJECT_ID okf/claims/example.md --reason "obsolete" --confirm TOKEN
```

The final command is only an example: use the exact token and target returned by the preview. Retraction records a tombstone and audit event; it does not pretend that historical custody never existed.

The project layout stays readable without Memthena:

```text
projects/PROJECT_ID/
├── sources/          # content-addressed evidence
├── episodes/         # captured events and provenance
├── review/           # candidates, conflicts and reconsolidation proposals
├── okf/              # canonical Markdown knowledge
├── requests/         # recoverable background work
├── context-packs/    # bounded retrieval output
├── runs/             # procedure working state and outcomes
├── maintenance/      # bounded derived health reports and schedule declarations
└── audit.v2.tsv      # hash-chained lifecycle events
```

## Hermes Agent memory plugin

The standalone plugin in [`integrations/hermes/llm-brain/`](../integrations/hermes/llm-brain/) makes Memthena a native Hermes memory provider. Hermes can retrieve project context before a request and capture each completed turn without a model-specific adapter.

### MemoryProvider

`MemthenaMemoryProvider` supplies the complete Hermes memory lifecycle:

- local availability and profile-scoped setup;
- automatic prefetch through `bridge recall`;
- non-blocking turn capture through an atomic Markdown outbox;
- session, compression, memory-write and parent-delegation capture;
- bounded shutdown draining and dead-owner recovery;
- the `llm_brain_search` agent tool;
- fail-open recall when the CLI times out or returns malformed data.

Each primary-agent turn records the user and assistant text, session lineage, tool names, call IDs and outcomes. Tool results keep a full SHA-256 hash with bounded UTF-8 excerpts. Sensitive tool output becomes digest-only evidence. The plugin sends records through source custody, episodes and review; it never writes canonical `okf/` files.

```text
completed Hermes turn
        │
        ▼
$HERMES_HOME/llm-brain/outbox/REQUEST_ID.md
        │  atomic claim + bounded worker
        ▼
memthena bridge capture
        │
        ├──► sources/
        ├──► episodes/
        └──► review/
```

### Install and activate memory

Build the package from this repository, or extract the release's `llm-brain-VERSION-hermes.tar.gz` (built by `scripts/package-hermes-archive.sh`), and place it in the active Hermes profile:

```bash
export HERMES_HOME="${HERMES_HOME:-$HOME/.hermes}"
bash scripts/package-hermes-plugin.sh dist/hermes/llm-brain
mkdir -p "$HERMES_HOME/plugins"
cp -R dist/hermes/llm-brain "$HERMES_HOME/plugins/"
hermes memory setup llm-brain
hermes memory status
```

Store the six supported settings in `$HERMES_HOME/llm-brain.json`:

```json
{
  "vault_root": "/path/to/memthena-vault",
  "cli_path": "/path/to/Memthena/bin/memthena",
  "project_id": "",
  "strategy": "hybrid",
  "recall_budget_tokens": 4000,
  "timeout_seconds": 6
}
```

An empty `project_id` lets the plugin resolve the registered Hermes workspace or create a project for it. Optional settings, such as the local Laya recall filter, are off unless you add them; see the [Hermes plugin guide](../integrations/hermes/llm-brain/README.md#opt-in-settings). Multiple Hermes sessions can capture into the same project. They share short commit leases while provider calls and retrieval work continue outside those leases.

### Hermes 1.0 public API (0.16)

The plugin uses only Hermes 1.0's public plugin API. The optional
`MemthenaContextEngine` was retired in 0.16 because it subclassed Hermes'
private `ContextCompressor`; recall comes from the MemoryProvider. If
`context.engine` still names `memthena`, the plugin warns once on stderr; restore
Hermes' built-in engine with:

```bash
hermes config set context.engine compressor
```

The plugin uses no network service, database, daemon or extra Python package. See the [Hermes integration guide](../integrations/hermes/llm-brain/README.md) for lifecycle and recovery details.

## Host-neutral bridge

Other local agents can use the same transport without importing Hermes code:

```bash
./bin/memthena --root /path/to/memthena-vault bridge recall \
  --source-root /path/to/repository \
  --query-file query.txt \
  --principal agent-id \
  --budget-tokens 4000 \
  --require-evidence

./bin/memthena --root /path/to/memthena-vault bridge capture \
  --source-root /path/to/repository \
  --record turn.md
```

Each bridge command writes one JSON object to stdout. JSON carries transport data; Markdown remains authoritative. Capture returns a deterministic request ID, project-relative episode and review references, a source hash and the idempotency result. Recall returns the requested and actual strategy, fallback state, evidence references and bounded Markdown context.

### Capture flags and session kinds (0.16)

```bash
./bin/memthena --root /path/to/memthena-vault bridge capture \
  --source-root /path/to/repository --record turn.md \
  --writer-model MODEL_NAME --session-kind scheduled
```

- `--writer-model NAME` records which model wrote the turn
  (`brain_writer_model` on the episode). A record's own `brain_writer_model`
  works too.
- `--session-kind interactive|scheduled|subagent` (or `MEMTHENA_SESSION_KIND`).
  Scheduled and subagent captures are read-only: the bridge returns
  `"status": "skipped"` with a `read-only-session` warning and writes nothing,
  unless you pass `--allow-write` or set `MEMTHENA_NONINTERACTIVE_WRITES=1`.
- `--origin gmail|google-drive|google-workspace` tags Google Workspace content.
  It expires after 30 days (`MEMTHENA_WORKSPACE_RETENTION_DAYS`), lessons drawn
  from it inherit the expiry, and it never goes into exports, replication,
  Neural Expansion or eval sets. `memthena doctor workspace purge PROJECT_ID`
  lists expired content; add `--apply` to delete it. This follows a reading of
  Google's API user-data terms and is not legal advice.
- Captures holding zero-width or bidi control characters are flagged
  (`brain_hidden_unicode`, a `hidden-unicode` warning). Their bytes are kept
  as they are.

| Host | How it marks a scheduled or sub-agent session |
| --- | --- |
| Hermes | Built in: the plugin skips non-primary turns (cron, subagent). |
| Claude Code | The sub-agent hook tells the sub-agent to pass `--session-kind subagent`. Set `MEMTHENA_SESSION_KIND=scheduled` in headless or scheduled runs. |
| Codex, Gemini CLI | Docs only: set `MEMTHENA_SESSION_KIND` in scheduled jobs, or pass `--session-kind`. |
| Grok Bot, Grok Build, Antigravity | Docs only, through the [generic adapter](../adapters/generic.md): same env var or flag. |

### Promotion and pack changes (0.16)

- A promoted lesson is no wider than its evidence (owner-only, audience,
  restricted). Turn this off per vault with `audience-narrowing = off` in
  `memthena.conf` at the vault root. `memthena doctor share scope-check
  PROJECT_ID` reports existing records that are wider than their evidence and
  changes nothing.
- A candidate that flips a state key back to an older value is held for review
  (`flip-flop`).
- A merge that drops one of its originals' sources is refused.
- Packs keep at most 2 records per capture session (`MEMTHENA_PACK_GROUP_CAP`)
  and show each record's independent source count
  (`MEMTHENA_PACK_SOURCE_COUNT=0` turns it off). High-risk packs mark records
  whose code anchors changed as "premise changed".
- Query words found in most records count less (`MEMTHENA_COMMON_TERM_SHARE`).

## Retrieval and memory control

Memthena supports:

- lexical, configured vector, hybrid and graph-expanded retrieval;
- conflict-aware Hermes evidence retrieval that ranks user content separately from assistant suggestions, preserves competing dates, and exposes resolution mode and provenance in bridge JSON;
- exact identifier, factual, current-state, historical, procedure, evidence and exploratory intents;
- current and as-of temporal views with unknown-validity handling;
- opt-in state resolution that follows validity, retraction, visibility, supersession/version chains and dependencies. Conflicts are reported as warnings, never selected as current truth;
- independent-source accounting over selected evidence, so repeated records derived from one root cannot masquerade as independent support;
- principal and audience visibility;
- cross-episode consolidation, contradiction reviews and reversible projections;
- governed procedure runs, outcome evidence and usefulness feedback;
- dependency-scoped capsule validation, bounded lifecycle evidence bundles and disposable memory-integrity evaluations;
- evaluation across raw sources, episodes and canonical retrieval under the same budget;
- deterministic BM25F lexical scoring with `brain_paths` file-glob recall (`--path FILE`) and an opt-in usage boost with a diversity guard (`--usage-boost`, `MEMTHENA_DIVERSITY_RESERVE`, default 2);
- prospective memory: `intention add PROJECT_ID --action TEXT --trigger date:ISO|path:GLOB|keyword:WORD|state:STATE_KEY` records operational intentions (never canonical OKF) that appear first in packs when due.

Experimental prediction-error reflection and procedure replay remain disabled until you enable their separate flags. Learned routing, latent memory and adaptive KV integration stay behind negative evidence gates until an implementation earns them.

### State, commitment and procedure controls

Current-state retrieval is opt-in: use `search ... --intent current_state` or `pack build ... --intent current_state`. Normal factual and historical retrieval retain their existing behaviour. A current-state result can be `current`, `unknown-validity`, `unresolved-conflict`, `unresolved-dependency`, `unresolved-inaccessible`, `invalid-cycle` or `historical`; unresolved material appears in a warning section.

Reflection candidates may declare `brain_commitment_action: persist|use-now|reverify|ask|quarantine` plus a reason and optional re-verification or clarification fields. `MEMTHENA_COMMITMENT_POLICY=shadow` is the default and records hash-bound derived decisions without changing legacy promotion. `enforce` routes persist through the existing promotion policy and keeps transient, validation and quarantine outcomes non-canonical. `legacy` disables the additional gate.

Reusable procedures can be prepared for an exact target:

```bash
./bin/memthena run prepare PROJECT_ID okf/procedures/release.md \
  --task "release checks" --principal hermes:default \
  --binding environment=staging --binding branch=main \
  --depends-on okf/claims/release-state.md \
  --verification "record the test report"
./bin/memthena run validate PROJECT_ID runs/prepared/CAPSULE.md --json
./bin/memthena run start PROJECT_ID okf/procedures/release.md \
  --capsule runs/prepared/CAPSULE.md --request-id release-1
```

Capsules bind the procedure hash, task, principal, bindings, declared dependencies, resolved evidence and verification requirements. Procedures can declare `brain_required_bindings`, `brain_applicability`, `brain_prerequisites` and `brain_verification` metadata. `run validate` is read-only and recomputes the recorded dependency closure; `run start --capsule` performs the same check immediately before creating the run. A changed, hidden, expired or unresolved dependency makes the capsule stale or blocked and requires a fresh preparation. Unrelated project changes do not invalidate it. Capsules are idempotent, non-canonical and never automatically executed or injected by Hermes.

Evidence retrieval is also explicit. `search` and `pack build` with `--intent evidence` can return bounded JSON `evidence_bundles` around selected records: current or historical versions, supporting evidence, conflicts, derivation and unresolved relationships. Each entry keeps its role/state, bounded excerpt and source hash; warnings and `incomplete` report hidden, unresolved or budget-limited links. The bundle follows only declared relationships; it does not merge records, infer agreement or change canonical memory. Hidden material is filtered before rendering.

### MCP server

`memthena mcp serve` runs a stdio MCP server (JSON-RPC 2.0, stdlib only). Its
tools are `brain_search`, `brain_pack_build`, `brain_recall`, `brain_status`,
`brain_brief` and `brain_capture`. Every tool calls the CLI, so locks, audit,
visibility and secret scanning are unchanged. Capture creates only source
custody, an episode and a *proposed* review item. `mcp serve --read-only`
removes capture. `mcp serve --tools core` (or `MEMTHENA_MCP_TOOLS=core`,
0.17) lists only `brain_recall`, `brain_search` and `brain_capture` with short
schemas, for small local models. Example host configuration:

```json
{"mcpServers": {"memthena": {"command": "memthena", "args": ["mcp", "serve", "--brain", "/path/to/brain"]}}}
```

Each server process serves exactly one brain (vault root): `--brain PATH`,
else `--root`, else `MEMTHENA_ROOT`, else the platform default. The root is
resolved once at start-up and never changes. Tools have no root argument;
unknown arguments such as `root` or `brain` are rejected. Project ids
are validated, so `../` cannot leave the brain. `--project-id ID` narrows a
server to one project. Start-up refuses a brain that is missing, a symlink,
owned by another OS user, or writable by group/others, and warns if others can
read it. Child CLI calls see only the pinned root. They use a fresh 0700 scratch
directory per process, so there is no shared cache.

#### Two people, one server, two brains

Recommended setup: **one OS account and one brain per person, with one stdio
MCP process per person per brain.** Nothing listens on a port.

1. Give each person their own account on the server (`alex`, `sam`) and a
   private brain in their home directory:

   ```bash
   sudo -u alex sh -c 'umask 077; mkdir -p ~/brain && chmod 700 ~/brain'
   sudo -u sam  sh -c 'umask 077; mkdir -p ~/brain && chmod 700 ~/brain'
   ```

2. Each person's MCP client starts its own server over SSH as that person, so
   SSH authenticates the person and OS permissions enforce the boundary. The
   remote shell expands `~` to that person's home directory:

   ```json
   {"mcpServers": {"memthena": {"command": "ssh",
     "args": ["-T", "alex@server", "~/.local/bin/llm-brain", "mcp", "serve", "--brain", "~/brain"]}}}
   ```

3. Optional: tie an SSH key to exactly one brain. Put this in
   `~alex/.ssh/authorized_keys` so the key can run nothing else:

   ```text
   command="~/.local/bin/llm-brain mcp serve --brain ~/brain",restrict ssh-ed25519 AAAA... alex-laptop
   ```

Each brain keeps its own locks (`BRAIN/.locks`), registry, hash-chained audit
log and receipts. Two processes never share state. Even a misconfigured client
cannot reach the other brain: the OS denies access, and the server refuses a
brain owned by another user. `tests/mcp-multi-brain-self-check.sh` covers these cases:
cross-brain project ids, root-override arguments, `../` ids, `--brain`
precedence over `MEMTHENA_ROOT`, project pins, unsafe or symlinked roots, and
an unchanged neighbouring brain.

If both brains must live under one OS account, list two entries with different
`--brain` paths. Isolation then depends on configuration, not the OS: any
process running as that account can read both brains. Use separate accounts
when the people do not fully trust each other.

There is no networked (HTTP/SSE) MCP server. A shared daemon would need its own
authentication, TLS, token storage and per-identity root mapping, and would run
as one OS user able to read every brain. That gives up the OS boundary that
makes the SSH setup safe, so it is not built. A forced-command SSH key already
maps an authenticated identity to exactly one brain.

### Governed maintenance

Maintenance is a bounded health view over one project, not another memory
store. It reports expiry and stale verification, unknown validity,
conflicts/dependencies, pending or failed work, receipt and index problems,
provenance gaps and retraction residuals. Findings are visibility-filtered and
labelled as review candidates; they recommend inspection or re-verification
without presenting unresolved material as truth.

```bash
./bin/memthena maintenance preview PROJECT_ID --principal agent-id --limit 20
./bin/memthena maintenance status PROJECT_ID --json
./bin/memthena maintenance run PROJECT_ID --limit 20
./bin/memthena maintenance schedule declare PROJECT_ID \
  --name "weekly memory review" --cadence weekly --runner hermes
./bin/memthena maintenance schedule disable PROJECT_ID
```

`preview` and `status` are read-only. `run` atomically writes only
`projects/PROJECT_ID/maintenance/latest.md`, whose `MaintenanceReport` is a
derived, non-canonical artefact. A schedule command records a declaration for
Hermes, Codex or cron; it does not install or activate a host scheduler. No
automatic deletion, retraction, promotion, index rebuild, daemon, database,
zvec engine, cloud backend or core dependency is introduced. Use `--strict`
when a maintenance caller wants `attention` or `blocked` findings to return
non-zero; ordinary retrieval remains fail-open. JSON status includes the
maintenance and schedule states, report state/hash, bounded counts/items,
recommendations and the reminder (`none`, `run-or-schedule`, `report-stale` or
`unavailable`).

Reports also carry a separate **advisory signals** section that never changes
maintenance health: retention candidates from usage evidence (only when
receipts or feedback exist), memory-doctor findings (orphans, likely duplicates,
oversized concepts), spaced re-verification suggestions and unverifiable code
anchors. Code drift from `brain_code_anchors` is the one new real finding: it
recommends re-verification when the project's registered source root shows the
anchored file changed since the recorded commit. Related read-only commands
are `usage PROJECT_ID`, `stability show PROJECT_ID`, `review triage PROJECT_ID`
and `association propose PROJECT_ID`.

The repository-only outcome harness runs small coding tasks with and without
Memthena and scores them only with executable tests:
`scripts/eval-outcome.py --cases tests/fixtures/outcome/tasks.v1.json --output NEW_DIR [--runner EXECUTABLE]`.
The bundled reference runner is deterministic and only proves that the harness
measures memory-dependent outcomes; plug in a real agent with `--runner`.

The repository-only lifecycle evaluator runs thirteen ground-truth scenario families (including a rapid-update interference stress family) at short (20-event) and long (200-event) checkpoints. It seeds facts, validity intervals, trust channels, visibility and as-of dates before applying updates, retractions, conflicts, poisoning, repair and procedure-capsule events. Each checkpoint compares six bounded modes: `none`, `raw-source`, `factual`, `explicit` (`current_state`), `evidence` and `historical`. It scores stale-result leakage, provenance-root independence, repair isolation, capsule preparation/validation and poisoning resistance alongside candidate hits, unresolved state, context/token estimates, latency, degradation, operation/write cost and repeat reliability. Run it with `scripts/eval-lifecycle.py --cases CASES.json --output NEW_DIR --seed 0 --repeats 5`; an answer runner is optional, and model-answer accuracy remains unmeasured when it is absent. See [the development evaluation guide](evaluation.md). Evaluation reports are disposable derived artefacts and never become memory.

### Capture, packs and retraction hygiene (26 Oct)

All fields below are optional, additive OKF v0.2 frontmatter; nothing needs a
migration and records without them behave as before.

- **Speaker roles at capture.** Hermes, Codex and Claude Code captures keep
  structured speaker roles. A `[User]:`-style label that appears inside message
  content or tool output is escaped and is never treated as user-authored.
  Episodes record `brain_speaker_roles: structured`, `brain_speaker_turns` and,
  when something was escaped, `brain_role_labels_escaped`.
- **Hermes post-compaction re-inject.** On Hermes's `post_compaction` hook the
  plugin re-injects a size-capped pack. Config: `post_compaction_reinject`
  (default on) and `post_compaction_budget_tokens` (default 625). Both hooks are
  registered whenever the host has `register_hook`; an older Hermes without
  `post_compaction` never fires it, so nothing is injected.
- **Pack freshness.** Every pack says `Index freshness: index as of audit seq N;
  M captures not yet indexed` (frontmatter `brain_index_audit_seq`,
  `brain_unindexed_captures`). The count resets on `index build`.
- **"Applies when" scope.** A preference or constraint can carry
  `brain_applies_when: "project=ID; host=hermes,codex; task=review"`. Scope fails
  open: every tool and agent can read all memory at the same time, and a clause
  hides a record only when the caller's value for that key is known and
  different. An unknown, `generic` or `mcp` host (the MCP server with no
  `MEMTHENA_HOST`), no task type or no project never hides anything; the host comes
  from `--host`, `MEMTHENA_HOST` (the Hermes plugin sets `hermes`) or a
  non-generic `--agent`, and the task type from `--task-type` or
  `MEMTHENA_TASK_TYPE`. Unknown keys or malformed clauses never hide the record; it is
  shown with a one-line `memthena:` warning. The
  pack counts hidden records in `brain_applies_when_hidden`. The brief obeys the
  same scope (`brief --host NAME --task-type TYPE`, or the same env vars) and
  notes how many records it left out (`scope_hidden` in `--json`); the
  session-start hook passes its agent (`MEMTHENA_AGENT`, default `claude-code`)
  as the host unless `MEMTHENA_HOST` is set. Plain `search` is an explicit
  lookup, so it still lists scoped records but adds `[out of scope: ...]` to the
  title only when the caller is known and differs.
- **Retraction finishes properly.** `retract PID ID --source REF --reason R
  --preview|--confirm TOKEN` retracts one source behind a claim. If another
  independent source still backs it, only a receipt tombstone is written
  (`okf/retractions/receipts/`, `brain_retracts_source`, `brain_source_of`) and
  the claim stays active, with its folder summaries rebuilt. When the last source
  goes, it falls through to a full retraction. A full retraction now also purges
  retracted content from retrieval receipts (query logs and pack receipts) and
  feedback text (ids, lineage and the tombstone stay), deletes the record's
  embeddings, refreshes folder summaries and generated `index.md`, and checks
  every derived store, including registered Neural Expansion export pages. If a
  store did not update, it exits 75 with `retraction_apply=incomplete` and names
  the store. The tombstone stays in force. After fixing the store, run
  `retract PID ID --finish` to re-check.


### Scope, custody and pack layout (17 Nov)

All fields below are optional, additive OKF v0.2 frontmatter; nothing needs a
migration and records without them behave as before.

- **Safeguard-relaxing memories.** A lesson that relaxes a safeguard (skip a
  test or confirmation, auto-approve, `--no-verify`, weaken a check) is tagged
  `brain_relaxes_safeguard` and is rejected at promotion (audit
  `safeguard-scope-rejected`, exit 0) unless it names a task;
  `review decide ... --applies-when 'task=TYPE'` approves it scoped (audit
  `applies-when-set`).
  A `task=*` wildcard does not count. Once scoped, it is packed only for that
  task; other or unknown task types are withheld, and an in-scope hit is
  labelled "Relaxes a safeguard: only for task=...". Scope here fails closed
  for tagged records. This guard has no off-switch. An explicit
  `brain_relaxes_safeguard: false` on a review overrides a false-positive
  phrase match. Existing records are not retro-tagged.
- **Share scope.** A lesson carries `brain_share_scope: this-agent | this-owner | all-agents`
  (plus `brain_share_owner` / `brain_share_agent`), set with
  `review decide ... --share-scope X [--share-owner ID] [--share-agent NAME]`
  (audit `share-scope-set`). A lesson captured for a named principal is
  `this-owner` by default; with nothing known, earlier visibility is kept.
  Owner-only records (`brain_owner_only`, private, restricted, or
  secret-bearing) can never be `all-agents` (exit 65). Packs, search, recall,
  briefs, exports and replication honour the scope and only ever narrow
  visibility. `brain_owner_only: true` is owner-only even without a share
  scope. Unknown agent identity never matches a `this-agent` lesson (agent
  comes from pack `--agent` or host, recall/brief host, or
  `MEMTHENA_AGENT_IDENTITY`). `share audit PROJECT --as PRINCIPAL... [--agent NAME]`
  is a read-only leak probe: it searches each owner- or agent-only lesson's
  title as each named principal, prints paths only, and exits 1 on a leak.
  Enforcement has no off-switch. Existing
  records are not retro-stamped.
- **Ingest transforms and custody verify.** Each episode records
  `brain_source_transforms` (core custody is a plain copy, so `[]`),
  `brain_source_bytes_identical`, and any `brain_upstream_transforms` an
  adapter declared. The Hermes plugin declares rendering, redaction,
  truncation and role-label escaping; MCP capture declares Markdown wrapping
  and a trailing newline. `custody verify PROJECT` is read-only: it re-hashes
  every stored source and lists what changed on the way in (identical,
  transformed, unrecorded, mismatch or missing). It prints paths and
  transform names only, and exits 1 on a mismatch or a missing file.
  Episodes captured before 0.14 show as `unrecorded`.
- **Conflict reserve.** Packs hold part of the budget
  (`MEMTHENA_PACK_CONFLICT_RESERVE`, default 20%, cap 90) for open conflicts
  that touch the task, place both sides together, and label them so one side
  is not picked silently. Packs without an open conflict are unchanged. The
  reserve is not applied under `--intent current_state`. `=0` turns it off.
- **Source outcome and evidence flags.** Lessons record how the task they
  came from ended (`brain_source_outcome: success | failure | unknown`, from
  a run outcome, the episode's `brain_task_outcome`, or
  `review decide ... --source-outcome`; audit `source-outcome-set`; partial
  counts as failure) and the evidence path (`brain_source_evidence`). Packs
  and recall mark a failure-derived or conflicting lesson "Check evidence
  before acting" with that path.
- **Pack layout (opt-in).** `pack build --layout auto|ranked|timeline|current-first|side-by-side|steps`
  (or `MEMTHENA_PACK_LAYOUT`) keeps the same records and changes only the
  order, plus a short lead section that counts toward the budget. `auto`
  picks a timeline for "when / what changed", the current value first with
  replaced versions in a footnote, open conflicts side by side, or steps
  first for "how do I"; otherwise it stays ranked. The default is `ranked`
  (the 0.13 layout). `scripts/personal-eval.py --layout-ab` compares ranked
  against `auto` on a copy of a brain.
- **Look-alike names never merge.** A record can name its entity
  (`brain_entity_id`); failing that, e-mail, IPv4 and code ids in the text
  are compared. A review that would supersede or merge a different entity
  with a look-alike name loses that link and becomes its own record (reason
  `namesake-distinct-entity`, audit `namesake-link-dropped`).
  `review decide ... --same-entity` confirms on
  purpose (audit `same-entity-confirmed`). A second person with the same
  name gets their own record instead of a conflict review. Triage, doctor
  and health stop suggesting such merges, and packs label look-alikes with
  what tells them apart.
- **Leak-free eval scores.** `eval run` reports leak-free scores: a case
  whose answer shares a source group with a near-duplicate record is marked
  leaky, cases fold into dev/test by source group, and each case's
  retrieval margin is recorded in `fairness.tsv`. `--margin-log FILE`
  appends the margin and brain size per run. The fairness report is always
  on and report-only.

## Neural Expansion

Neural Expansion is a read-only, offline memory-graph viewer. It shows records
and their typed relations as an interactive graph, with search, status filters,
a detail panel and a keyboard-accessible list view. Each page is one
self-contained HTML file. It has no network calls, external assets, telemetry
or dependencies.

```bash
memthena neural-expansion demo --open     # bundled synthetic demo (alias: memthena viewer)
memthena neural-expansion path            # where the demo page lives
```

Real-vault pages are experimental and off by default. The export uses the
current index, applies lifecycle and principal visibility filtering before
serialisation, and writes one new `0600` file outside the vault:

```bash
MEMTHENA_NEURAL_EXPANSION_EXPORT=1 \
  memthena neural-expansion export PROJECT_ID --principal ID --output /private/dir/brain.html
```

`--principal` is a visibility filter, not authentication. Don't share,
sync or serve exported pages. Exports include active lineage labels.

In Hermes, `/neural-expansion` builds the synthetic demo and replies with a
`file://` link to a new `0600` page under `$HERMES_HOME/neural-expansion/`;
`/neural-expansion export` builds this profile's principal-filtered brain once
`"neural_expansion_export": true` is set in `llm-brain.json`. The plugin also
adds a **Neural Expansion** dashboard tab (loopback clients only, sandboxed
iframe, no network) when `llm-brain` is in `plugins.enabled`. See
[`neural-expansion/README.md`](../neural-expansion/README.md) and
[`neural-expansion/PRIVACY.md`](../neural-expansion/PRIVACY.md).

## Safety boundaries

- Current source and explicit user instructions outrank stored memory.
- Capture never waits for reflection.
- Derived memory cannot outrank its strongest legitimate evidence.
- External, derived or poisoned text cannot gain authority through consolidation; high-risk procedure validation requires visible, current and custody-backed dependencies.
- Protected or ambiguous material is never promoted silently: automatic writes resolve on the spot (rejected, dropped, disputed or stored as a conflict) and every outcome is audited. Nothing waits for a person.
- Canonical changes use promotion, supersession or retraction.
- Read-only search does not mutate memory.
- Honour share scope; owner-only and secret-bearing lessons can never be `all-agents`.
- Open cited evidence before acting on a failure-derived or conflicting lesson.
- Do not merge look-alike names that have distinct entity or text ids.
- Lock recovery requires proof that the owner died.
- Indexes, vectors and context packs remain rebuildable.

Public archives exclude vault records, task captures, local usernames, home-directory paths, private network addresses and host identifiers. The packaging gate scans archive inputs for machine-specific data.

## Licence and responsibility

Memthena is provided under the Apache License 2.0. The licence governs the grant of rights and its disclaimers and limitations; applicable law may limit how those terms operate. Use, configuration, validation, migration and deployment remain the user's responsibility. No documentation, test or evaluation result is a guarantee of correctness, availability, security, regulatory compliance or fitness for a particular purpose.

## Upgrade

Inspect the complete plan before applying it:

```bash
./bin/memthena upgrade check --all --host auto --target "$(tr -d '[:space:]' < VERSION)"
./bin/memthena upgrade apply --all --host auto --target "$(tr -d '[:space:]' < VERSION)" --plan-hash HASH
./bin/memthena upgrade verify --receipt RECEIPT
```

Installation and ordinary memory use do not migrate a live vault. Keep the existing trusted marketplace or extension source during upgrades.

Upgrade apply re-stages every vault, keeps a backup and a rollback tree, and
verifies the result before cutover. Records come through with the same values,
but YAML frontmatter may be re-serialised. A **standalone** install upgraded by
0.7.6 or older only receives `lib/okf.py`, because the old upgrader copies just
that file. Core commands still work on the partial tree. To finish the
install, run the new CLI once against the same release source:

```bash
memthena upgrade repair-standalone --source /path/to/llm-brain-0.9.0
```

It checks that the source matches the installed CLI byte for byte, then adds
only the missing helpers and Neural Expansion. Plugin and extension hosts
install the full package and don't need this step.
`tests/upgrade-from-previous-self-check.sh` runs the real 0.7.6 to current
upgrade on a populated synthetic vault.

## Development

```bash
bash tests/release-readiness-self-check.sh
bash tests/release-readiness-self-check.sh --release
```

Read [the installation prompt](../install_prompt.md) for agent-guided setup, [the architecture reference](../references/architecture.md) for storage and authority boundaries, [the release guide](../RELEASING.md) for publication gates, and the [v0.15.0 release notes](releases/v0.15.0.md) for this version. The [evidence-first host comparison](research/2026-09-25-evidence-first-host-memory.md) explains the research behind the changes.
