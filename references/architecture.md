# Memthena architecture reference

Memthena is a portable, filesystem-first memory lifecycle. `VERSION` is the package version; `schema.version` in a project is storage schema `3`. The canonical bundle implements Google Open Knowledge Format (OKF) v0.3. Schemas 1 and 2 remain readable and migrate only through an explicit staged migration or upgrade transaction. Markdown and TSV remain the inspectable recovery surface; indexes, packs, receipts and other derived artefacts are never canonical truth.

## Data layers

| Layer | Location | Authority |
|---|---|---|
| Canonical semantic memory | `okf/` | Conformant OKF v0.3 source of truth |
| Episodic provenance | `episodes/YYYY-MM-DD/` | Append-only history; not truth |
| Source custody | `sources/` | Full-SHA-256 content-addressed copies |
| Exceptions | `review/`, `quarantine/` | Candidates, conflicts and redaction metadata |
| Derived retrieval | per-user cache (`memthena index path`), not the vault | Rebuildable; an old in-vault `indexes/` is read until the cache has one, never written |
| Derived consumption | `context-packs/`, `adapters/`, `exports/` | Rebuildable |
| Maintenance views | `maintenance/` | Bounded reports and schedule declarations; never canonical |

The root `okf/index.md` carries `okf_version: "0.3"` plus optional bundle metadata (`title`, `description`, `license`, and extension keys) and progressive-disclosure links. Project identity is the normal `okf/project.md` concept. `okf/log.md` uses newest-first `## YYYY-MM-DD` groups. Every other Markdown file under `okf/` with parseable YAML 1.2 frontmatter and a non-empty `type` is a concept; non-concept `.md` files (no frontmatter or no `type`, such as `README.md`) are skipped with validator warnings per OKF v0.3 §3.2.

PyYAML parsing is isolated in `lib/okf.py`. It rejects duplicate keys and malformed standard families while preserving unknown types and fields. Unknown types, unknown keys, broken links and missing optional families remain consumable. Bash owns CLI policy, locking, custody, migration and host orchestration.

## Trust, lifecycle and retrieval

Schema-3 writers use the OKF `generated`, `verified`, `sources`, `status` and `stale_after` families plus useful `brain_*` extensions. Human verification is never inferred from approval. A verifier event is emitted only when a conformant actor and timestamp are actually recorded.

Consumers derive:

- no `verified` → `unverified`;
- only non-human verification → `machine-confirmed`;
- a `human:*` verification dated at or after `generated.at` → `human-reviewed` (an older one is history and no longer counts; see 30 Nov below);
- `today >= stale_after` → stale;
- absent `status` → stable.

Context packs start with a stable prefix (project identity and hot standing context chosen with the task-recall eligibility rules, at most a quarter of the budget, folded into the selection hash and receipts) and put per-task recall after it. The owner may declare `consent.md` in a project: `Do not remember:` terms are refused on every non-human write at the project lease, matched on normalised text and frontmatter fields; `category:` names a personal-topic class (health, privacy, legal, finance); an unusable file refuses writes; `Expire after N days:` stamps matching automatic records and `consent review PROJECT` lists expired ones without deleting them. A human actor outside MCP (`--actor human:NAME` or `MEMTHENA_ACTOR=human:NAME`) is exempt and can approve a dropped candidate.

Indexes, search results and context packs surface lifecycle, trust and freshness. Effective memory still honours Memthena sensitivity, retraction, conflict and supersession controls. `Attested Computation` documents are validated, indexed, preserved and exported; Memthena does not execute their computation, executor or attester.

Project writes use a durable directory lease under `.locks/`. Contenders wait for the owning process to finish; an owner proven dead is recovered only after its metadata is retained as a Markdown `LockRecovery` record. Writes keep temp-file-then-rename semantics and audit updates remain inside the lease. There is no lock-bypass mode. Vault migration and upgrade transition locks remain hard stops while owned by a live process because those operations replace or transform the vault as a whole; current releases record an owner so a dead transaction can be recovered, while legacy unowned transition locks remain a deliberate manual stop.

Index and embedding work is staged outside the project lease. Only the short derived-index commit and its audit event take the lease, so a slow embedder cannot block capture, review or canonical updates.

Provider-backed capture writes a Markdown `WorkItem` under each project's `requests/` directory before reflection. One-shot workers claim that item under the lease, call the provider outside it, and commit candidates and lifecycle state atomically. A dead worker is returned to `pending`; failed work remains durable and inspectable. Requests are derived and never canonical OKF truth.

Captured episodes also receive a derived `ReflectionSchedule` under `reflection/scheduler/`. The selective scheduler is deterministic and conservative: explicit corrections, durable decisions, requirements, procedures, outcomes, contradictions and authoritative changes are immediate; only obvious low-value transients, already-reflected duplicates or pending-work duplicates are deferred. `MEMTHENA_REFLECTION_POLICY=legacy` preserves reflect-all behaviour during evaluation. Capture remains independent of the scheduler, and every decision/reason is inspectable Markdown plus an audit event.

Procedure execution uses `runs/` working records and append-only `runs/outcomes/` evidence. `ProcedureRun` records can carry a branch, obligations and verification state; `ProcedureOutcome` records carry status, observed time, evidence references and hashes. These records are deliberately non-canonical: durable procedural conclusions still require the existing review, promotion, supersession or retraction path.

Reconciliation recognises only explicit evidence markers such as `CONTRADICTS: okf/claims/item.md`. It creates a non-canonical `ReviewItem` with recalled/new hashes, a source-span marker, `brain_prediction_error` and `brain_version_of`; canonical memory remains unchanged until an existing governed decision is made. Evidence projections under `projections/` provide bounded summary/detail resolutions keyed by source hash and can be retracted through a Markdown tombstone, preserving reversibility and custody.

Optional principal/audience fields provide scoped visibility without making unscoped records disappear. `RetrievalFeedback` records bind a usefulness judgement to an exact pack hash and principal. `AssociativeProjection` records bind two exact evidence hashes as a derived `associates` relation; both artefacts are inspectable, idempotent and retractable, and neither can amplify authority or become canonical truth.

The eight experiment gates (prediction error, goal allocation, procedure replay, causal selection, learned routing, latent memory, adaptive KV context, multimodal reconstruction) and the `experiment` command were removed on 30 Nov: none showed a win in evaluation. No learned or latent state is canonical.

Version 0.8 memory signals are derived views, never a second store. BM25F lexical scores, `brain_paths` glob matches, usage counts (from opt-in receipts and pack feedback), FSRS-style stability, co-use pairs, schema-fit triage, memory-doctor findings and `path@commit` code-anchor drift are all recomputed from canonical files, receipts, feedback, review items and git on demand. None of them is persisted as authority. Intentions are operational Markdown records under `projects/PROJECT_ID/intentions/` (`type: Intention`). They are not OKF concepts and never enter search results; due intentions are rendered ahead of selected memory in packs and briefs. The only new writes are explicit and audited: `intention add|done|cancel`, `stability apply` (one `stale_after` field) and `association propose --write-review` (review items whose approval builds the existing reversible AssociativeProjection). The stdio MCP server (`memthena-core mcp`) is a thin adapter that shells out to the CLI, so locks, audit, visibility and secret scanning stay in one place. Its capture tool only reaches source custody and an episode; under autonomous decisions the episode is then reflected and decided in the background like any other (no proposed review item), and under `MEMTHENA_DECISIONS=review` a strict policy still writes a proposed custody marker.

The existing `eval run` command writes a derived Markdown report and TSV trace under `evaluations/`. It compares raw source/episode retrieval with canonical lexical, configured vector, hybrid and graph paths and reports retrieval cost without mutating canonical memory. The repository-only ground-truth-first lifecycle harness (`scripts/eval-lifecycle.py`) runs thirteen disposable scenario families at 20-event and 200-event checkpoints. It seeds facts, validity intervals, trust channels and visibility before updates, retractions, conflicts, poisoning, repair and procedure-capsule events. Checkpoints compare six modes—`none`, `raw-source`, `factual`, `explicit` (`current_state`), `evidence` and `historical`—and score stale-result leakage, provenance-root independence, repair isolation, capsule preparation/validation and poisoning resistance, together with candidate hits, unresolved state, context/token estimates, latency, degradation, operation/write cost and repeat reliability. Evaluation identity binds cases, seed/repetitions, canonical history, index state and configured executable hashes; mismatched output directories are rejected. An optional answer runner adds model-answer outcomes; it is a trusted local executable with no OS sandbox requirement, and without one model-answer accuracy is unmeasured. See `docs/evaluation.md` for the bounded case and runner contract.

