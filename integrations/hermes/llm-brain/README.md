# Memthena for Hermes Agent

Memthena was formerly called LLM-Brain. The Hermes provider id, plugin directory and settings file keep the `llm-brain` name in 0.15, so existing profiles keep working unchanged.

This standalone plugin connects Hermes Agent to a local Memthena vault. Hermes receives automatic project recall and durable turn capture while Markdown remains the source of truth.

The current release uses OKF v0.3 canonical records in storage schema 3. Hermes defaults remain unchanged: factual prefetch through the MemoryProvider and the native `compressor`; current-state and evidence retrieval are explicit caller choices.

## Components

### `MemthenaMemoryProvider`

Hermes activates the provider through `hermes memory setup llm-brain` and `memory.provider: llm-brain`. It supports:

- local availability checks and profile-scoped configuration;
- pre-request recall through `memthena bridge recall`;
- non-blocking turn capture through `memthena bridge capture`;
- session switch/end and pre-compression capture, with optional checkpoint API v2;
- built-in memory-write and parent-delegation capture;
- an atomic, recoverable Markdown outbox;
- bounded shutdown draining;
- the `llm_brain_search` agent tool.

Primary-agent turns store full user and assistant text plus session, principal, platform and delegation lineage. Tool evidence stores names, call IDs, outcomes and result hashes. Each safe excerpt is capped at 8 KiB, with a 64 KiB total cap per turn. Sensitive results keep the hash and call lineage without content-derived paths, status text or excerpts.

The provider captures evidence into `sources/`, `episodes/` and `review/`. It cannot write `okf/` directly.

The existing selector contract is unchanged: the provider name is `llm-brain`, the six configuration keys are `vault_root`, `cli_path`, `project_id`, `strategy`, `recall_budget_tokens` and `timeout_seconds`, and saved configuration is loaded without rewriting. Automatic provider prefetch always uses factual intent in this release. The `llm_brain_search` tool accepts an optional `intent` of `factual`, `current_state`, `historical`, `procedure`, `evidence` or `exploratory`; `current_state` and lifecycle evidence bundles are never selected implicitly. Explicit evidence intent adds structured `evidence_bundles` entries with role, state, excerpt, source hash, warnings and incomplete markers. New state, relation and independent-source fields in bridge JSON are additive and older Hermes installations may ignore them.

### Hermes 1.0 public plugin API

The plugin imports only names on Hermes 1.0's public plugin API
(`hermes_cli/data/plugin_api.json`) and uses only public `PluginContext`
methods; `tests/hermes-public-api-self-check.sh` enforces this against a vendored
copy of that list and, when a Hermes 1.0 checkout is available, Hermes' own
`plugin_validate_private_imports` check.

The optional `MemthenaContextEngine` was **retired in 0.16**. It subclassed
Hermes' private `ContextCompressor`, which a public-API plugin cannot do without
re-implementing Hermes compaction. Recall comes from the memory provider
(prefetch, plus the `post_compaction` re-injection). If `context.engine` still
names `memthena` or `llm-brain`, the plugin prints one warning on stderr; run
`hermes config set context.engine compressor`. Any fallback the plugin takes
(for example no public redactor to restore scrubbed turns) warns on stderr
instead of failing silently.

### Optional governed maintenance

Maintenance is an explicit Memthena CLI workflow, not a Hermes memory
provider feature. `maintenance preview` and `maintenance status` are
read-only; `maintenance run` writes only the bounded derived report under the
project's `maintenance/` directory. Reports cover freshness, retention
candidates, conflicts, work, receipts, indexes, provenance and retraction
residuals, while visibility filtering prevents restricted details from
appearing in output. They never delete, retract, promote, rebuild or inject
memory.

Host-native scheduling is optional. A `maintenance schedule declare` command
records an operator declaration for Hermes, Codex or cron; it does not install
or activate a scheduler. A recent successful report, not the declaration, is
the evidence that maintenance ran. Use the [maintenance skill](../../../skills/llm-brain-maintenance/SKILL.md)
for the manual workflow. This adds no change to the provider name, six-key
selector configuration, factual prefetch default or fail-open behaviour.

