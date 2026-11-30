# Memthena automatic-use contract

Unless `LLM_BRAIN_PASSIVE=0`, automatically resolve the current project in the configured Memthena vault, perform one bounded read-only `maintenance status PROJECT_ID` check, and retrieve relevant effective OKF memory before every non-trivial project task. Stay silent when the maintenance report is current; emit at most one concise stale-only reminder when it is stale. At authorised closeout, capture the task and route durable candidates through review. Memthena is active infrastructure; only the user experience is passive. Current source, governing instructions, explicit user direction and live proof outrank memory. Maintenance reports and schedule declarations are derived; never run, schedule, delete, retract, promote or inject them automatically. Never silently auto-promote protected material, and never require the user to name Memthena. Set `LLM_BRAIN_PASSIVE=0` to suppress the automatic check, retrieval and capture. Keep OKF v0.2, storage schema 3 and the Hermes provider/context contracts unchanged.

## Using 0.14 memory features

Use these during ordinary work. Commands are read-only unless noted as a review
decision; those need the same write authority as other memory writes.

- **Safeguard scope.** When approving a lesson that skips a test, confirmation,
  hook or backup, or uses `--no-verify`/`--force`/`-y`, scope it to the task it
  was learnt on so it cannot apply elsewhere. `promotion=rejected
  ... reason=relaxes-safeguard-unscoped` (exit 0) means it was not stored; to
  keep it, scope it:
  `llm-brain review decide PROJECT REVIEW_ID approved --applies-when 'task=TYPE' --reason TEXT`
  When packing for a known kind of work, pass `--task-type TYPE` so only
  in-scope relaxations appear.
- **Share scope.** When a lesson should stay with one agent, one owner, or be
  visible to every agent, set the scope at approval. Never set owner-only,
  private, restricted or secret-bearing lessons to `all-agents`:
  `llm-brain review decide PROJECT REVIEW_ID approved --share-scope this-agent|this-owner|all-agents [--share-owner ID] [--share-agent NAME] --reason TEXT`
  Before sharing a brain, or when debugging a visibility leak, run the
  read-only probe (prints paths only; exit 1 on a leak):
  `llm-brain share audit PROJECT --as PRINCIPAL [--agent NAME]`
  Every surface applies one visibility rule. Write scopes exactly as shown:
  another spelling (`This-Owner`) hides the lesson from everyone, and a
  private lesson marked `all-agents` stays owner-only.
- **Custody verify.** After ingest, or when you need to check that stored
  sources still match their recorded hash, run the read-only verifier (paths
  and transform names only; exit 1 on mismatch or a missing file):
  `llm-brain custody verify PROJECT`
- **Conflict reserve.** Default packs already keep 20% of the budget for open
  conflicts touching the task and show both sides together. Build a pack as
  usual; do not pick one side silently:
  `llm-brain pack build PROJECT --task TEXT`
  Off: `LLM_BRAIN_PACK_CONFLICT_RESERVE=0`.
- **Check evidence before acting.** When a pack or recall line says "Check
  evidence before acting", open the cited evidence path before using that
  lesson. When approving, record how the source task ended:
  `llm-brain review decide PROJECT REVIEW_ID approved --source-outcome success|failure|unknown --reason TEXT`
- **Pack layout.** When the question is about timing, the current value, a
  procedure, or an open conflict, lay the same records out to suit the
  question (default remains ranked):
  `llm-brain pack build PROJECT --task TEXT --layout auto`
  Or `--layout timeline|current-first|side-by-side|steps`. Compare ranked
  against auto on a copy of a brain:
  `scripts/personal-eval.py --brain ROOT --project ID --output DIR --layout-ab`.
  Env: `LLM_BRAIN_PACK_LAYOUT`.
- **Look-alike names and leak-free scores.** `link=dropped ...
  reason=namesake-distinct-entity` means a review named a different entity
  with a look-alike name as its predecessor: the link was dropped and it
  became its own record. Only if the user confirms they are the same entity:
  `llm-brain review decide PROJECT REVIEW_ID approved --same-entity --reason TEXT`
  When running retrieval evals, read leak-free scores in `fairness.tsv` and
  optionally append margins with `--margin-log FILE`:
  `llm-brain eval run PROJECT --cases FILE --strategies LIST --margin-log FILE`

## Using newer memory features (after 0.14, unreleased)

These follow the 0.14 features. Commands are read-only unless noted as a
write; writes need the same authority as other memory writes.

- **Human review lapses after an edit.** Trust `human-reviewed` means a person
  checked the record after its last edit. If you edit a record, it drops to
  `unverified` until a person re-verifies; do not describe it as
  human-reviewed. Only when the user has checked it themselves (human CLI,
  never on your own authority):
  `llm-brain verify PROJECT REF --reason TEXT --actor human:NAME`
  A `promotion=refused … reason=governance-hold` result, or exit 77 on
  retract, means a person has locked that record: your change was rejected
  and nothing is waiting. Keep the held value and do not try to clear the
  hold (`hold set|clear` is human-only and refused over MCP). See held
  records with `llm-brain hold list PROJECT`.
- **Only the current value of a changed fact.** Packs, recall and MCP search
  leave out every older copy of a value that has changed, even if it was
  confirmed many times. If recall reports `superseded_omitted` above 0 or says
  "Replaced values omitted", report the current value, not the old one. When
  the user asks what it used to be:
  `llm-brain pack build PROJECT --task TEXT --historical` (or recall with
  `--intent historical`). CLI search applies the same filter by default;
  `llm-brain search PROJECT QUERY --all-versions` shows every version.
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
  `llm-brain conflict decide` settles it.
- **Search is current-only.** `llm-brain search` hides replaced values by
  default. Add `--all-versions` only when you need the history of a value.

- **Command names.** `llm-brain help` lists about 20 grouped commands
  (for example `review hold`, `doctor share audit`, `memory intention`);
  every command written here still works as shown.
- **Index location.** Derived indexes live in the user's cache, not the
  vault (`llm-brain index path PROJECT`); never look for or edit an
  `indexes/` folder in the vault. Old in-vault ones are removed only when the
  user asks (`doctor --remove-vault-indexes --dry-run` first).
- **Fast lookups (resident service).** The MCP server and the Hermes plugin
  start a small per-user lookup service on their own (`llm-brain service start`
  does the same by hand). It keeps lookup answers warm in memory: `search`,
  `brief PROJECT`, `browse show` and the search inside `pack build` and
  `bridge recall`. Answers are the ones the normal path computes, for the same
  arguments and environment, and are dropped as soon as any write runs or a file
  changes; when the service cannot start or is down, lookups read the files as
  before. `llm-brain service status` shows hits, `llm-brain service stop` ends
  it. There is no switch to turn it off: it never changes an answer.