Canonical records may carry optional temporal and lineage extensions: `brain_observed_at`, `brain_valid_from`, `brain_valid_to`, `brain_last_verified_at`, `brain_version_of`, `brain_derived_from`, `brain_depends_on`, `brain_state_key`, `brain_supports` and `brain_authority_origin`. OKF `sources` remains the primary lineage field. Search applies known validity intervals only when current or as-of retrieval is requested; unknown intervals remain visible in historical mode. Provider or external-observation origin cannot silently increase source authority during automatic promotion.

## State resolution and evidence independence

`--intent current_state` is the only mode that resolves evolving state. It groups effective records by optional `brain_state_key`, honours validity intervals, retractions, deprecation, principal visibility, exact `brain_supersedes`/`brain_version_of` chains and `brain_depends_on` references. Lineage traversal is cycle-detected and capped at 32 hops. The resolver returns `current`, `unknown-validity`, `unresolved-conflict`, `unresolved-dependency`, `unresolved-inaccessible`, `invalid-cycle` or `historical`; factual and historical retrieval remain unchanged. Context packs and bridge context put anything other than `current` in a warning section. Missing validity is uncertainty, not an inferred date.

For the selected top 20 results, derived custody, episode provenance and `brain_derived_from` references are followed to root hashes with an eight-level, cycle-safe bound. Records sharing a root are one evidence group; unknown provenance is unconfirmed. `--explain`, bridge JSON and packs expose `evidence_group`, `independent_source_count`, `correlated_record_count` and `provenance_state`. Restricted paths, titles and hashes are never added to visible explanations.

Evidence intent may expand each selected canonical record into a bounded lifecycle `evidence_bundles` result. Expansion follows explicit `brain_supports`, `brain_conflicts`, `brain_supersedes`, `brain_version_of`, `brain_derived_from` and `brain_depends_on` links, including safe reverse links where needed to show a successor or supporting record. It is deterministic, cycle-safe and budgeted; each bundle preserves role, state, bounded excerpt and source hash, with `warnings` and `incomplete` reporting hidden, unresolved, truncated or budget-limited relationships. It never treats a shared state key as a replacement relation, invents agreement, or rewrites canonical memory. Visibility is applied to every visited record, so inaccessible evidence cannot leak through counts, paths, titles or hashes.

Rendered evidence has a stricter meaning than a retrieved reference. `evidence_opened=true` requires the renderer to read a visible `sources/` custody file and match its expected SHA-256 (from its content-addressed name or an explicit source hash). A missing, changed, hidden or merely referenced source leaves `evidence_incomplete=true`; a budget omission does too. This proves byte custody and access only, not semantic support. Explicit evidence and current-state rendering place unresolved warnings first and prefer distinct verified source roots under a tight budget; evidence, required-evidence and current-state pack identities include selected and supporting file hashes, so changed custody cannot reuse an old pack. Factual retrieval order and Hermes prefetch remain unchanged. New opt-in retrieval receipts retain JSONL schema v1 and its existing fields, add `receipt_identity_version: 2`, and bind principal, intent, as-of and actually rendered selection to idempotency. Existing receipt lines are not rewritten.

## Governed maintenance

Maintenance is a bounded, read-only health view over the project. It reuses
the existing lifecycle, work, receipt, index, provenance and retraction
checks to report expiry, stale or unknown validity, conflicts and unresolved
dependencies, pending or failed work, receipt/index failures, provenance gaps
and retraction residuals. Findings are filtered by principal visibility before
paths, titles, hashes or counts are rendered; unknown provenance remains
unconfirmed and is never counted as independent support.

`maintenance preview PROJECT_ID` and `maintenance status PROJECT_ID` do not
write. `maintenance run PROJECT_ID` atomically writes only
`projects/PROJECT_ID/maintenance/latest.md` with a derived `MaintenanceReport`
(`brain_maintenance_schema: 1`, `brain_artifact_state: derived`,
`brain_report_hash_sha256`, `brain_maintenance_state`, `brain_report_state`,
`brain_scope_principal` and `brain_schema_version: 3`). Reports label expiry
and retention as review candidates. They never delete, retract, promote or
rebuild memory, and a failed run does not replace the last good report.

`maintenance schedule declare` records a derived `MaintenanceSchedule` with
the operator's name, cadence, runner and age bound. `disable` preserves a
disabled marker. The declaration is not evidence that a host job is active:
Hermes, Codex or cron remains responsible for scheduling and a recent
successful report is the operational proof. `--strict` is an optional caller
gate for `attention` or `blocked`; ordinary status is fail-open. This layer
adds no OKF fields, schema migration, database, daemon, zvec engine, cloud
backend or core dependency.

## Commitment decisions and procedure capsules

Candidate metadata can request `persist`, `use-now`, `reverify`, `ask` or `quarantine` with a reason, `brain_reverify_after` or clarification question. `MEMTHENA_COMMITMENT_POLICY` defaults to `shadow`: every accepted candidate receives a hash-bound derived `CommitmentDecision` under `reflection/commitments/`, while the existing promotion policy remains authoritative. `enforce` applies the transition gate (secret/custody/authority/staleness/conflict checks, then explicit action precedence); only custody, hashes, lineage, supersession and visibility are machine-verified. Semantic faithfulness remains a human concern. `use-now` is transient, `reverify`/`ask` are `needs-validation`, and quarantine never becomes canonical. Human review can override with an audited reason.

`run prepare` creates an idempotent `ProcedureCapsule` under `runs/prepared/`. It requires declared target bindings, a visible current procedure, exact procedure hash, target/principal/task, evidence references and verification requirements. Procedure metadata may declare `brain_required_bindings`, `brain_applicability`, `brain_prerequisites` and `brain_verification`; optional `--depends-on REF` values extend the procedure's declared `brain_depends_on` closure transitively. The capsule records locked `brain_dependency_refs`, per-reference `brain_dependency_hashes`, dependency state and a `brain_dependency_snapshot_hash_sha256`; the snapshot is part of capsule identity. `run validate --json` recomputes that closure without mutating the vault; `run start --capsule` repeats the check under the project lease immediately before creating the run, then applies capsule task/principal defaults and rejects conflicts. Changed, hidden, expired, inaccessible or unresolved dependencies invalidate the capsule, while unrelated project changes do not. A dependency-free legacy capsule retains its existing checks; a legacy capsule that depends on state records lacks the locked snapshot and must be re-prepared. Capsules and runs are non-canonical; Hermes never executes or injects them automatically.

## Hermes and host bridges

The standalone Hermes integration under `integrations/hermes/llm-brain/` uses
the host's `MemoryProvider` for automatic recall and durable turn observation.
It writes structured, secret-filtered Markdown outbox records under the
Hermes profile and hands them to `bridge capture`; it never writes `okf/`
directly. It uses only Hermes 1.0's public plugin API; the 0.15 optional
`ContextEngine` (a `ContextCompressor` subclass) was retired in 0.16.

Hermes pre-compression checkpoint API v2 is supported without changing the provider selector or six configuration keys. Best-effort capture remains asynchronous by default. Only when Hermes explicitly requires a checkpoint does the provider synchronously capture its normalised direct user/assistant messages, require a matching durable `bridge capture` completion receipt, and raise on failure so Hermes retains the uncompressed transcript. A pending or committed outbox file without the bridge receipt is not checkpoint proof. Worker threads carry the selected profile context through Hermes' context-thread helper or a `contextvars` fallback. The operator must account for Hermes' other compaction paths disabled by `compression.checkpoint_required`.

`bridge recall` and `bridge capture` are host-neutral JSON transport commands.
Project resolution uses a configured ID, the supplied workspace identity, or
automatic `project ensure`; all durable state remains Markdown and existing
project locks, atomic renames and idempotent custody rules remain authoritative.
Recall emits only complete UTF-8 Markdown blocks within the requested budget.
Restricted Hermes tool results retain their call lineage and full-result hash,
but no content-derived excerpt, path or outcome text.

The retrieval planner is deliberately a thin deterministic layer over the existing lexical, hybrid and graph paths. `search` and `pack build` accept intent, principal, evidence and exploratory hints without changing the legacy defaults: exact identifiers force lexical matching; historical intent includes superseded history; principal filters scoped records while retaining unscoped records; evidence requests follow canonical provenance to review, episodes and source custody; exploratory retrieval removes duplicate titles. Search metadata and context-pack frontmatter record the planner, temporal scope, evidence references and actual degraded/fallback mode. Supporting evidence is a derived pack section with hashes and excerpts; it never becomes canonical memory and is bounded by the requested budget.

## Provider and promotion policy