## Install

```bash
export HERMES_HOME="${HERMES_HOME:-$HOME/.hermes}"
bash scripts/package-hermes-plugin.sh dist/hermes/llm-brain
mkdir -p "$HERMES_HOME/plugins"
cp -R dist/hermes/llm-brain "$HERMES_HOME/plugins/"
hermes memory setup llm-brain
hermes memory status
```

Create `$HERMES_HOME/llm-brain.json` when the vault or CLI is outside the normal search paths:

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

These six keys are the selector configuration that `hermes memory setup` writes. An empty project ID resolves the registered Hermes workspace or creates a project for it. Other keys are ignored unless they are one of the opt-in settings below; setup rewrites keep any other keys already in the file (for example ones owned by a companion integration) and never write the opt-in settings as defaults.

### Opt-in settings

Add these to `llm-brain.json` by hand only when you need them. Absent keys keep the default behaviour.

| Key | Default | Purpose |
| --- | --- | --- |
| `laya_url` | `""` (off) | Local Laya typed-decisions endpoint used to filter recall. Blank disables the filter. |
| `laya_model` | `laya-typed-decisions` | Model name sent to that endpoint. |
| `laya_timeout_seconds` | `4` | Per-request timeout for the endpoint. |
| `laya_max_candidates` | `4` (maximum 4) | Recall results larger than this are passed through unfiltered. |
| `laya_min_relevance` | `0.55` | Minimum relevance probability for a result to be kept. |
| `laya_min_margin` | `0.1` | Minimum gap between the weakest kept and strongest dropped result; smaller gaps keep the original recall. |
| `context_window` | `0` (off) | The model's context window in tokens (0.17). When set (at least 512), recall and post-compaction budgets are capped at `MEMTHENA_MEMORY_SHARE` percent (default 15) of it, never below 300 tokens. |

**Laya recall filter.** When `laya_url` is set, each recall with between one and
`laya_max_candidates` results is sent to the endpoint as a bounded typed-decision request: the query (384 characters) and, per candidate, path, title, a 240-character excerpt and the recall score, with sensitive-looking text redacted first. The endpoint answers one `choice` triage question and one `noul` relevance probability per candidate. Results at or above `laya_min_relevance` are kept and the recall context is trimmed to them, preserving the recall header, supporting evidence and state warnings. The decision is recorded in an additive `local_laya` field.

The filter is fail-open. Recall is returned unfiltered, with `local_laya.status` set to `unavailable`, `ambiguous` or `candidate_limit`, when the endpoint times out, refuses the connection, redirects or returns a malformed or out-of-range answer, when no clear margin separates kept and dropped results, or when there are too many candidates. The endpoint must be `localhost` or a loopback, private or link-local IP literal (for example `http://localhost:8080/decide`); public addresses, other hostnames, embedded credentials, proxies and redirects are refused. The filter applies to automatic recall and to the `llm_brain_search` tool, and can add up to `laya_timeout_seconds` to a recall.

**Bridge timeouts.** Each bridge call runs in its own process group. When `timeout_seconds` expires the whole group is stopped, so a timed-out recall or capture leaves no CLI processes behind holding or waiting for the vault lock on slow (for example NAS) storage. Bridge calls also set `MEMTHENA_LOCK_WAIT_SECONDS=2` unless the environment already sets it, so lock contention fails quickly and capture retries from the outbox.

## Capture lifecycle

Each deterministic request ID identifies one Markdown record:

```text
pending → running → committed
                 └→ failed → retry
```

Records live under `$HERMES_HOME/llm-brain/outbox/`. A short-lived standard-library worker claims a record, calls the CLI outside the project commit lease, then moves the record to `committed/`. A dead owner leaves recoverable Markdown. Replaying a committed request does not create another episode.

Hermes keeps working when recall times out or returns malformed JSON. Capture failures stay in the outbox with bounded attempts and error state.

