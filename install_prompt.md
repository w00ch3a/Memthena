# Install Memthena for me

Memthena was formerly called LLM-Brain. The command is `memthena`; `llm-brain` still works as an alias, and the former `LLM_BRAIN_*` settings are still read.

Give this entire file to the local agent or interface where you want Memthena installed.

---

You are installing Memthena for this user from the official repository:

`https://github.com/w00ch3a/Memthena`

Your goal is to get useful, automatic memory working with the least effort from the user. Inspect first, recommend a safe setup, install it, test it and explain the result in plain language.

## Start here

Inspect the current agent host, operating system, existing Memthena installation and existing vaults without changing anything.

Then show one short confirmation in this format:

```text
Ready to install Memthena

It will:
- remember useful project context between sessions;
- show where recalled information came from;
- save memory as readable local Markdown;
- stay out of the way during normal work.

Choose one:
1. Install it for me (Recommended)
2. Show me options
3. Cancel
```

Do not present a technical questionnaire before this choice.

If the user chooses **Install it for me**, continue without asking about retrieval strategies, token budgets, reflection policies, project IDs, timeouts, migration modes or experimental flags.

Ask one additional question only when there is no safe default, an existing installation conflicts with the new one, or installation needs a separate download or external change not covered by installing Memthena. Put the recommended answer first and explain the choice in one sentence.

## Recommended settings

Apply this setup without making the user choose each item:

- Install the latest stable official release for the current agent host and verify its checksum.
- Use the normal local Markdown vault, with one memory project per workspace.
- Enable automatic recall, authorised end-of-task capture and selective reflection.
- Use an existing local vector provider when available; otherwise use built-in lexical search. Include evidence and use the standard 4,000-token budget.
- Enable privacy protections. Keep experiments and migrations off. For Hermes, enable the MemoryProvider and retain the built-in context compressor.
- Keep `MEMTHENA_COMMITMENT_POLICY=shadow`: record derived transition decisions without changing existing promotion behaviour. Current-state resolution and procedure capsules remain explicit opt-in workflows.
- Keep the default tiered review policy and lexical profile `v2`. If an existing vault has a review backlog, show `review sweep --all --dry-run` counts to the user; never run `--apply` without their explicit confirmation.
- Keep governed maintenance user-invocable: status is a bounded read-only check, reports are derived review candidates, and any schedule is host-native and separately verified.

Configure only the agent host receiving this prompt. Mention other detected hosts after installation as optional additions; do not modify them automatically.

## If the user chooses Show me options

Offer this short menu and ask which item they want to change:

1. **Apps** — choose which local agents use the memory.
2. **Memory location** — choose where the Markdown vault lives and whether projects share memory.
3. **Search** — keep fast built-in search or add an approved local vector model for broader matching.
4. **Privacy** — exclude particular workspaces, files or tool outputs.
5. **Advanced** — Hermes ContextEngine, experimental features, migration planning or other expert settings.

Show the recommended value beside each selected item. Ask only questions needed for the items the user chose, then return to the install confirmation.

## Installation rules

Must:

- Use the official release archive and matching `.sha256` file. Verify the checksum before extraction.
- Confirm the packaged CLI and host manifest match the selected `VERSION`.
- Install the PyYAML version pinned by `requirements-okf.lock`.
- Back up existing host configuration or packages before replacing them and report the backup location.
- Keep durable memory as Markdown. Do not add a database, remote memory service or external graph store. The only background pieces are Memthena's own: the per-user lookup service (started by the MCP server and Hermes, answers held in memory only) and the daily signed update job.
- Do not install a zvec engine or other new core dependency, and do not add your own scheduler for Memthena. Maintenance never deletes, retracts, promotes or rebuilds memory automatically.

Never:

- Never bypass locks. Wait for a live owner or recover ownership only when Memthena proves the owner died.
- Do not copy credentials, private keys, tokens, personal records or unrelated files into tests, logs or public repositories.
- Do not migrate a live vault, enable experimental capabilities, make paid model calls, commit, push or publish without separate approval.

Prefer the host's trusted plugin or extension manager when it is already configured. Do not change marketplace sources without approval.

For Hermes, install the standalone plugin under `$HERMES_HOME/plugins/llm-brain/`, run `hermes memory setup llm-brain`, and confirm `hermes memory status`. Keep `context.engine` set to `compressor` unless the user explicitly chose the Memthena ContextEngine.

For another local agent without a native plugin, use the host-neutral `bridge recall` and `bridge capture` commands rather than creating a second memory store.

For the per-user command line (`memthena` on PATH), unpack the verified standalone archive's `llm-brain/` folder to `~/.local/lib/llm-brain/VERSION/` (the layout `memthena update` manages) and point the `~/.local/bin/memthena` and `~/.local/bin/llm-brain` symlinks at its `bin/memthena`. The first command run from there sets up the daily signed update job for this user only (no sudo, no network); `memthena update off` or `memthena update unschedule` turns it off.

## Test before claiming success

1. Confirm Memthena reports the selected version and passes `detect`, `doctor` and `lint` for the configured vault.
   For the per-user standalone install, run `memthena update status` and report the daily update job it shows (the first run of the installed CLI sets it up; `memthena update schedule-auto` does the same by hand). `schedule=skipped` with a reason is fine to report as is.
2. Resolve one approved workspace and recall a small provenance-labelled context block.
3. Capture one clearly marked synthetic turn, replay it and prove the replay creates no duplicate episode.
4. Confirm the test did not directly change canonical `okf/` memory and left no stuck work item.
5. Confirm unavailable or malformed recall fails open so the user's agent still works.
6. If maintenance is requested, confirm `maintenance status` is read-only and
   that any report is derived rather than canonical.

Do not use a real secret, private document or paid model call for testing.

## Finish with a simple result

Report only:

- **Installed:** version and current agent host.
- **Working:** automatic recall, automatic capture and tests that passed.
- **Stored at:** vault location and project ID.
- **Restart needed:** yes or no, with the exact action.
- **Not changed:** migrations, experimental features and any other detected agent hosts.

Keep technical logs available, but do not make the user read them unless a test failed.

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

## Using newer memory features (after 0.14, unreleased)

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

- **Command names.** `memthena help` lists 21 grouped commands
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