The core invokes only explicit trusted reflector, document embedder and query-embedder executables. Provider output is untrusted data and must pass bounded-file, YAML, secret, policy and custody checks.

Automatic promotion remains limited to low-risk, high-confidence claims, procedures and references with provable custody and no protected-domain wording. External or derived text cannot acquire direct authority through a summary or relation. Poisoning regressions exercise capture, admission, retrieval, simulated procedure validation, selective repair and preservation of unrelated provenance. Healthcare, clinical, security, authentication, privacy, legal, finance, payment, production control, destructive migration, secret, restricted, ambiguous, skill and adapter material remains review-only.

## Migration and upgrade

`migrate check` is read-only and reports registry duplicates, review/scaffold counts, retraction candidates, source gaps and every OKF v0.3 transformation class. Schema-1/2 preflight accepts expected legacy reserved files, timestamps, citations and missing types while still rejecting malformed YAML and malformed standard families. Schema-3 staging and verification are strict.

`migrate stage --all --output PATH` is an internal primitive used by the upgrader. It copies one root, performs the schema-3 transformation and verifies the staged copy without touching the live root. Normal operators use `migrate apply --all`, which retains the existing sibling snapshot/rollback behaviour and writes tar backups beneath `MEMTHENA_BACKUP_ROOT`.

The public `upgrade` transaction:

1. discovers only configured roots;
2. hashes package and vault state into a deterministic plan;
3. installs the hash-locked PyYAML runtime;
4. updates the detected host through its native manager;
5. stages and verifies every vault before any cutover;
6. rechecks live hashes, cuts over sequentially and verifies each root;
7. restores every changed root and the prior local package on failure;
8. writes a non-secret receipt for verification or later rollback.

Codex package updates are source-aware. Git marketplaces use Codex's native marketplace refresh; local marketplaces are atomically replaced from the checksum-verified polyglot plugin archive before Codex refreshes its installed cache. Host inventory failures abort detection instead of silently falling back to a different installation type.

The current release reads schemas 1, 2 and 3. The automatic integration uses host-native skills, Claude `SessionStart`, Gemini context and an optional configured generic instruction file. It is active infrastructure with a passive user experience: the user does not need to invoke or manage it for each task. `MEMTHENA_PASSIVE=0` disables automatic use. The lifecycle adds no schema migration, daemon, model training, KV-cache integration, graph database or mandatory dependency.
Retraction is a two-step safety boundary: `retract --preview` resolves the exact canonical target and emits a confirmation token; `retract --confirm TOKEN` records the tombstone and audit event. A preview never mutates the vault, and retraction does not delete source custody or historical episodes. Search and pack receipts are opt-in derived records (`--receipt`); normal reads do not create them.

## Review policy and lexical profile (0.11)

`MEMTHENA_REVIEW_POLICY` defaults to `tiered`: capture records custody markers as `captured`, closeout applies deterministic tiers to candidates received after the project's start marker, and only real exceptions stay open for a person. `strict` keeps the pre-0.11 behaviour byte for byte. Health, privacy, legal and finance facts are stored with owner-only `private` sensitivity. Secret-bearing records are never redacted or rewritten: they stay byte for byte as written, are visible only to the owner (`MEMTHENA_OWNER_PRINCIPAL` when set) and are excluded from `export knowledge-catalog` and `export bundle`. `review sweep PROJECT_ID|--all` changes an existing backlog only through `--dry-run` (counts and a confirm token), `--apply --confirm TOKEN` (per-project lock, labels, audit rows and a manifest under `migrations/review-sweep/`) and `--undo RUN_ID` (byte-for-byte restore). `--scan-sources` is a read-only, counts-only secret census. Nothing is deleted.

Lexical search uses BM25F profile `v2` by default, with link anchors and state order always on (`MEMTHENA_LEXICAL_PROFILE=legacy` restores the earlier scores). Search is hybrid by default, using Memthena's own bundled embedder (`lbembed`). It is on by default and can be turned off with `MEMTHENA_EMBED=0`. With the embedder off, or when its model file is missing, search is lexical only and needs no model; a model that fails at run time makes search fall back to lexical and report `degraded=true`.

## Capture roles, pack freshness, scope and retraction completion (26 Oct)

- Capture keeps structured speaker roles (`brain_speaker_roles`, `brain_speaker_turns`, `brain_role_labels_escaped`). Role labels inside content or tool output are escaped and are never user-authored.
- The Hermes plugin re-injects a pack capped at `post_compaction_budget_tokens` on `post_compaction`. It is a no-op when the host has no such hook.
- Packs carry `brain_index_audit_seq` and `brain_unindexed_captures`: the last `index-build` audit seq and the number of `ingest-capture` rows after it. The values feed the pack hash, so a pack stays idempotent until either changes.
- `brain_applies_when` (`;`-separated `project|host|task=v1,v2`, `*` wildcard, case-insensitive) is enforced in `pack build`, standing constraints and `bridge recall`. Context comes from `--host`/`MEMTHENA_HOST`/`--agent` and `--task-type`/`MEMTHENA_TASK_TYPE`. Scope fails open: a clause hides only when the caller's value is known and different (unknown/`generic`/`mcp` host, no task type or no project never hide); malformed clauses or unknown keys show the record with a `memthena:` warning.
- Retraction: belief support excludes sources that have a receipt tombstone (`okf/retractions/receipts/<id>--src-<sha12>.md`, type Retraction, no `brain_retracts`). A full retraction runs `memory_lineage retract-finish` under the project lock. It purges `audit/retrieval-receipts.jsonl` rows (`query_sha256: purged`, `extra` dropped, refs rewritten to the tombstone, `purged_for`, receipt ids kept). It also purges feedback notes (`brain_purged_for`), deletes `indexes/embeddings/<hash>-*`, and rebuilds summaries. It then verifies search-index, embeddings, folder-summary, receipts, feedback and neural-expansion-export, using pages registered in `audit/neural-expansion-exports.tsv`. Any failure fails closed with exit 75 and `failed_stores`.

## Shared-vault safety, Hermes 0.23 and pack honesty (13 Nov)