By default pre-compression observation is best-effort and non-blocking. The outbox is durable work, but writing it is **not** a bridge completion receipt. On Hermes builds with checkpoint API v2, an operator may explicitly set `compression.checkpoint_required: true`. In that mode Memthena synchronously captures Hermes' normalised direct user/assistant messages and returns success only after `bridge capture` reports a matching request ID, episode reference and source hash. Failure raises so Hermes keeps the uncompressed transcript for retry. Sensitive direct text is redacted before custody; that is a privacy boundary, not lossless transcript backup. Worker threads preserve the active Hermes profile context; older Hermes builds use a standard-library fallback.

This setting is not needed for ordinary use. Hermes documents that required checkpoints disable server-native compaction, micro-compaction and `codex_app_server` compaction paths; verify the host's desired compression behaviour before enabling it. No Memthena selector configuration change is required.

Each turn record carries `brain_writer_model` when Hermes passes the model (at
`initialize` or `on_turn_start`), and the episode keeps it (0.16). Cron and
subagent turns are not captured.

### Hermes 0.23 provider contract

- **Resume.** `initialize()` reads `resumed` and `message_count` (older Hermes omits them). A fresh session writes nothing at start-up. A resumed one also writes nothing new: it only finishes captures a previous process left pending or claimed in the outbox.
- **Turn start.** `on_turn_start()` keeps the turn's `model`. After a resume, `previous_message` re-warms the recall the old process would have queued, so the first turn has context to fall back on.
- **Prefetch deadline.** Hermes abandons an external prefetch after 8 seconds. `prefetch()` answers within `prefetch_deadline_seconds` (default 6.5, max 7.5); a slower recall returns the context warmed after the previous turn, labelled as such, instead of nothing.
- **Subagent forks.** Hermes gives a fork a provider only for the required checkpoint and does not gate it. The checkpoint is saved for every context (forks are labelled `agent_context: subagent` with their `parent_session_id`), list content keeps its text parts, and a window with no direct messages is an empty, complete checkpoint. Nothing here raises just because the caller is a fork, so a fork's compaction is never blocked by context alone. Fork turn writes and recall stay off.
- **Secrets.** Hermes scrubs recognised secrets before every provider hand-off, even with `security.redact_secrets: false`, so the provider sees `sk-pro...abcd`, not the value. By default such a capture is kept as handed over and labelled `egress_scrubbed` so it is never mistaken for the original. With `raw_secret_custody: true` the provider restores each scrubbed message from Hermes' own local session store (read-only, exact match after re-running Hermes' scrub, nothing guessed), and the capture is stored byte for byte as `brain_sensitivity: restricted`, `brain_owner_only: true`, file mode 0600. Restricted records never render in recall, packs or exports. The core keeps such a record only when the bridge runs with `MEMTHENA_SECRET_CUSTODY=owner-only`, which the provider sets when the option is on; otherwise the secret scanner blocks it as before.
- **Host memory snapshot (opt-in).** With `snapshot_host_memory: true`, each new primary session (not a resumed one or a subagent) copies Hermes' always-on `memories/MEMORY.md` and `USER.md` into source custody in the background, with the session id. The files are only read. `memthena host-memory diff PROJECT --host hermes` shows what Hermes changed or dropped between sessions. A file that matches the secret scanner is recorded as `blocked-secret` and not copied.

## Host-neutral bridge

Other local agents can use the same JSON transport:

```text
memthena bridge recall --source-root PATH --query-file FILE --principal ID --require-evidence
memthena bridge capture --source-root PATH --record FILE
```

JSON is transport only. Source custody, episodes, reviews and canonical OKF remain Markdown in the vault.

`evidence_opened` means a visible custody source was read and its expected SHA-256 matched while rendering, not merely that a reference appeared in search. `evidence_incomplete` covers hidden, missing, changed, unverified and budget-omitted sources. These flags prove custody, not that an answer is semantically correct. New opt-in retrieval receipts retain their v1 JSONL shape, add identity version 2 and include rendered selection, principal, intent and as-of in idempotency; existing saved receipts are unchanged.

