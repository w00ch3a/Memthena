# Memthena

**One intelligence. Infinite possibilities.**

Memthena (formerly LLM-Brain) is the same project under a new name. Nothing on disk changes: the `llm-brain` command, `LLM_BRAIN_*` settings, plugin ids and your vault keep working exactly as before. `memthena` and `MEMTHENA_*` are new aliases for the same things (when both are set, `MEMTHENA_*` wins).

<p align="center">
  <img src="docs/assets/llm-brain-logo.png" alt="Memthena" width="480">
</p>

[![Release](https://img.shields.io/github/v/release/w00ch3a/LLM-Brain)](https://github.com/w00ch3a/LLM-Brain/releases)
[![License](https://img.shields.io/github/license/w00ch3a/LLM-Brain)](LICENSE)
[![Storage](https://img.shields.io/badge/storage-Markdown-4B5563)](references/architecture.md)

**Plain-Markdown project memory for AI agents, with the evidence behind every claim.**

Memthena gives Codex, Claude Code, Gemini CLI, Hermes Agent and other agents a
shared memory that lives in ordinary files. No database, no daemon, no hosted
service.

<p align="center">
  <a href="#start-here">Start here</a> ·
  <a href="#why-it-helps">Why it helps</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#hermes-and-neural-expansion">Hermes</a> ·
  <a href="#label-lineage">Lineage</a> ·
  <a href="#upgrading">Upgrading</a> ·
  <a href="#more-documentation">Docs</a>
</p>

<p align="center">
  <img src="docs/images/neural-expansion-hermes-tab.png" alt="Neural Expansion tab in the Hermes dashboard, showing a demo project's memory as a graph" width="900">
  <br><sub>Neural Expansion inside the Hermes dashboard (demo brain, fictional content).</sub>
</p>

## Start here

| If you want to… | Go to… |
|---|---|
| Install with safe defaults | [`install_prompt.md`](install_prompt.md) |
| Read the full guide (every command and setting) | [`docs/guide.md`](docs/guide.md) |
| Understand storage and authority | [`references/architecture.md`](references/architecture.md) |
| Connect Hermes memory | [`integrations/hermes/llm-brain/README.md`](integrations/hermes/llm-brain/README.md) |
| Upgrade or publish safely | [`skills/llm-brain-upgrade/SKILL.md`](skills/llm-brain-upgrade/SKILL.md), [`RELEASING.md`](RELEASING.md) |

The README is the versioned front door. Details live in the linked guides, so
they stay reviewable with the code. Examples use placeholders and fictional
data.

## Why it helps

- **Agents remember decisions, conventions and corrections** across sessions,
  and cite the source file for each.
- **Measured with a real agent.** In our memory-on versus memory-off runs
  (Codex, 3 repeats per task):
  - coding tasks that depend on project memory: **100%** pass with memory,
    **3%** without;
  - research recall tasks: **27%** with memory at first, **67%** after the
    v0.8.2 recall fixes (10% without memory);
  - no task scored worse with memory on. Full tables and costs:
    [`docs/real-eval-results.md`](docs/real-eval-results.md).
- **Inspectable and portable.** Knowledge is Markdown in
  [Open Knowledge Format v0.2](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/3fcbb9f828c2f23d109c855ee403c3a4c81f3a96/okf/SPEC.md);
  raw sources, review decisions and a hash-chained audit log sit beside it.
- **Nothing is silently forgotten.** Retraction is preview-then-confirm, and
  maintenance reports are derived data that never delete or promote memory.

Safe defaults: Current-state retrieval is opt-in (`--intent current_state`),
and `LLM_BRAIN_COMMITMENT_POLICY=shadow` is the default commitment policy. See
the [guide](docs/guide.md#retrieval-and-memory-control).

## Quick start

**Easiest:** give [`install_prompt.md`](install_prompt.md) to your agent and
choose **Install it for me**. It installs a checksum-verified release and
tests it.

**By hand** (Bash, Python 3 and pinned PyYAML):

```bash
git clone https://github.com/w00ch3a/LLM-Brain.git && cd LLM-Brain
python3 -m venv .venv
.venv/bin/pip install --require-hashes --no-binary PyYAML -r requirements-okf.lock
export LLM_BRAIN_OKF_PYTHON="$PWD/.venv/bin/python"

brain="./bin/llm-brain --root /path/to/llm-brain-vault"
$brain project ensure /path/to/repository
$brain search PROJECT_ID "current task" --require-evidence
$brain pack build PROJECT_ID --task "current task" --budget-tokens 4000
```

The plugin archive also installs into Codex, Claude Code and Gemini CLI; see
[Install](docs/guide.md#install).

## Hermes and Neural Expansion

**Memory provider.** Unpack the release's `llm-brain-VERSION-hermes.tar.gz`
into `$HERMES_HOME/plugins/`, then:

```bash
hermes memory setup llm-brain
hermes memory status
```

Settings go in `$HERMES_HOME/llm-brain.json` (`vault_root`, `cli_path`,
`project_id`, …). Details: [Hermes plugin guide](integrations/hermes/llm-brain/README.md).

**Neural Expansion** is a read-only, offline graph view of your memory. To use
it inside Hermes, add `llm-brain` to `plugins.enabled` in `config.yaml` and
restart Hermes. You get:

- `/neural-expansion` builds the synthetic demo; `/neural-expansion export`
  builds this profile's brain once `"neural_expansion_export": true` is set in
  `llm-brain.json`. The reply is a link to a private (`0600`) page under
  `$HERMES_HOME/neural-expansion/`.
- A **Neural Expansion** dashboard tab (loopback clients only, sandboxed
  iframe, no network access).

<p align="center">
  <img src="docs/images/neural-expansion-slash-command.png" alt="/neural-expansion export reply with a link to a private 0600 page" width="760">
</p>

> **Profiles:** if llm-brain lives in a named profile
> (`~/.hermes/profiles/NAME`), enable it in that profile's `config.yaml`
> **and** in the root `~/.hermes/config.yaml`. The dashboard serves tab files
> using the root config, so otherwise the tab is missing or blank.

Exports are principal-filtered and never written inside the vault. Don't
share, sync or serve them. More: [`neural-expansion/README.md`](neural-expansion/README.md),
[`neural-expansion/PRIVACY.md`](neural-expansion/PRIVACY.md).

## Multi-user brains

Two people on one server: give each person their own OS account and brain, and
run one stdio MCP server per person over SSH. The OS keeps the brains apart;
nothing listens on a port.

```json
{"mcpServers": {"llm-brain": {"command": "ssh",
  "args": ["-T", "alex@server", "~/.local/bin/llm-brain", "mcp", "serve", "--brain", "~/brain"]}}}
```

Setup, forced-command SSH keys and the single-account trade-offs:
[Two people, one server, two brains](docs/guide.md#two-people-one-server-two-brains).

## Label lineage

Memory changes are recorded as labels in an append-only, hash-chained ledger,
so you can see where a decision changed without anything being deleted.

```bash
llm-brain label add PROJECT okf/claims/sensor-v2.md decision-point:hardware --reason "sensor choice"
llm-brain lineage show PROJECT --decision hardware
```

```text
Tree:
  Use a DHT22 sensor for humidity [okf/claims/sensor-v1.md] {superseded-by, superseded-by:okf/claims/sensor-v2.md}
    └─ Switch humidity sensor to SHT41 [okf/claims/sensor-v2.md] {decision-point:hardware}
Timeline (* = decision tree changed here):
 * 2026-03-01T00:00:00  supersedes  okf/claims/sensor-v2.md — okf/claims/sensor-v1.md (Use a DHT22 sensor for humidity)
```

Labels also show in Neural Expansion's detail panel:

<p align="center">
  <img src="docs/images/neural-expansion-lineage-detail.png" alt="Neural Expansion detail panel showing a record's lineage label and its superseded predecessor" width="820">
</p>

`invalidate preview|apply` marks related records KEEP, STALE, REPLACE or
UNKNOWN, and search and packs accept `--label` / `--without-label`. See the
[v0.9.0 notes](docs/releases/v0.9.0.md).

## In development (after 0.14)

Not released yet; built on the 0.14 line. No vault migration.
- **Human review lapses after an edit.** A record is `human-reviewed` only
  when a person verified it at or after its last edit; `verify` re-verifies,
  and `hold set` locks a record against agent changes (human CLI only, not MCP).
- **Every older copy of a changed value is retired.** A fact confirmed many
  times and then changed once comes back only as the new value in packs,
  recall and MCP search; the count of omitted copies is reported.
- **Record ids stay in scope.** A command scoped to a principal cannot read or
  change another owner's record by id, and an unknown or out-of-scope
  predecessor or dependency link is dropped at promotion (with an audit note)
  instead of being followed.
- Re-syncing a document no longer makes old facts look new: episodes and
  promoted records keep a stable `brain_first_seen_at` (the earliest time the
  same bytes or the same fact was retained), and pack timelines and recall use
  it for age. Which value is current is still decided by the latest write.
- One newer source can no longer quietly replace a well-supported value,
  whether it names it with `brain_supersedes` or just shares its state key.
  It is kept as a contested candidate, with no review for a person: the well-supported value stays current, packs and
  recall note that it is disputed, and the newer value is promoted on its
  own once as many independent sources agree. `--overrule-belief` remains an
  optional manual override.
- `search` shows current values only by default, like MCP search and recall;
  add `--all-versions` to see replaced copies.
- **No promotion waits for a person.** Every promotion screen resolves on the
  spot and is audited: a risky change (a content-losing merge, an unscoped
  safeguard-relaxing lesson, a duplicate) is rejected, an outlier is kept as a
  contested candidate, and a look-alike entity becomes its own record. The
  override flags stay as optional manual paths.
- **Fewer switches.** The eight experiment gates and the off-switches for
  default-on behaviour and safety guards are gone; user-facing opt-ins and
  tuning values stay.

## Indexes stay out of the vault

Search, graph and vector indexes are derived data, so each user's install now
keeps them in its own cache (`llm-brain index path PROJECT` shows where), not
in the vault. A shared or synced vault no longer carries one machine's index
files, and building an index writes nothing to the vault. An index an older
release left inside the vault is still read until a new one is built; to tidy
it away, preview with `llm-brain doctor --remove-vault-indexes --dry-run`,
then run it without `--dry-run`. It moves the folders to a backup, and
`llm-brain doctor --restore-vault-indexes STAMP` undoes it.

## About 20 commands

`llm-brain help` now lists about 20 commands instead of about 60. Related
commands are grouped: record views (intentions, labels, lineage, state,
procedure runs and the rest) live under `memory`; `hold`, `conflict`,
`verify` and `validate` under `review`; `share`, `custody`, `stats`,
`health`, `lint` and `secret-scan` under `doctor`; `topic`, `detect` and
`root` under `project`; `reflect` and `maintenance` under `work`; host tools
under `host`. Every older name still works as a hidden alias, so hosts, MCP
servers and scripts need no change. Two commands with no callers, `map` and
`reconcile`, are gone (reconcile scans still run after every ingest).

## One privacy check

Every surface that shows memory (search, packs, recall, briefs, MCP, the
lookup service, exports, share audits and Neural Expansion) now asks one
visibility rule, with a Python and a shell copy that a test holds together
record for record. Where older copies disagreed on an unusual record, it is
now hidden if any of them hid it, so nothing became visible to anyone new.
Write share scopes exactly as `this-agent`, `this-owner` or `all-agents`:
another spelling (`This-Owner`) hides the lesson from everyone, and a private
lesson marked `all-agents` stays owner-only.

## Faster lookups

`llm-brain service start` runs a small per-user lookup service that keeps
lookup answers in memory and serves them over an owner-only local socket.
Repeated `search`, `brief PROJECT` and `browse show` calls, MCP `brain_search`,
and the search step inside `pack build` and `bridge recall` then answer in
milliseconds instead of re-reading the brain file by file. The MCP server and
the Hermes plugin start it on their own; `service status` shows hits and
`service stop` ends it.

On a 5,000-record test vault a repeated `search` takes about 32 ms instead of
about 2.2 s, MCP `brain_search` about 1 ms, and `brief` and `browse show`
about 35 ms instead of 18.7 s and 16.8 s in 0.14. Across the lookup commands
that is about 112x faster than 0.14 (23x at 600 records, 10x on a real
vault). `pack build` and `bridge recall` write files, so only their search
step comes from memory: about 2-3x faster.

Answers are always computed by the normal code path, so every visibility,
scope, owner-only, retraction, supersession, provenance and explain rule is
unchanged; the service only replays an answer to the identical request
(same CLI build, arguments, directory and environment, so the principal is
part of it). An answer is dropped when any write command changes the brain's
generation token, when a periodic file sweep sees an outside edit, or after
`LLM_BRAIN_SERVICE_TTL_SECONDS` (60). Nothing from a record is written to
disk: the cache folder holds only a catalogue of file stamps. The Markdown
files stay the only source of truth; when the service is stopped, missing or
unsafe, lookups silently use the files. It has no off-switch because it never
changes an answer. Writers on older builds do not
bump the generation token, so on a brain shared with them the sweep
(`LLM_BRAIN_SERVICE_SWEEP_SECONDS`, 30) is what notices their edits.

## What's new in 0.14

Seven memory-quality and safety changes. Memories that relax a safeguard
stay scoped to their task. Lessons carry a share scope, and a read-only
`share audit` probes for leaks. Every ingest transform is recorded, and
`custody verify` re-checks stored sources. Packs reserve room for open
conflicts, flag failure-derived lessons to check evidence first, and can
be laid out by query intent (`--layout auto`, off by default). Look-alike
names never merge, and `eval run` reports leak-free scores. No vault
migration. Details: [v0.14.0 notes](docs/releases/v0.14.0.md).

## What's new in 0.13

Fifteen memory-quality and safety changes, and support for Hermes 0.23. Stale
writes on shared vaults are refused, and current packs carry only current
versions. As-of packs abstain when the records don't settle a value. Replaced
versions are not promoted again, and conflict decisions re-open when the
evidence changes. Nested projects inherit parent memory only when they declare
it. Host-native memory files can be snapshotted read-only and diffed. Two new
Hermes options (`raw_secret_custody`, `snapshot_host_memory`) are off by
default. No vault migration. Details:
[v0.13.0 notes](docs/releases/v0.13.0.md).

## What's new in 0.12

LLM-Brain is now Memthena: same project, same brain, nothing renamed on disk
(`memthena` and `MEMTHENA_*` are aliases). Large and network-shared vaults are
much faster: on a 5,000-record vault `doctor` went from 306 s to 0.6 s and
`index build` from 208 s to 1.5 s, with search output unchanged. A 4 MB
embedder is bundled (`MEMTHENA_EMBED=1`), the System One review model is opt-in
(`MEMTHENA_S1=1`) and can only make a review more cautious, and a larger 32m
model is an optional per-machine download. `migrate okf-backfill` adds OKF
`description:` lines with a read-only `--check` and a byte-for-byte `--undo`.
Nine smaller memory features are listed in the notes. No vault migration.
Details: [v0.12.0 notes](docs/releases/v0.12.0.md).

## What's new in 0.11

The review queue only holds real exceptions now. A tiered review policy
(default) stores routine captures without a human step, and
`review sweep --dry-run|--apply|--undo` clears an existing backlog with a
token-confirmed apply and a byte-for-byte undo. Nothing is deleted. Secret-like
records stay as written, owner-only and out of exports, and health, privacy,
legal and finance facts are stored owner-only. `LLM_BRAIN_REVIEW_POLICY=strict`
keeps the old review behaviour. Lexical profile v2 is the default search
scorer, with link anchors and state order always on. 0.11 also ships everything prepared for 0.10 below.
No vault migration. Details: [v0.11.0 notes](docs/releases/v0.11.0.md).

## What's new in 0.10

Safer belief updates (one outlier cannot overwrite a well-supported fact),
session and agent handover in the brief, "already ruled out" and
tried-and-reverted diffs in packs, health checks with a score, forgetting that
also clears summaries and derived files, and recall after host compaction.
No vault migration. **If several machines share a vault, upgrade them
together:** 0.10 stops older 0.10+ builds from writing a vault a newer build
has written, but 0.9.x cannot be stopped. Details:
[v0.10.0 notes](docs/releases/v0.10.0.md).

## Updates

A per-user install keeps itself up to date from the signed release channel
on memthena.com. Once a day, a small per-user job runs `llm-brain update
apply`. You don't need to do anything, and `llm-brain update off` stops it.
The only update network traffic is from that daily job and from `update
check` or `update apply` when you type them. No other command phones home.

```bash
llm-brain update status     # on or off, the daily job, last check, last result (no network)
llm-brain update check      # is there a newer signed release?
llm-brain update apply      # verify, install, self-check; rolls back by itself on failure
llm-brain update rollback   # go back to the version kept before the last update
llm-brain update off        # stop all update network calls, the daily job too (update on to undo)
llm-brain update unschedule # remove the daily job (update schedule puts it back)
```

`apply` asks nothing. It verifies, installs and checks the new version,
then either keeps it or puts the old one back.

**The daily job.** The job is installed for your user when the per-user
install is set up or upgraded, and again after each update. It is never
installed system-wide, never with `sudo`, and never for a git checkout or a
host plugin. Each machine and user gets a random time of day, and each run
waits up to another 30 minutes at random, so installs don't all call at once.
It runs `~/.local/bin/llm-brain update apply --scheduled`, which sends the
same two or three GET requests described below and nothing else. It writes
its output to `~/.local/state/llm-brain/update/scheduled.log`.

| System | What is installed | Remove it by hand |
|---|---|---|
| macOS | LaunchAgent `~/Library/LaunchAgents/com.memthena.update.plist`, loaded with `launchctl bootstrap gui/<your uid>` | `launchctl bootout gui/$(id -u)/com.memthena.update` and delete the file |
| Linux with systemd | `~/.config/systemd/user/memthena-update.service` and `.timer` (`OnCalendar` daily, `RandomizedDelaySec=1800`, `Persistent=true`), enabled with `systemctl --user` | `systemctl --user disable --now memthena-update.timer` and delete both files |
| Other Linux | one line in your own crontab, ending `# memthena-update`; your other lines are kept | `crontab -e` and delete that line |

`llm-brain update unschedule` does the removal for you and remembers it, so
later upgrades won't add the job back. `llm-brain update schedule` adds it
again. When updates are off, the job still starts each day. It reads the off
switch, logs `update=off` and exits without making any request.
`update status` shows which job is installed, its time, the last check and
the last result.

**What is contacted, and when.** `check` makes two HTTPS GET requests, to
`https://memthena.com/stable/update-manifest.json` and to the same address
plus `.minisig`. `apply`, whether you type it or the daily job runs it, makes the same two requests and, if a newer
version is offered, a third GET for that version's archive (under
`https://memthena.com/stable/VERSION/`). That's all. The site is hosted on
Cloudflare, which, like any web host, sees your IP address and the time of
each request.

**What is sent.** Each request is sent by `curl`, with your `~/.curlrc`
ignored, and contains only:

```
GET /stable/update-manifest.json HTTP/1.1   (or HTTP/2)
Host: memthena.com
User-Agent: memthena-update/1
Accept: */*
```

There is no query string, cookie, account, token, installation ID, version
number, hostname, path or telemetry, and nothing from your brain or its
records. The User-Agent names the update protocol, not your installed
version. If you set an `https_proxy`, curl uses it as usual. Only https is
accepted, redirects too, at most five of them. The one exception is a test
server on this machine's loopback address.

**What is stored.** Everything is under your own home folder, owner-only:

| Path | Contents |
|---|---|
| `~/.local/state/llm-brain/update/state.json` | last accepted manifest sequence and its sha256, time of the last check, last result, current and previous version, versions not to re-apply, the daily job's kind and time |
| `~/.local/state/llm-brain/update/scheduled.log` | output of the daily job |
| `~/.local/state/llm-brain/update/update.log` | one line per install, rollback or job change: time, versions, result |
| `~/.config/llm-brain/update.conf` | the off switch, written only by `update off` or `update on` |
| `~/.cache/llm-brain/update/` | the download while it is being verified; deleted afterwards |
| `~/.local/lib/llm-brain/VERSION/` | the installed versions; of the ones the updater installed, it keeps the current and previous and removes older ones |

These paths follow `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME` and
`LLM_BRAIN_STANDALONE_ROOT` when you set them. Your vault is never read or
written. The one exception is the post-install check below, which uses a
throwaway vault in a temporary folder and deletes it.

**How signing works.** Every release manifest is signed with
[minisign](https://jedisct1.github.io/minisign/) (Ed25519). The public
key is pinned inside the CLI (`lib/self_update.py`). The private key stays
offline with the publisher, encrypted with a password, and is never on
memthena.com. The manifest lists each archive's sha256 and size, plus the
version, a sequence number and an expiry date. Before anything is unpacked,
the CLI checks all of the following and refuses the update if any one fails:

- the signature is valid for a pinned key
- the manifest has not expired, and is not signed for more than 90 days
- its sequence number is not lower than one already seen, so an old manifest
  can't be replayed
- the archive's sha256 and size match the manifest
- the archive holds only plain files under one folder, and its `VERSION`
  matches

A build with no pinned key refuses to check at all, sends nothing and
installs no daily job.

**Install, self-check and rollback.** An update installs into
`~/.local/lib/llm-brain/NEW/` and then switches the `~/.local/bin/llm-brain`
(and `memthena`) symlinks in one step. The old version folder is kept, and
running sessions keep working. The new CLI then checks itself on a throwaway
vault:

1. `--version` must equal the manifest version.
2. `project ensure`, `search` and `doctor` must all succeed.

If any of these fail, the symlinks go back to the old version, the new
folder is removed, and that version is not offered again automatically.
`update rollback` does the same by hand, and running it again goes forward
again. When the Python dependency lock is unchanged, the old version's OKF
Python runtime is copied without any network use. If the lock changed, the
runtime is rebuilt with `pip --require-hashes`, which contacts PyPI.

**Per-user only.** `update apply` manages only the per-user standalone
install under `~/.local/lib/llm-brain`. It never writes outside your home
folder, never needs `sudo`, and never touches host plugins (Codex, Claude,
Gemini, Hermes or Hermes profiles) or other users' installs. Those keep their
own update paths, so it can't conflict with other agents on the same
machine. Run from a git checkout or a plugin copy, `apply` refuses and
explains why. `upgrade` (below) still handles host plugins and vault
migrations.

**Turning it off.** There is one switch. `llm-brain update off` writes
`updates=off` to `~/.config/llm-brain/update.conf`, and
`LLM_BRAIN_UPDATE=0` (or `MEMTHENA_UPDATE=0`) does the same for a single
shell. While it is off, `check` and `apply`, including the daily job's runs,
print `update=off network=none` and make no request. `update on` turns
everything back on and restores the daily job. `rollback` and `status` still
work, because they need no network.

**Overrides**, for self-hosting and tests: `LLM_BRAIN_UPDATE_URL` sets
another manifest address (https only), and `LLM_BRAIN_UPDATE_PUBKEY` names a
minisign `.pub` file to trust instead of the pinned key. Both are read only
from your environment.

## Upgrading

```bash
./bin/llm-brain upgrade check --all --host auto --target VERSION
./bin/llm-brain upgrade apply --all --host auto --target VERSION --plan-hash HASH
./bin/llm-brain upgrade verify --receipt RECEIPT
```

Upgrades keep a backup and a rollback tree and verify before cutover; ordinary
use never migrates a live vault. Notes for older standalone installs:
[Upgrade](docs/guide.md#upgrade). Release notes: [`docs/releases/`](docs/releases/).

## More documentation

- [Full guide](docs/guide.md): CLI tour, retrieval controls, MCP server,
  governed maintenance, safety boundaries
- [Architecture](references/architecture.md) · [Evaluation harness](docs/evaluation.md) ·
  [Real-agent results](docs/real-eval-results.md)
- [Changelog](CHANGELOG.md) · [Releasing](RELEASING.md) ·
  [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

Development: `bash tests/release-readiness-self-check.sh`. Licence: [LICENSE](LICENSE).