- **Stale overwrite (shared vaults).** Every frontmatter rewrite (`set_frontmatter_field`, `remove_frontmatter_field`) compares the file with what the command read. A command that reads a record and decides later (`review decide`, `validate-source`) records it when it reads. If the file changed in between (another machine, an editor, a recovered stale lock), the write is refused with exit 75, the newer file is left as it is, and the refused version is kept beside it as `<record>.md.conflict-<UTC>-<pid>-<random>`. Fork paths are created with no-clobber, so a later writer can never overwrite an earlier fork, and they do not end in `.md`, so they are never loaded as memory.
- **Owner-only secret custody (opt-in).** By default the secret scanner blocks a secret-bearing source at capture, as before. With `MEMTHENA_SECRET_CUSTODY=owner-only`, a capture whose own frontmatter says `brain_owner_only: true` and `brain_sensitivity: restricted` is kept byte for byte (mode 0600), and its episode and review item are restricted. Restricted records never render in recall, packs or exports. The Hermes provider uses this for `raw_secret_custody`.
- **Counterfactual invalidation.** `invalidate preview|apply` asks, before marking a dependent STALE, whether it would still hold without the invalidated premise. If another effective record supports it (`brain_supports` pointing at it) or it lists a surviving premise in `brain_also_supported_by`, it is KEEP with the surviving path named, and it does not cascade. A record that declares `brain_dependence: weak` is UNKNOWN (uncertain), not STALE. A witness that itself sits downstream of the invalidated record never counts as independent.
- **Act, wait or observe on a cue.** A fired intention trigger is assessed before it is listed as "act on these first". It is WAIT when a declared `--condition` is unmet (`after:ISO`, or `state:KEY` unchanged since the intention was made) or when the same clause of the cue defers it ("not yet", "hold off", "pending", "until" and similar). WAIT items appear in their own "on hold" pack section and change nothing. A fire-once intention's first ACT surfacing is recorded as `brain_last_surfaced_at` (audit `intention-proposed`), not retirement: later packs keep listing it with "already proposed … do not repeat it", and it retires only on `intention done` (optionally `--evidence REF`) once the action actually went out. Intentions that went quiet under the earlier rule (`brain_last_fired_at`) stay quiet.
- **Historical packs abstain.** In a `--as-of` pack, only records written by that date are evidence for it: later records (and corrections written later) are left out and counted, never used to fill a gap. For each state key the selection or the task names, a "Historical Sufficiency" section says whether one value was in force at that date; when none was recorded yet, every recorded value had been superseded or had expired, or several competed, it says NOT determined and tells the agent to abstain. The verdict is in `brain_historical_sufficiency` (`determined`, `insufficient`, or `none` for packs without `--as-of`) and in the pack hash.
- **Credit after use, exploration, and a merge screen.** `feedback record ... --used REF` (repeatable) or `--answer FILE` names the records that actually supported the answer (with `--answer`, a record counts when at least half of its answer-bearing tokens — numbers, dates, versions, code spans, identifiers, names — appear in the answer). A useful or partial verdict then credits only those records (`supported` in `usage --json`); feedback without either flag still credits the whole pack as before. With `--usage-boost`, the diversity guard reserves slots for records retrieved at most `MEMTHENA_EXPLORE_MAX_USES` times (default 1) that were never credited, not only for never-retrieved ones. A consolidation merge (`brain_merge_of`, or `brain_supersedes` naming two or more records) or a compression (`brain_compressed_from`) is rejected at promotion (`rejected`, reason `merge-preservation-failed`, audit `merge-rejected`, output `promotion=rejected`, exit 0) when its text drops answer-bearing tokens of an original or any `brain_preserve_terms`; the output names what was lost. Originals are never edited; `review decide ... --accept-merge-loss` overrides (also on the rejected review) and is audited.
- **Judging a pack at the point of use.** `pack judge PROJECT_ID --pack REF [--visible FILE] [--later FILE]` labels each delivered record `novel` or `already-visible` (against what the agent already had) and `used` or `unused` (against what it did next), with a pack verdict of `used`, `unused`, `redundant` or `empty`. It is read-only; `--record` files feedback that credits only records that were new and used. With an answer runner, `eval run` adds `delivered_novel` and `novel_used` to the trace and a "Point of use" table per strategy, including successes whose answer used no new delivered record, so task success no longer hides unused memory. A compression (`brain_compressed_from`) is screened like a merge, and `brain_preserve_terms` carries the terms a particular task needs, so usefulness is checked per task rather than by one global summary.
- **No re-promotion of a replaced version.** Before a review item is promoted, its text is compared with every version that has already been replaced (superseded, revised, retracted, expired, or an older value of the same state key). If it repeats one (at least 0.8 word overlap and the same answer-bearing tokens), it is rejected on the spot (`rejected`, reason `superseded-version`, output `promotion=rejected`, exit 0), the old record is named, and the rejection is audited (`superseded-repeat-rejected`). A new value in the same words (another number) is not caught, and a candidate that explicitly supersedes the current replacement is a deliberate rollback left to the belief check. `review decide ... --restore-superseded` brings an old version back on purpose (also from the rejected review) and is audited.
- **Current packs carry only current versions.** Search now honours `brain_supersedes` written as a list (`["okf/claims/a.md"]`) as well as a single reference; before, a list-form supersession left the old version in default results and packs. A default pack (no `--historical`, no `--as-of`) also drops an older value of a state key; the count is `brain_superseded_omitted`. Both stay available in history and as-of packs. When a current record replaced, within `MEMTHENA_CHANGE_NOTICE_DAYS` (30), a version that had been retrieved or credited at least `MEMTHENA_CHANGE_NOTICE_MIN_USES` (1) times, the pack opens with "Changed on DATE: was X, now Y". A paired-swap check (the same two texts with roles swapped) confirms that lifecycle, not wording, picks the value.
- **Preferences bind to the real owner.** Before the evidence claim projection extracts first-person facts, it splits off reported speech: `>` quotes (attributed to the `On … NAME wrote:` author), forwarded or original-message blocks (attributed to their `From:` sender), `Name:` lines, role-labelled chat pasted into a message, and non-user speaker turns. A preference found there is stored as `subject reported-by SOURCE relation preference value …`, never as `subject user`, and first-person ranking signals count only the user's own words. The projection version is now `claims-v3`, so existing projections are rebuilt on next use.
- **Sources, not voices.** A pack's `Independent roots` and `Correlated records` lines are now per record (that record's distinct evidence roots, and the other selected records sharing one), not the pack-wide totals repeated on every record. Each pack record shows `Independent sources: N` (on by default since 0.16; `MEMTHENA_PACK_SOURCE_COUNT=0` turns it off outside high-risk packs): distinct original sources from `sources:` and `brain_source_ref`, where the same document cited twice counts once and any number of agent, session, episode or chat mentions count as one. The single-source action-risk warning uses that number instead of the length of `sources:`. Packs never present a mention count as support.
- **Pack footer.** Every pack ends with "Returned N of M matching records, about T tokens; K lower-ranked and J out of scope omitted." M counts every record that matched (search keeps ranking past its limit), plus those hidden by `applies_when` scope or label filters; J counts scope and label filtering, replaced versions and later records dropped from current or as-of packs, and non-current records skipped by `--intent current_state`; K is the rest that the budget or the search limit cut. When K is above zero the footer adds "Ask for more with a larger --budget-tokens or a narrower task." Search metadata carries `matched_count`. Records the principal cannot see are never counted.
- **Nested projects and `inherits:`.** `project ensure DIR --nested` registers a folder inside a parent repository as its own project (registry fingerprint `nested:DIR`); identity resolution picks the deepest registered nested root between the working directory and the repository root, and unregistered subfolders still resolve to the repository. A nested project sees no parent memory by default. `--inherits PARENT_ID` (repeatable, audited as `project-inherits`) writes `brain_inherits` into the child's `okf/index.md`; packs then search each declared parent with the same task and principal and render up to `MEMTHENA_INHERIT_LIMIT` (3) records under "Inherited from `PARENT`", after the child's own records, with `PARENT:path` refs. The parent never sees the child's records.
- **Conflict decisions re-open when evidence changes.** `conflict decide PROJECT A B --winner a|b|both --reason TEXT` (only for two records marked as conflicting with each other) writes its own record under `conflict-decisions/`, holding the sha256 of both sides, and audits `conflict-decided`; the records themselves are not rewritten. While both hashes match and neither side is retracted, the winner is no longer conflicted and the loser resolves as `historical` (`conflict-decided-against`). Editing, removing or retracting either side re-opens it: both are conflicted again, `conflict list` shows `reopened` with the reason, and packs that select either side say "RE-OPENED … Treat them as conflicting until decided again". A new decision on the same pair moves the old one to `conflict-decisions/replaced/`.
- **Host-native memory snapshots.** `host-memory snapshot PROJECT|auto --host claude-code|codex|hermes [--session ID] [--project-root DIR]` reads the host's own memory files (Claude Code: user and project `CLAUDE.md`, `CLAUDE.local.md` and the project's auto-memory folder; Codex: user and project `AGENTS.md` and `memories/*.md`; Hermes: `memories/MEMORY.md` and `USER.md`) and puts each through normal source custody (secret scan, sha256, byte-for-byte copy). It never writes to the host files. Each file gets a row in `host-memory/snapshots.tsv` (time, host, session, label, sha256, source ref, status `new`/`unchanged`/`changed`/`removed`/`blocked-secret`); labels name the file by role, never by absolute path. `host-memory diff` shows a unified diff of each file's last two versions, including files the host dropped; `host-memory list` filters the manifest. The Hermes provider can do this per new primary session with `snapshot_host_memory: true` (off by default).

## Safeguard scope, share scope, custody and pack honesty (17 Nov)