Current-state context keeps unresolved records in the bounded `context_markdown` warning section. Malformed JSON, unsupported fields and bridge timeouts remain fail-open. The MemoryProvider continues durable capture while the ContextEngine is selected, and remains suppressed as an injector in that mode. Native Hermes compression, token accounting, model switching, message ordering and tool-call/result pairing are untouched. Procedure capsules are prepared and started explicitly through the CLI; Hermes does not execute or inject them.

When a caller requests `intent: evidence`, the bridge includes bounded lifecycle `evidence_bundles` around selected records. Supporting, conflicting, historical, superseded and unresolved evidence remains labelled and source-bound; each entry carries its role/state, bounded excerpt and source hash, while `warnings` and `incomplete` report unresolved, hidden, truncated or budget-limited relationships. Hidden records are filtered before context or counts are rendered. The bundle is derived context, not canonical memory, and it cannot grant authority to external or derived text. Capsule dependency validation is likewise a CLI guard: Hermes does not prepare, validate, approve or execute capsules. These additions leave factual prefetch, the six configuration keys and the provider/ContextEngine single-injector contract unchanged.

## Runtime footprint

The adapter uses Python's standard library, Hermes' existing interfaces and the Memthena CLI. It adds no daemon, database, network service, zvec engine or Python dependency; the opt-in Laya filter is a standard-library client for a local endpoint you run yourself. Memthena's core remains OKF v0.3 and storage schema 3; any optional host-native scheduler is outside the core.

Retraction and receipts remain CLI-controlled: preview a canonical target with `retract ... --reason TEXT --preview`, then use the returned token with `retract ... --reason TEXT --confirm TOKEN`; `search ... --receipt` is opt-in and derived. The plugin never executes these actions automatically. Memthena is provided under Apache License 2.0; applicable-law limits apply, and use, validation and deployment remain the user's responsibility without guarantees of correctness, security or fitness.

## Neural Expansion in Hermes (0.9)

- `/neural-expansion` builds the synthetic demo and replies with a `file://`
  link to a new owner-only (`0600`) page in
  `$HERMES_HOME/neural-expansion/` (directory `0700`).
- `/neural-expansion export` builds this profile's brain, principal-filtered
  and read-only, with lineage labels. It is off until `llm-brain.json` sets
  `"neural_expansion_export": true`; the CLI's own export gate still applies.
- The package also contains `dashboard/` (manifest, `dist/index.js`,
  `plugin_api.py`). Hermes' dashboard shows a **Neural Expansion** tab and
  mounts `/api/plugins/llm-brain/` only when `memthena` is in
  `plugins.enabled`. The API answers loopback clients only and returns the
  page for a sandboxed iframe with a no-network CSP.
- Hermes Desktop does not show dashboard plugin tabs. The package ships a
  desktop half, `desktop/plugin.js`, which Desktop copies into
  `~/.hermes/desktop-plugins/llm-brain/` on the machine running the app. Turn
  it on in **Capabilities ▸ Plugins**; a **Neural Expansion** item then
  appears in the sidebar and command palette. It fetches the page from the
  connected backend's `/api/plugins/llm-brain/view` (so memthena must be in
  that backend's `plugins.enabled`) and shows it in a sandboxed iframe.
- Profiles: the dashboard serves tab assets (`/dashboard-plugins/llm-brain/...`)
  using the dashboard process's own home, normally the root `~/.hermes`, even
  when the UI is scoped to a profile. If memthena lives in a named profile
  (for example `~/.hermes/profiles/<name>`), add `memthena` to
  `plugins.enabled` in both that profile's `config.yaml` and the root
  `~/.hermes/config.yaml`; otherwise the tab is hidden or its script 404s.

## Using 0.14 memory features

Use these during ordinary work. Commands are read-only unless noted as a review
decision; those need the same write authority as other memory writes.

