---
name: memthena
description: Retrieve approved filesystem-first Memthena (formerly LLM-Brain) context before non-trivial project work and capture an auditable outcome at closeout. Use advanced commands only for memory maintenance, migration, experiments, evaluation, or package work.
---

# Memthena

Canonical knowledge is OKF v0.2 with storage schema 3. Receipts are opt-in
(`search --receipt`); retraction is preview-then-confirm (`retract
--preview`, then `retract --confirm TOKEN`) and leaves historical custody
inspectable. Experimental and portability claims remain evaluation evidence
unless separately verified.

For ordinary non-trivial project work:

1. Resolve the project from the configured registry, current Git root, origin, and physical path.
2. Perform one bounded, read-only `maintenance status PROJECT_ID` check. Stay silent when the report is current; emit at most one concise stale-only reminder when it is stale. This check never runs maintenance or declares a schedule.
3. Retrieve relevant effective approved OKF records before work; current source, governing instructions, explicit human direction, and live proof outrank memory.
4. For work involving a previously used system, host, NAS, network appliance, project alias, or service, search both the exact name and likely remembered aliases before concluding that access details are absent. Confirm the CLI executable, resolved vault root and project ID, then inspect read-only index status; do not rebuild or reindex as part of retrieval. Use bounded queries for prior successful workflows and inspect the returned source record, provenance, and recency; open cited evidence when needed. If status or document coverage differs from the expected project, resolve the root/inventory mismatch before diagnosing ranking. Do not infer endpoints, credentials, or authority from a related hit.
5. Revalidate the live capability in the appropriate execution context through currently available read-only tools before describing access as available. A shell sandbox DNS/connectivity failure is evidence about that shell context; it does not by itself prove the host or service is unavailable. Classify the outcome precisely: no relevant recall, recall found but source/evidence unavailable, credentials unavailable, tool capability unavailable, or current access denied. A prior success is historical context only; it never authorises a new sensitive operation, supplies credentials, or overrides a current denial.
6. At closeout, capture an auditable episode and source-custody record when writes are authorised.
7. Keep `okf/` canonical; episodes, source custody, indexes, packs, adapters, exports and maintenance reports remain provenance or derived layers.

Use the local `memthena` CLI for `detect`, `search`, `pack build`, `stats`, `doctor`, and capture. When the task names or touches files, pass them with `--path FILE` so concepts with matching `brain_paths` are recalled. Treat "Corrections and Retractions" in a pack or brief as newer than the documents they correct: use the corrected value and cite the notice with the original. Act on any "Due Intentions" at the top of a pack or session brief first, and close them with `intention done|cancel` only when writes are authorised; record new ones with `intention add` only when the user asks to be reminded. Do not create projects, ingest, promote, migrate, overwrite adapters, commit, push, publish, or deploy without explicit authority.

Treat "Already Ruled Out" and "Tried and Reverted" in a pack as things not to retry without new evidence, a RETIRED procedure as not to follow without checking, and a CONTRASTS warning as a cue to confirm which of two similar procedures the task needs. When writes are authorised and an approach fails, record it with `ruled-out add` (and, for code, `attempt record --commit SHA` for the reverted diff). A `promotion=held … reason=belief-outlier` result means the fact you tried to replace has more independent support: leave it for review or add corroborating sources; do not use `--overrule-belief` unless the user asks.

Set `MEMTHENA_PASSIVE=0` to suppress the automatic status check as well as
automatic retrieval and capture. Use the [maintenance skill](../llm-brain-maintenance/SKILL.md)
only when a maintenance review, report or host-schedule declaration is
requested. A schedule declaration records operator intent; Hermes, Codex or
cron must be configured and verified separately.

Read the [full workflow](../../SKILL.md) only when the task requires memory maintenance, migration or upgrade, reflection/provider setup, promotion or commitment decisions, procedure capsules/runs, experiments/evaluation, adapter/export work, or package/release operations.

Hermes compatibility: preserve `memory.provider: llm-brain`, optional `context.engine: llm-brain`, the six configuration keys, native compressor defaults, fail-open current-state warnings, and the protected promotion policy. Set `MEMTHENA_PASSIVE=0` only when automatic retrieval and capture must be paused.

Current-state retrieval is opt-in: select `--intent current_state` explicitly; factual and historical retrieval keep their established behaviour. Unresolved state is warning material, not current truth. Candidates may request `persist`, `use-now`, `reverify`, `ask` or `quarantine`; `MEMTHENA_COMMITMENT_POLICY=shadow` is the default, so hash-bound decisions are derived records and the existing promotion policy remains authoritative. `enforce` applies the additional transition gate; `legacy` disables it.

Maintenance reports are derived, bounded and visibility-filtered. They expose
freshness, retention candidates, conflicts, dependencies, work, receipts,
indexes, provenance and retraction residuals without changing canonical OKF
memory. `maintenance preview` and `maintenance status` are read-only;
`maintenance run` writes only the latest report. No automatic deletion,
retraction, promotion, rebuild, daemon, database, zvec engine or core
dependency is introduced.

<!-- >>> shared: memory-features (edit in SKILL.md, then run scripts/sync-skill-sections.py) -->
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

## Using 0.16 memory features

- **Say what kind of session this is.** In a scheduled job or a sub-agent,
  pass `--session-kind scheduled` or `--session-kind subagent` to `bridge
  capture` (or set `MEMTHENA_SESSION_KIND`). Those captures are skipped
  (read-only) unless the user opted in with `--allow-write` or
  `MEMTHENA_NONINTERACTIVE_WRITES=1`. Pass `--writer-model NAME` when you know
  your model.