- **Safeguard-relaxing memories stay scoped to their task.** Phrase rules tag a review `brain_relaxes_safeguard` when it would skip, bypass, disable or weaken a test, confirmation, check, hook or backup, auto-approve, pass `--no-verify`/`--force`/`-y`, or act "without asking". A leading never/don't/avoid flips the match. Promotion rejects the review on the spot (reason `relaxes-safeguard-unscoped`, audit `safeguard-scope-rejected`, exit 0) unless `brain_applies_when` names a task; `review decide ... --applies-when 'task=TYPE'` sets that scope (audit `applies-when-set`). A `task=*` wildcard does not count. Pack, recall, brief and standing-constraint scope checks fail closed for tagged records (an unknown task type is hidden); in-scope hits are labelled "Relaxes a safeguard: only for task=...". This guard has no off-switch. An explicit `brain_relaxes_safeguard: false` overrides a false-positive match. Existing records are not retro-tagged.
- **Per-lesson share scope.** `brain_share_scope` is `this-agent`, `this-owner` or `all-agents` (with `brain_share_owner` / `brain_share_agent`), set by `review decide ... --share-scope` (audit `share-scope-set`). A lesson captured for a named principal defaults to `this-owner` for that principal; with nothing known, earlier visibility is kept. Owner-only reviews (`brain_owner_only`, private, restricted, secret-bearing) are refused `all-agents` (exit 65). Enforcement only narrows, and the bash, Python search and OKF resolver paths share one rule (see "One disclosure check" below), so packs, search, recall, briefs, knowledge-catalog and bundle exports, and replication honour it: catalog and bundle exports drop this-owner / this-agent / owner-only lessons; replication drops this-agent / owner-only and ships this-owner only to the owner's principal scope. `brain_owner_only: true` is owner-only even without a share scope. Agent identity is pack `--agent` (or host), recall/brief host, or `MEMTHENA_AGENT_IDENTITY`; an unknown agent never matches a this-agent lesson. `share audit PROJECT --as PRINCIPAL... [--agent NAME]` is a read-only leak probe (paths only; exit 1 on a leak). Existing records are not retro-stamped.
- **Ingest transforms and custody verify.** Each episode carries `brain_source_transforms` (core custody is a plain copy, so `[]`, or `["input-changed-during-copy"]` if the input hash changed during the copy), `brain_source_bytes_identical`, and any `brain_upstream_transforms` copied from a declared `brain_transforms`. The Hermes plugin declares rendering, redaction, truncation and role-label escaping; MCP capture declares Markdown wrapping and a trailing newline. `custody verify PROJECT` is read-only: it re-hashes every stored source and classifies each episode as identical, transformed, unrecorded (pre-0.14), mismatch or missing. It prints paths and transform names only and exits 1 on mismatch or missing. Nothing is rewritten.
- **Conflict reserve.** `MEMTHENA_PACK_CONFLICT_RESERVE` (default 20, cap 90) holds that share of the pack budget for open conflicts touching the task (`pack_open_conflicts`: selected conflicted records not settled by a valid conflict decision, plus the other visible, in-scope side named in `brain_conflicts`). The other side is placed immediately after its partner and labelled so one side is not picked silently. Packs with no open conflict are unchanged. The reserve is not applied under `--intent current_state`. `=0` turns it off.
- **Source outcome and evidence flags.** Promotion writes `brain_source_outcome: success | failure | unknown` and `brain_source_evidence`. The outcome is taken, in order, from the review's own field, then a run outcome referenced by `brain_outcome_ref` / `brain_run_ref`, then the provenance episode's `brain_task_outcome` (failed and partial count as failure). `review decide ... --source-outcome` sets it (audit `source-outcome-set`). Packs and recall mark a failure-derived or conflicting lesson "Check evidence before acting" with the evidence path.
- **Opt-in pack layout.** `pack build --layout ranked|auto|timeline|current-first|side-by-side|steps` (or `MEMTHENA_PACK_LAYOUT`) keeps the same selected records and changes only order plus a short lead section that counts toward the budget. `auto` picks side-by-side when an open conflict scores at least half the top hit, timeline for historical intent or when/what-changed cues, steps for procedure intent or how-to cues when a procedure or stepped record is selected, current-first for current-state/factual intent or "what is / current / now / latest", and ranked otherwise. Frontmatter carries `brain_layout`; the layout is in the pack hash. The default is `ranked` (the 0.13 layout). `scripts/personal-eval.py --layout-ab` compares the two on a copy of a brain.
- **Look-alike names never merge.** Before promotion, `memory_lineage namesake-screen` compares supersession, version, merge and same-state-key targets. A different `brain_entity_id`, or disjoint e-mail, IPv4 or code ids in the text, never replaces it: the lineage links to the look-alike records (and a state key shared only with them) are dropped from the review, recorded in `brain_dropped_refs` and `brain_namesake_of`, printed as `link=dropped ... reason=namesake-distinct-entity` and audited (`namesake-link-dropped`), and the review is promoted as its own record. The screen runs before the belief check. `review decide ... --same-entity` confirms they are one on purpose (audit `same-entity-confirmed`). Same-title records that are other entities no longer open a conflict review; they stay separate. `brain_entity_id` / `brain_entity_name` carry over to the canonical record. Triage, doctor and health stop suggesting such merges (health `namesake` findings carry no score penalty). Packs label look-alikes with what tells them apart. Existing records are not given entity ids.
- **Leak-free benchmark scores.** `eval run` writes `fairness.tsv`: each case's source-group fold (dev/test), leaky/clean flag, near-duplicate count, gold rank and retrieval margin. The report adds a "Leak-free split and retrieval margin" table. `--margin-log FILE` appends brain size and margin per run. The result hash and trace are unchanged. The fairness report is always on and report-only.

## Trust, scope, pack sizing and forgetting (30 Nov)
- **Human review is current-only; governance holds.** `human-reviewed` needs a `human:*` verification dated at or after `generated.at`. When every human verification is older, the tier drops to `unverified` (or `machine-confirmed` if a non-human event exists), the old events stay in `verified` as history, belief support stops counting the human source, and health reports `human-review-lapsed`. `verify PROJECT REF --reason TEXT` (human actor only) appends a new `{by, at}` event and records `brain_reviewed_by` / `brain_reviewed_at` (audit `human-verify`). `hold set PROJECT REF` writes `brain_governance: hold` with `brain_governance_by/at/reason` (audit `governance-hold-set`); while it is set, a non-human actor's promotion that supersedes, revises, merges or compresses the record is refused on the spot: the review is set to `rejected` with `brain_review_reason: governance-hold-refused` and `brain_governance_target`, output `promotion=refused ... reason=governance-hold` (return 4, `review decide` exits 0), audit `governance-refused` plus `governance-hold-refused`; retract, `stability apply` and `invalidate apply` refuse it (exit 77, audit `governance-hold-refused`). `hold clear` and `verify` need a `human:*` actor and refuse any call made through MCP (`MEMTHENA_VIA_MCP=1`, set by `mcp serve`). Direct file edits outside the CLI cannot be blocked; they show up as a lapsed review once `generated.at` moves.
- **Retire every prior current copy.** The 2 Nov current-only pack filter (`memory_lineage current-filter`: superseded, revised, retracted, or an older value of a state key by record date) also runs on bridge recall results unless the intent is `historical`, and on `search --current-only` (sent by MCP `brain_search`). Every older record of the key is dropped, however many times it was reconfirmed; recency of the write, never the confirmation count, decides. Recall JSON carries `superseded_omitted` and the context ends with a "Replaced values omitted" line. Records without a state key skip the filter. Plain CLI `search` now applies it by default too (`--all-versions` to bypass). It has no switch.
- **Scope-checked record ids.** Ids already resolve only inside the named project (`canonical_ref_file` refuses absolute paths and `..`). When a principal is given, `retract` (preview/confirm), `lineage show --ref`, `stability show REF` and `state open REF` also require the record to be `principal_visible`; an out-of-scope id gets exactly the error an unknown id gets (exit 66, "canonical item missing in this scope"), so the check is not an existence oracle. Promotion resolves every `brain_supersedes`, `brain_version_of`, `brain_merge_of`, `brain_compressed_from` and `brain_depends_on` reference before writing. An unknown or ambiguous reference (`unknown-reference`), or one the review's `brain_principal` cannot see (`out-of-scope-reference`), is removed from that field of the review (the field is dropped when nothing is left), appended to `brain_dropped_refs` (`field=ref (problem)`, carried to the canonical record), printed as `link=dropped review_id=... reason=... ref=field=ref` and audited as `scope-link-dropped`; promotion then continues with the remaining links. Nothing is held for a person. State resolution already treated missing lineage and dependencies as unresolved.
- **First-seen dates.** `memory_lineage first-seen` returns the earliest of: episodes with the same `brain_source_hash_sha256` (their `brain_first_seen_at`, else `timestamp`), the review's `brain_first_seen_at`, its `episode://` provenance, and canonical records whose normalised body (heading stripped, whitespace folded, case-folded) equals the review body. `capture_source` only calls it when an episode for the hash already exists (grep fast path). The field is an age label only: `record_created` and the current-filter keep using the write date, so a re-stated value can be current while showing when it was first seen.
- **Belief-check covers state-key changes.** When a review carries a `brain_state_key` that already exists in `okf/` (a grep fast path) and names no predecessor, `memory_lineage belief-check` takes the key's current record (effective, not superseded, newest write) as the target. Support is the union of independent sources over its support cluster: the record, what it supports, and what supports either. Records with the same key and the same normalised body as the current record (a reconfirmation that is itself the newest write) add their clusters, and `brain_corroborating_sources` on a record counts as its own support. A review whose body matches any record in the cluster is a reconfirmation and is not challenged. The output gains a final `via` column (`supersedes` or `state-key`). For `via=state-key` there is no human hold: on a `hold` verdict the promotion gate leaves the review `proposed`, sets `brain_review_reason: contested-state-key`, `brain_contested` (`target= support= sources=`) and `brain_contested_target`, audits `belief-contested`, prints `promotion=contested ... reason=belief-outlier-state-key` and returns 4 (`review decide` exits 0; capture and sweep callers treat it as not promoted). No `belief_` review item is written. Corroboration for the state-key path is only open reviews with the same key and normalised body (not supersedes links to the target). When the verdict turns `ok`, the promoted record carries the corroborators' source keys as `brain_corroborating_sources`, and each corroborating review is set to `superseded` with `brain_review_reason: state-key-corroborated` and `brain_corroborates` (audit `belief-corroborated`). `memory_lineage disputed` (pack extras with `--disputed`, and bridge recall; both only when the `review/.contested-state-key` marker written at the first contest exists, so other vaults pay nothing) lists selected current records that an open contested candidate targets, with counts only. The review-policy sweep no longer closes a same-body `brain_state_key` item as a duplicate while an open candidate with that body is contested, so corroboration is not lost. The explicit `brain_supersedes` path now resolves the same way (reason `contested-supersedes`; see "No human holds" below). **Search default.** Dispatch sends plain `search` through the current-only filter (`retrieval_current_only`). The filter now also runs when any record in the vault has `brain_version_of`, so revised copies drop even when no state key is present. `--all-versions` bypasses it.