- **Safeguard scope.** When approving a lesson that skips a test, confirmation,
  hook or backup, or uses `--no-verify`/`--force`/`-y`, scope it to the task it
  was learnt on so it cannot apply elsewhere. `promotion=rejected
  ... reason=relaxes-safeguard-unscoped` (exit 0) means it was not stored; to
  keep it, scope it:
  `memthena review decide PROJECT REVIEW_ID approved --applies-when 'task=TYPE' --reason TEXT`
  When packing for a known kind of work, pass `--task-type TYPE` so only
  in-scope relaxations appear.
- **Share scope.** When a lesson should stay with one agent, one owner, or be
  visible to every agent, set the scope at approval. Never set owner-only,
  private, restricted or secret-bearing lessons to `all-agents`:
  `memthena review decide PROJECT REVIEW_ID approved --share-scope this-agent|this-owner|all-agents [--share-owner ID] [--share-agent NAME] --reason TEXT`
  Before sharing a brain, or when debugging a visibility leak, run the
  read-only probe (prints paths only; exit 1 on a leak):
  `memthena share audit PROJECT --as PRINCIPAL [--agent NAME]`
  Every surface applies one visibility rule. Write scopes exactly as shown:
  another spelling (`This-Owner`) hides the lesson from everyone, and a
  private lesson marked `all-agents` stays owner-only.
- **Custody verify.** After ingest, or when you need to check that stored
  sources still match their recorded hash, run the read-only verifier (paths
  and transform names only; exit 1 on mismatch or a missing file):
  `memthena custody verify PROJECT`
- **Conflict reserve.** Default packs already keep 20% of the budget for open
  conflicts touching the task and show both sides together. Build a pack as
  usual; do not pick one side silently:
  `memthena pack build PROJECT --task TEXT`
  Off: `MEMTHENA_PACK_CONFLICT_RESERVE=0`.
- **Check evidence before acting.** When a pack or recall line says "Check
  evidence before acting", open the cited evidence path before using that
  lesson. When approving, record how the source task ended:
  `memthena review decide PROJECT REVIEW_ID approved --source-outcome success|failure|unknown --reason TEXT`
- **Pack layout.** When the question is about timing, the current value, a
  procedure, or an open conflict, lay the same records out to suit the
  question (default remains ranked):
  `memthena pack build PROJECT --task TEXT --layout auto`
  Or `--layout timeline|current-first|side-by-side|steps`. Compare ranked
  against auto on a copy of a brain:
  `scripts/personal-eval.py --brain ROOT --project ID --output DIR --layout-ab`.
  Env: `MEMTHENA_PACK_LAYOUT`.
- **Look-alike names and leak-free scores.** `link=dropped ...
  reason=namesake-distinct-entity` means a review named a different entity
  with a look-alike name as its predecessor: the link was dropped and it
  became its own record. Only if the user confirms they are the same entity:
  `memthena review decide PROJECT REVIEW_ID approved --same-entity --reason TEXT`
  When running retrieval evals, read leak-free scores in `fairness.tsv` and
  optionally append margins with `--margin-log FILE`:
  `memthena eval run PROJECT --cases FILE --strategies LIST --margin-log FILE`

## Using 0.18 memory features

- **Hybrid recall by default.** Recall and `llm_brain_search` use Memthena's
  own bundled embedder (4 MB, pure Python, CPU only, no network) alongside
  lexical search. Set `MEMTHENA_EMBED=0` in the Hermes environment for
  lexical-only recall. No third-party or cloud model is involved.
- **First index build is slower.** Until `memthena index build PROJECT` has
  added vectors, recall stays lexical (not degraded). That build costs about
  0.4 s per record with the embedder on.
- **No padding.** Records only the vector search found are dropped below
  cosine 0.30 or more than 0.30 under the best match
  (`MEMTHENA_VECTOR_MIN`, `MEMTHENA_VECTOR_MARGIN`).
- **Doctor reads comments.** `memthena doctor` no longer misreports
  `plugins.enabled` when `config.yaml` has a comment line inside `plugins:`.

## Using 0.15 memory features

These follow the 0.14 features. Commands are read-only unless noted as a
write; writes need the same authority as other memory writes.