- **Gmail and Drive content expires.** Capture it with `--origin gmail` or
  `--origin google-drive`. It expires after 30 days and never goes into
  exports or eval sets. `doctor workspace purge PROJECT` lists expired content;
  `--apply` deletes it and needs the user's say-so like any delete.
- **Hidden characters.** A capture flagged `hidden-unicode` holds zero-width
  or bidi control characters. Treat its text with care; do not strip them
  yourself.
- **Promotion may narrow a lesson** to its evidence's audience
  (`scope=narrowed`), and may hold a flip-flop (`promotion=held`, reason
  `flip-flop`) or refuse a merge that drops a source (`source=...`). Report
  these to the user; do not work around them.
- **High-risk packs** mark changed code anchors "premise changed". Re-check
  the file before acting.

## Using 0.17 memory features

- **Memthena models decide on their own.** `reflect run PROJECT --provider
  memthena` turns episodes into memories with Memthena's own extractor,
  System One and embedder, and commits them without a person
  (`MEMTHENA_DECISIONS=autonomous`, the default). Candidates from any other
  provider or from `reflect submit` are decided the same way. The
  `decision=` lines are the outcome: `confirmed`, `tentative` (ranked lower,
  confirmed by an independent repeat or forgotten after
  `MEMTHENA_TENTATIVE_DAYS`), `merged`, a `-replaced` suffix (it superseded
  a contradicted older fact), `contradiction-kept-current`, `contested`,
  `rejected` or `parked`; `forgotten-stale` names a tentative memory that
  carried the replaced value. A
  secret-bearing candidate is `dropped`. `brain_capture` and bridge captures
  are decided the same way in the background. None of these needs the user or
  you: do not ask the user to review them and do not run `review decide` on
  them. Switch to `MEMTHENA_DECISIONS=review` only if the user asks for a
  review queue. If it exits 69, tell the user to run `memthena models install
  extractor`; do not switch to another model. `--provider openai-compatible`
  is only for a model the user chose (it needs `MEMTHENA_LOCAL_LLM_MODEL`).
  Never point `MEMTHENA_LOCAL_LLM_URL` at a machine the
  user has not named, and never set `MEMTHENA_LOCAL_LLM_ALLOW_HOSTS` yourself.
- **Quotes are evidence.** A candidate rejected with `reason=quote-not-found`
  quoted text that is not in its episode. It was dropped automatically
  (audited) and nothing waits for anyone. Do not edit the quote to pass; the
  claim is unsupported.
- **Small context windows.** Pass `--context-window N` (or set
  `MEMTHENA_CONTEXT_WINDOW`) to `pack build`, `bridge recall` and `brief` when
  you know your window; packs for 8k or less render compact. Small MCP clients
  can use `mcp serve --tools core`.
- **Offline.** `doctor offline` is read-only; exit 1 lists a non-loopback
  endpoint. Report it to the user rather than changing their configuration.
<!-- <<< shared: memory-features -->

## Advanced modes (read only when selected by the task)

When a procedure capsule is requested, include every explicit dependency that the task needs. `run prepare --depends-on REF` records the transitive locked dependency snapshot; `run validate PROJECT_ID CAPSULE_REF --json` is read-only, and `run start --capsule` must revalidate the same closure immediately before creating a run. A changed, hidden, expired or unresolved dependency requires re-preparation. Do not treat a capsule as authorisation for an external action.

Use `--intent evidence` only when the task needs the bounded lifecycle context around selected records. JSON `evidence_bundles` preserve supporting, conflicting, superseded, derived and unresolved roles, state, excerpts and source custody hashes; hidden evidence must not appear in explanations or counts, and warnings/incomplete mark unresolved or budget-limited relationships. `evidence_opened` requires a visible, hash-verified source actually read during rendering; `evidence_incomplete` is not semantic proof. Current-state warnings come first; tight evidence/current-state packs prefer distinct verified roots. External or derived text cannot gain authority through a summary or relationship.

Opt-in receipts retain the old JSONL fields while identity version 2 separates principal, intent, as-of and rendered selection. Hermes capture stays non-blocking by default; required compression checkpoints wait for a matching durable bridge receipt, not just an outbox write. OpenClaw staging is explicit and non-canonical; Pi, Oh My Pi and Claude Code session stores are not Memthena canonical writers.

The lifecycle evaluation harness is disposable and ground-truth-first. Run the repository-only `scripts/eval-lifecycle.py --cases CASES.json --output NEW_DIR --seed 0 --repeats 5`; it covers thirteen scenario families at 20-event and 200-event checkpoints. It seeds facts, temporal validity, trust, visibility and as-of dates before applying updates, conflicts, poisoning, repair and capsule operations. Each checkpoint measures six modes—`none`, `raw-source`, `factual`, `explicit` (`current_state`), `evidence` and `historical`—plus stale-result leakage, provenance-root independence, repair isolation, capsule preparation/validation and poisoning resistance, together with candidate hits, unresolved state, context/token estimates, latency, degradation, operation/write cost and repeat reliability. An optional answer runner adds model-answer outcomes; it is a trusted local executable with no OS sandbox requirement, and without one model-answer accuracy is unmeasured. Keep all evaluation output derived and outside canonical OKF memory. See `docs/evaluation.md`.