## One disclosure check (30 Nov)

Who may see a record is decided in one place per language:

- **Python:** `okf.disclosed(field, principal, secret=, strict=)` =
  `share_disclosed` then `identity_disclosed`. The search fast path
  (`memory_signals._principal_visible`, over the awk-exact field view; a
  non-ASCII identity is `_Unsure` so the shell answers) and
  `LifecycleResolver.visible` (graph traversal for packs, recall, brief,
  lineage and Neural Expansion; it adds only its internal-only and
  malformed-reference screens and `strict_principal`) both call it. The
  secret screen is `okf.SECRET_BEARING` / `okf.secret_bearing`, the twin of
  `secret_scan_file`. MCP and the lookup service never judge records: they
  run or replay the CLI.
- **Shell:** `principal_visible` (share scope, then secret, principal and
  audience) and `record_disclosed` (restricted, optional
  scoped-needs-a-principal, then `principal_visible`) for bridge render,
  lifecycle bundles, evidence roots and refs, capsules, procedure evidence
  and maintenance. `record_owner_only` (loose `brain_owner_only`, private,
  secret-bearing) and `record_exportable` serve promotion's all-agents
  refusal, `share audit`, and knowledge-catalog and bundle exports.

The rule: (1) share scope narrows first. Scope values are exact;
`brain_owner_only` (any case or quoting) or a private record claiming
`all-agents` is `this-owner`; with no scope written its owner is
`MEMTHENA_OWNER_PRINCIPAL` (unset: no named caller). (2) No principal and
not strict: visible. (3) Secret-bearing: owner principal only. (4) Unscoped:
visible unless private; scoped: the principal must be listed.
`tests/disclosure-equivalence-self-check.sh` judges a seeded matrix for every
caller context through the shell, `okf.disclosed`, the fast path and the
graph, and checks CLI search end to end. Replication (`visible_for_scope`,
`protected`) and the ingest-time secret screens (review policy, batch capture,
replication) are separate content screens with broader matching and are not
part of this rule.

## Resident lookup service

`memthena-core lookup-service` is a per-user process (`memthena service
start|stop|status`) holding lookup answers in memory, one set per vault root,
behind a unix socket in the user cache folder (`$XDG_CACHE_HOME/llm-brain/`,
directory 0700, socket 0600; clients ignore a socket that is not owned by
the user or is open to group/others).

- **Same code, same answers.** The service never evaluates records. The CLI
  computes an answer the normal way and hands it over; the service replays it
  only for the identical request key: CLI build (script, VERSION and helper
  stamps), arguments, working directory and environment after the
  `MEMTHENA_*` aliasing (volatile names such as `TMPDIR` and `PWD` excluded).
  Principal, owner principal, host, task type and every switch are therefore
  part of the key, and owner-only answers never reach another principal.
- **Entry points.** A fast path at the top of `bin/memthena` (before the
  script body is parsed) serves `search`, `brief PROJECT` and `browse show`;
  writes such as `--receipt`, `--metadata-file`, `brief --source-root` and
  `--reattach-since` always take the normal path. `cmd_search` itself asks
  the service, so the search inside `pack build`, `bridge recall` and
  `eval run` is memoised too (the metadata file is replayed with it); pack and
  recall still perform their own writes. MCP `brain_search` asks
  `memthena-core lookup-service` and falls back to the CLI.