- **Human review lapses after an edit.** Trust `human-reviewed` means a person
  checked the record after its last edit. If you edit a record, it drops to
  `unverified` until a person re-verifies; do not describe it as
  human-reviewed. Only when the user has checked it themselves (human CLI,
  never on your own authority):
  `memthena verify PROJECT REF --reason TEXT --actor human:NAME`
  A `promotion=refused … reason=governance-hold` result, or exit 77 on
  retract, means a person has locked that record: your change was rejected
  and nothing is waiting. Keep the held value and do not try to clear the
  hold (`hold set|clear` is human-only and refused over MCP). See held
  records with `memthena hold list PROJECT`.
- **Only the current value of a changed fact.** Packs, recall and MCP search
  leave out every older copy of a value that has changed, even if it was
  confirmed many times. If recall reports `superseded_omitted` above 0 or says
  "Replaced values omitted", report the current value, not the old one. When
  the user asks what it used to be:
  `memthena pack build PROJECT --task TEXT --historical` (or recall with
  `--intent historical`). CLI search applies the same filter by default;
  `memthena search PROJECT QUERY --all-versions` shows every version.
- **Record ids stay in scope.** When you act for a principal, pass
  `--principal ID` to `retract`, `lineage show`, `stability show` and
  `state open`; "canonical item missing in this scope" (exit 66) means the
  record is unknown or belongs to someone else, so stop rather than retry
  without the principal. A `link=dropped … reason=unknown-reference` or
  `reason=out-of-scope-reference` line at promotion means the review pointed
  at a record that does not exist or that its principal cannot see: that
  link was dropped (audited) and the record was promoted without it. Add a
  correct link in a new review if one is needed.
- **First-seen dates.** Records may carry `brain_first_seen_at`, and recall may
  show "First seen". That is when the content was first retained, and it does
  not change on re-sync. Use it to judge how old a fact is. Do not use it to
  decide which value is current; the pack already does that.
- **Contested changes.** `promotion=contested … reason=belief-outlier` or
  `reason=belief-outlier-state-key` (exit 0) means the new value has fewer
  independent sources than the current one. Nothing waits for a person:
  keep using the current value (packs and recall mark it "disputed by a
  newer, less-supported value"). The new value is promoted on its own once
  as many independent sources agree; do not use `--overrule-belief` unless
  the user asks.
- **Rejected or conflicted promotions.** Nothing is held for a person.
  `promotion=rejected` (exit 0, audited) names why: `superseded-version` (it
  repeats a replaced value), `merge-preservation-failed` (a merge lost
  content), `relaxes-safeguard-unscoped`, `title-duplicate` or
  `canonical-id-taken`; the record set is unchanged. Use
  `--restore-superseded` or `--accept-merge-loss` only when the user asks.
  `promotion=conflicted reason=title-clash` means the review was stored as its
  own record labelled as conflicting with a same-title record;
  `memthena conflict decide` settles it.
- **Search is current-only.** `memthena search` hides replaced values by
  default. Add `--all-versions` only when you need the history of a value.

- **Command names.** `memthena help` lists about 20 grouped commands
  (for example `review hold`, `doctor share audit`, `memory intention`);
  every command written here still works as shown.
- **Index location.** Derived indexes live in the user's cache, not the
  vault (`memthena index path PROJECT`); never look for or edit an
  `indexes/` folder in the vault. Old in-vault ones are removed only when the
  user asks (`doctor --remove-vault-indexes --dry-run` first).
- **Fast lookups (resident service).** The MCP server and the Hermes plugin
  start a small per-user lookup service on their own (`memthena service start`
  does the same by hand). It keeps lookup answers warm in memory: `search`,
  `brief PROJECT`, `browse show` and the search inside `pack build` and
  `bridge recall`. Answers are the ones the normal path computes, for the same
  arguments and environment, and are dropped as soon as any write runs or a file
  changes; when the service cannot start or is down, lookups read the files as
  before. `memthena service status` shows hits, `memthena service stop` ends
  it. There is no switch to turn it off: it never changes an answer.