- **Change detection.** Every locked write rewrites
  `<root>/.locks/generation` with a fresh token (registry bookkeeping and
  pack's context-pack write excepted; pack bumps when it marks an intention
  surfaced). A stored answer must carry the token read before it was
  computed, and is served only while the token is unchanged. A background
  sweep compares (path, mtime, size) for the whole vault (except `.locks`,
  `context-packs`, `audit`, `audit.v2.tsv` and `registry/roots.tsv`) every
  `MEMTHENA_SERVICE_SWEEP_SECONDS` (default 30, never more often than twice
  the last sweep's duration), catching edits made outside the CLI or by older
  builds. `MEMTHENA_SERVICE_TTL_SECONDS` (default 60) bounds clock-dependent
  fields such as validity windows.
- **Rebuild.** After a change the hottest answers
  (`MEMTHENA_SERVICE_PREWARM`, default 8) are recomputed in the background by
  running the same CLI request with the service disabled.
- **Storage.** Answers live only in process memory and are never logged. The
  cache folder holds a SQLite catalogue of file stamps (relative path, mtime,
  size) per vault root and the service log (start/stop lines only). Deleting
  the folder or stopping the service loses nothing.
- **Started by the hosts.** The MCP server (`mcp serve`) and the Hermes
  plugin (primary session) run `service start` when they start; it is a no-op
  when the service already runs, and a failure is ignored (lookups then take
  the normal path). The CLI alone never starts it. There is no off-switch.
  The service exits when its socket file is removed or replaced, so it never
  outlives its cache folder.
- **One call per miss.** A top-level lookup that misses stores its answer
  itself; the `search` inside it does not ask again. The MCP server passes the
  key it missed on to the CLI it runs (`MEMTHENA_SERVICE_MISSED_KEY`,
  internal), so an MCP miss is one service call too. Hand-over files are
  written next to the socket (owner-only folder) and removed by the hand-over;
  a missing hand-over file stores nothing.

## No human holds (30 Nov)

Promotion never parks a review for a person and never exits 73 or 75. Every
screen resolves on the spot, prints its outcome, and audits it; risky writes
are never silently accepted.

| Screen | Outcome | Output / audit | Manual path |
|---|---|---|---|
| Explicit `brain_supersedes` / `brain_version_of` from fewer independent sources than the target | Contested candidate: review stays open with reason `contested-supersedes`, `brain_contested`, `brain_contested_target`; target stays current; packs and recall add a "disputed" note; promoted automatically once its support catches up | `promotion=contested ... reason=belief-outlier`, audit `belief-contested via=supersedes` | `--overrule-belief` |
| Same for a new value of an existing state key | As above, reason `contested-state-key` | `reason=belief-outlier-state-key` | `--overrule-belief` |
| Repeats an already-replaced version | Rejected, `brain_matches_superseded` | `promotion=rejected reason=superseded-version`, audit `superseded-repeat-rejected` | `--restore-superseded` |
| Merge or compression loses answer-bearing content | Rejected, `brain_merge_missing`; originals untouched | `reason=merge-preservation-failed`, audit `merge-rejected` | `--accept-merge-loss` |
| Replaces or merges a different entity with a look-alike name | Links (and a shared state key) to the look-alike dropped; promoted as its own record | `link=dropped ... reason=namesake-distinct-entity`, audit `namesake-link-dropped` | `--same-entity` |
| Relaxes a safeguard with no task scope | Rejected | `reason=relaxes-safeguard-unscoped`, audit `safeguard-scope-rejected` | `--applies-when 'task=TYPE'` |
| Same title as another current record, same text | Rejected, `brain_duplicate_of` | `reason=title-duplicate`, audit `title-duplicate-rejected` | none needed |
| Same title, different text | Promoted as its own record with `brain_conflicts` naming the other, so it is labelled conflicting | `promotion=conflicted reason=title-clash`, audit `title-clash-conflicted` | `conflict decide` |
| Canonical id already taken by another record | Rejected; nothing overwritten | `reason=canonical-id-taken`, audit `id-collision-rejected` | none |

Records a review replaces (its own supersedes, version, merge and compression
targets) are not title clashes. The override flags also approve a review the
matching screen rejected. `review decide` exits 0 for every outcome above;
capture, bridge and sweep callers count them as not promoted. No `belief_*`
or `conflict_*` review items are written any more.

## Derived indexes live in the user's cache (30 Nov)

Search, graph and vector indexes, evidence views, embeddings and folder
summaries are written to `${MEMTHENA_CACHE_DIR:-$XDG_CACHE_HOME/llm-brain}/brains/<key>/<project>/indexes`
(owner-only), never into the vault. `<key>` is a byte FNV-1a hash of the
resolved brain root, so `--root` and `MEMTHENA_ROOT` agree and the Hermes
plugin derives the same folder; `index path PROJECT` prints it. Each per-user
install keeps its own index, so a shared or NAS vault carries no machine's
derived files and two machines never fight over one.

- Building an index appends nothing to `audit.v2.tsv`. The generation stores
  the audit sequence it was built at (`audit-seq`), which pack freshness and
  doctor's audit replay read; an older index is dated by its `index-build` row.
- An `indexes/` folder an older release left in the vault is still read until
  the cache holds an index, and is never written. Forgetting (`retract
  --confirm`, retract-finish, maintenance residual scans) clears both places.
- `doctor` mentions old in-vault indexes. `doctor --remove-vault-indexes
  [--dry-run]` moves each one, under the project lock and audited
  (`vault-index-removed`), to `$MEMTHENA_BACKUP_ROOT/vault-indexes/<stamp>/`;
  `doctor --restore-vault-indexes STAMP` puts them back.

## About 20 commands (30 Nov)

The CLI surface was cut from about 60 top-level commands to 21 visible groups: `project`, `ingest`, `search`, `pack`, `bridge`, `brief`, `review`, `retract`, `memory`, `work`, `index`, `eval`, `doctor`, `service`, `mcp`, `host`, `export`, `import`, `migrate`, `upgrade`, `update`. A small `dispatch` function routes each group to the existing command functions, so behaviour is unchanged. Every older top-level name (for example `hold`, `share audit`, `custody verify`, `intention`, `host-memory`, `neural-expansion`, `maintenance`) is kept as a hidden alias because the Hermes plugin, the MCP server, host skills and older installs call them; the plugin and MCP server deliberately keep calling the old names so a newer plugin still works against an older CLI. Only commands with no caller anywhere (host plugin, MCP, skills, scripts, tests, session logs) were removed: `map` and `reconcile` (the reconcile scan still runs after every ingest). Both now exit 64 with a short note.

## Scan ideas (0.16, 9 Dec)

- **Hermes 1.0 public API only.** The plugin imports only names in Hermes 1.0's
  published plugin API (`tests/hermes-public-api-self-check.sh` checks this
  against a vendored copy). The optional context engine was retired because it
  subclassed a private Hermes class.
- **Narrowest audience.** At promotion (and merge), a lesson is no wider than
  its evidence: owner-only evidence makes it owner-only (`this-owner`), scoped
  evidence limits `brain_audience` to the identities every scoped input
  allows, and restricted evidence makes it restricted. The walk follows
  provenance, source refs and merge, compression and version inputs to depth
  4. It is on by default; set `audience-narrowing = off` in the vault's
  `memthena.conf` (or `MEMTHENA_AUDIENCE_NARROWING=off`) to turn it off.
  Existing records are not changed; `doctor share scope-check PROJECT` reports
  which ones are wider than their evidence.
- **Forget clears the lookup service and caches.** Retraction also drops
  parsed-record cache files that hold the record, and the record cache no
  longer stores a record with a tombstone.
- **Flip-flop hold.** A candidate that brings a state key back to an older
  value (A to B to A) is held for review (`promotion=held`, reason
  `flip-flop`) unless `--restore-superseded` or `--overrule-belief` is given.
- **Merges keep sources.** The merge screen refuses a merge that drops an
  original's source; list kept sources in `brain_corroborating_sources`.
- **Common words count less.** BM25 IDF for a query word in more than 60% of
  records (at least 5 records) is multiplied by 0.25
  (`MEMTHENA_COMMON_TERM_SHARE`, 0 = off).
- **Pack session cap.** At most 2 records per capture session or episode
  (`brain_evidence_group`, `brain_provenance_episode`, `brain_session_id`, or
  an `episode://` / `session://` `brain_provenance`); `MEMTHENA_PACK_GROUP_CAP`,
  0 = off. Independent source counts show on every pack record by default
  (`MEMTHENA_PACK_SOURCE_COUNT=0` = off).
- **Premise check.** In `--action-risk high` packs, a record whose code anchor
  changed or vanished since its commit is marked "premise changed", using the
  same check as maintenance code-drift.
- **Capture provenance.** Episodes record `brain_writer_model`,
  `brain_session_kind` and, for zero-width or bidi control characters,
  `brain_hidden_unicode` (flag only; bytes are never changed). Scheduled and
  subagent bridge captures are skipped unless they opt in.
- **Google Workspace 30-day rule.** Gmail and Drive-origin content
  (`brain_origin`) carries `brain_expires_at`, passes it on to lessons drawn
  from it, stays out of exports, replication, Neural Expansion and eval sets,
  and is removed by `doctor workspace purge PROJECT --apply` once expired (a dry
  run lists it first). This follows a reading of Google's API user-data terms;
  it is not legal advice.

## Local models and local agents (0.17)

- **Endpoint policy.** `lib/local_endpoint.py` is the one rule for model
  addresses: `http`/`https` only, no credentials in the URL, loopback
  (`localhost` and IPv4/IPv6 loopback addresses) always allowed, any other host only when
  named in `MEMTHENA_LOCAL_LLM_ALLOW_HOSTS`, and never when
  `MEMTHENA_OFFLINE=1`. The check runs before a connection is attempted, and
  the adapters bypass HTTP proxies so a loopback request stays on the machine.
- **Memthena-only reflection.** `--provider memthena` (alias `local`) runs
  `memthena-core extract` under the ordinary provider contract
  (`REQUEST_FILE OUT_DIR`) and timeout, with only Memthena-trained models:
  1. *Extractor.* The episode is segmented into sentences (speaker turns,
     bullets; headings, code fences and frontmatter skipped; code, URLs and
     decimals protected). Each sentence is paired with its role and its
     neighbours (`[ROLE] sentence` / `[PREV] ... [NEXT] ...`, 128 tokens) and
     scored by `memthena-extractor-int8`, an Ettin-17m encoder fine-tune with a
     memory-worthy head and a six-way kind head (fact, decision, preference,
     constraint, procedure, reference; the first four map to the review kind
     `claim`). Temperatures and threshold live in its `meta.json`. The
     candidate is the sentence verbatim, so the quote check always holds.
  2. *System One.* Duplicate judgements merge candidates. Confidence is the
     extractor probability; System One may only lower it, and only when it is
     very sure the candidate is not worth keeping (P(not keep) at least 0.90,
     the same rule as its review-policy hook). It then caps confidence just
     below the auto-promotion floor (`MEMTHENA_REVIEW_MIN_CONFIDENCE` minus
     0.01, so 0.79 by default), records `(lowered: not keep)` in
     `brain_system_one`, and the decision is tentative
     (`brain_commitment_action: reverify`; a security topic is tentative too). With no keep opinion (no model,
     or protected text) confidence is capped at 0.89. Protected text is marked
     medium risk.
  3. *Embedder.* The bundled Memthena embedder (`lbembed`) merges
     near-duplicate candidates within the episode (cosine at least
     `MEMTHENA_EXTRACT_DUP_COS`, default 0.75), so an assistant's restatement
     of the user collapses to the user's wording. Search over promoted records
     uses the same embedder when it is on (the default; `MEMTHENA_EMBED=0` turns it off).
  A missing model or runtime exits 69 with "run: memthena models install
  extractor"; there is no fallback to any other model. Secret-like sentences
  are never candidates.
- **Autonomous decisions (no person involved).** `submit_candidate` hands
  every provider candidate (memthena-extractor, openai-compatible, command
  providers, `reflect submit`) to `autonomous_decide_locked` when
  `MEMTHENA_DECISIONS` is `autonomous` (the default; `review` restores the
  queue). It uses existing fields only. (0) A candidate from any provider
  other than the extractor first gets Memthena's decision from
  `memthena-core extract decide`: `reverify` when System One is at least 0.90
  sure it is not worth keeping, the text is a security topic or high risk, the provider's
  confidence is below the floor or it asked `ask`/`reverify`/`use-now`;
  otherwise `persist`. Confidence is capped at 0.89 (0.79 when tentative). A
  provider `quarantine` is dropped. Without a model runtime the same rules
  run without System One. Committed records carry `brain_decided_by:
  process:memthena-autonomous`, which the decay sweep keys on. (1) `memthena-core extract match`
  compares the candidate with effective canonical claims, procedures and
  references (not state-keyed or replacement records) by normalised text,
  `lbembed` cosine (`MEMTHENA_MERGE_COS`, 0.85) and System One dup (0.90).
  A hit is merged: the candidate's episode is appended to the record's
  `brain_corroborating_sources` (governance holds respected), the review
  becomes `superseded` (`duplicate`, `brain_merged_into`). If the record is
  tentative and the candidate's episode is independent (not among the
  record's origin episodes, and a different source hash), the record is
  confirmed (`persist`, `brain_reverify_after` removed, audit
  `tentative-confirmed`). Candidates with a state key or a replacement link
  skip the merge. Before the merge, `match` looks for a contradiction among
  the same records (state-keyed records and records already replaced by a
  `brain_supersedes` are skipped): embedder cosine at least
  `MEMTHENA_CONTRADICT_COS` (0.70), then `contradicts(new, old)`, a
  deterministic check (negation of the same words; a "no longer"/"stopped"
  clause about words both share; or a changed value of at most three
  value-like tokens per side, or two plain words with a change cue and the
  same first two content words; "also/too/as well" is always compatible).
  `structural_contradiction` runs first and needs no cosine floor: holder
  (same role class and object, single holders that differ), moved (same
  person, a different team that is not a subset) and days (day or month
  sets differ, neither side negated, at least two shared other words with a
  ratio of at least 0.75); the contra target prefers confirmed records over
  tentative ones. After a replacement `stale NEW PROJECT` lists tentative
  records that contradict the new one; the CLI forgets them after the lock is
  released (`forget_record_fully`, audit `tentative-contradicted`). A
  title-duplicate rejection of a candidate that would replace a record is
  relabelled `contradiction-kept-current`. A
  hit (unless an exact repeat of another record exists) gives `contra REL
  SCORE REASON`. The CLI writes `brain_supersedes: REL` and
  `brain_contradiction` on the candidate (audit `contradiction-detected`) and
  sends it through the gate, so belief check (better-sourced wins),
  superseded repeat and flip-flop apply unchanged (audit
  `contradiction-replaced` on success). (2) Otherwise `promote_review_locked` runs with actor
  `provider:memthena-extractor`, so custody, governance, belief check,
  superseded repeat, flip-flop, merge preservation, safeguard scope and
  audience narrowing all apply. On success the record gets
  `brain_commitment_action` (`persist` or `reverify`), and a tentative one
  gets `brain_reverify_after` (now plus `MEMTHENA_TENTATIVE_DAYS`) and the
  `reflection/.tentative` marker. Health, privacy, legal and finance text is
  committed `private` (owner principal when set), as the tiered policy's
  AUTO-private does. Gate outcomes are settled without a person:
  flip-flop gives `rejected` (`flip-flop-kept-current`); contested becomes
  `parked` (reason kept, so `memory_lineage` still counts it for
  corroboration and disputed notes) with a `brain_decay_after` date;
  anything else still open is `parked` (`autonomous-undecided`) with a decay
  date. (3) `autonomous_decay` (before each reflection, in `work
  run-once`, and `work decisions sweep`) fully forgets tentative records
  past `brain_reverify_after` through `forget_record_fully`, which is shared
  with the Google Workspace purge: retract with preview and confirm, delete
  the file and the derived copies that name it, remove its review copy, and
  audit `tentative-forgotten`. It also rejects decayed contested and parked
  candidates (`autonomous-decayed`). Search multiplies a tentative record's
  score by `MEMTHENA_TENTATIVE_WEIGHT` (0.5) before re-ranking, only when the
  marker exists, so packs and recall rank it lower too. A secret-matched
  candidate under autonomous decisions gets the hash-only quarantine note
  and a `reflection-blocked decision=dropped` audit row, but no redaction
  review item.
- **Bring-your-own model (not recommended).** `--provider openai-compatible`
  runs `lib/local_reflector.py` under
  the ordinary provider contract (`REQUEST_FILE OUT_DIR`) and timeout. It reads
  the episode from the request and the episode's `sources/` custody (bounded),
  splits the text on whole speaker turns (paragraphs otherwise) so that system
  prompt + JSON schema + chunk + reply reserve fit `MEMTHENA_LOCAL_LLM_CONTEXT`
  (bytes/4 estimate), and asks `/chat/completions` for JSON-schema output. It
  writes all candidates only after every chunk succeeded, so malformed output
  leaves no partial set (exit 69). It never writes the vault; the CLI applies
  the usual secret, policy, commitment and custody checks.
- **Quote grounding.** `memory_lineage quote-check` (read-only) resolves the
  candidate's `episode://` or `okf://` provenance and checks that
  `brain_evidence_quote` is an exact substring of the episode file or its
  stored source after NFC and whitespace collapsing. `submit_candidate`
  requires it for `brain_provider_id` `memthena-extractor` and
  `memthena-openai-compatible` (or every
  provider with `MEMTHENA_REQUIRE_QUOTE=1`) and on a miss writes only an audit
  row (`quote-not-found`); no review item is created. If the OKF runtime is
  unavailable the check fails closed (`quote=unchecked`).
- **Context-window budgets.** `context_window_budget` = ceil(window x
  `MEMTHENA_MEMORY_SHARE`%), floor 300 tokens, used as the default for pack,
  bridge recall and brief (brief: x4 bytes, capped at its 4000-byte default).
  Explicit budgets win. The window appears in the pack footer only when set.
- **Compact rendering.** `--render compact` changes only how a selected record
  is printed. Budget accounting still uses each record's excerpt bytes, so the
  selected set is identical to full rendering; `render:compact` is added to
  the selection hash (and `brain_pack_render: compact` to the frontmatter) so
  the two never share a content-addressed pack file.
- **MCP tool profiles.** `--tools core` serves a separate three-tool list
  (`brain_recall`, `brain_search`, `brain_capture`) whose schemas omit
  optional knobs; calls to any other tool or argument are rejected like
  unknown ones. `full` is unchanged.
- **Local embedder.** `MEMTHENA_EMBED=local` selects `memthena-core local-embed`
  as both document and query embedder, with
  `MEMTHENA_EMBEDDER_VERSION=local-MODEL[-dN]` unless set, so a model or
  dimension change writes new vector files. Failures exit non-zero with no
  stdout, which the existing hybrid path already treats as degraded.
- **Vector floor.** In hybrid mode, after the lexical and vector lists are joined, a record that only the vector list holds is removed from the union when its cosine is under `MEMTHENA_VECTOR_MIN` (own-embedder default 0.30) or more than `MEMTHENA_VECTOR_MARGIN` (default 0.30) under the best cosine of the eligible vector list. Lexical hits are never removed. The z-score statistics still read the whole vector list, so a kept record scores exactly as it would without the floor. `--vector-min`/`--vector-margin` and the env vars accept a decimal from 0 to 1 or `off`; embedders other than Memthena's default to off. Search metadata records `vector_min`, `vector_margin` and `vector_floor_dropped`. Test: `tests/vector-floor-self-check.sh`.
- **Embedder footprint.** `lbembed-v2-int4` is 3,993,449 bytes, 7.4M
  parameters at 4-bit, and runs in `memthena-core lbembed` (about
  20–25 MB of RAM, about 30 ms per 512-token window on a CPU). No
  third-party or cloud model is used for ingestion, retrieval, answering or
  judging. The first index build with it costs about 0.4 s per record (CI).
- **Chunked embedding.** With the embedder on (the default) the bundled `lbembed`
  also prints one `chunk:` line per overlapping window
  (`LBEMBED_CHUNK_TOKENS`, default 128; overlap a quarter) when a record is
  longer than one window; line 3 stays the first-512-token record vector. Index
  build copies chunk lines to `vector-chunks.tsv` in the same generation
  (`vectors.tsv` keeps one row per record, so currency checks are unchanged).
  Vector scoring takes `(1 - MEMTHENA_CHUNK_MEAN) * best + MEMTHENA_CHUNK_MEAN *
  mean` cosine over a record's vectors. The chunk settings join the embedder
  version (`lbembed-v2-int4-c128o32`), so old single-vector files are never
  reused for a chunked index. With chunking on, the hybrid defaults become
  gate `always` and alpha 0.5.
- **Offline.** `MEMTHENA_OFFLINE=1` is read by `self_update.off_reason`
  (updates off, `network=none`), the endpoint policy, the first-run job setup
  and the OKF runtime build. `doctor offline` only reads the environment and
  `update.conf`.
