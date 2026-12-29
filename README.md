# Memthena

**Memory for AI agents, kept in plain Markdown files you own.**

<p align="center">
  <img src="docs/assets/memthena-logo.png" alt="Memthena" width="480">
</p>

[![Release](https://img.shields.io/github/v/release/w00ch3a/Memthena)](https://github.com/w00ch3a/Memthena/releases)
[![License](https://img.shields.io/github/license/w00ch3a/Memthena)](LICENSE)
[![Storage](https://img.shields.io/badge/storage-Markdown-4B5563)](references/architecture.md)

Memthena gives Codex, Claude Code, Gemini CLI, Hermes Agent and your own
agents one shared, long-term memory. Every memory is an ordinary Markdown file
with the evidence behind it. You can read it, diff it, back it up and move
it. There is no hosted service and no account.

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#whats-new-in-020">What's new</a> ·
  <a href="#which-download">Downloads</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#safety-and-privacy">Safety and privacy</a> ·
  <a href="#updates">Updates</a> ·
  <a href="#coming-from-llm-brain">Coming from LLM-Brain</a> ·
  <a href="#more-documentation">Docs</a>
</p>

<p align="center">
  <img src="docs/images/neural-expansion-hermes-tab.png" alt="Neural Expansion tab in the Hermes dashboard, showing a demo project's memory as a graph" width="900">
  <br><sub>Neural Expansion inside the Hermes dashboard (demo brain, fictional content).</sub>
</p>

## What it is

- **Filesystem-first.** Memories are Markdown in
  [Open Knowledge Format v0.3](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md).
  Sources, decisions and a hash-chained audit log sit beside them. The files
  are the only source of truth.
- **For every agent you use.** Plugins for Codex, Claude Code and Gemini CLI,
  a memory provider for Hermes, an MCP server, and a plain CLI for anything
  else.
- **Evidence-backed.** Agents get decisions, conventions and corrections with
  the file each one came from, so they can check before they act.
- **Measured.** In memory-on versus memory-off runs with a real agent,
  coding tasks that depend on project memory passed **100%** with memory and
  **3%** without. No task scored worse with memory on.
  [Full results](docs/real-eval-results.md).
- **Nothing is silently lost.** Old values are kept as history, retraction is
  explicit, and every change is in the audit log.

## Quick start

**Easiest:** give [`install_prompt.md`](install_prompt.md) to your agent and
choose **Install it for me**. It installs a checksum-verified release for your
user, tests it, and sets up the daily signed update (see [Updates](#updates)).

**By hand** (Bash, Python 3 and the pinned PyYAML):

```bash
git clone https://github.com/w00ch3a/Memthena.git && cd Memthena
python3 -m venv .venv
.venv/bin/pip install --require-hashes --no-binary PyYAML -r requirements-okf.lock
export MEMTHENA_OKF_PYTHON="$PWD/.venv/bin/python"

mem="./bin/memthena --root /path/to/vault"
$mem project ensure /path/to/repository
$mem search PROJECT_ID "current task" --require-evidence
$mem pack build PROJECT_ID --task "current task" --budget-tokens 4000
```

`llm-brain` still works as an alias for `memthena`, so existing scripts,
hooks and agent instructions keep running.

**Connect your agents:**

| Agent | How |
|---|---|
| Codex, Claude Code, Gemini CLI | Install the release's plugin archive. See [Install](docs/guide.md#install). |
| Hermes Agent | Unpack the Hermes archive into `$HERMES_HOME/plugins/`, then `hermes memory setup llm-brain`. See the [Hermes guide](integrations/hermes/llm-brain/README.md). |
| Any MCP client | `{"mcpServers": {"memthena": {"command": "memthena", "args": ["mcp", "serve", "--brain", "/path/to/vault"]}}}` |
| Anything else | `memthena bridge recall` and `memthena bridge capture`. See the [guide](docs/guide.md#host-neutral-bridge). |

## What's new in 0.20

**0.20 moves the heavy work into one compiled Rust helper, `memthena-core`,
and gets much faster.** The `memthena` command stays Bash, your memories stay
plain Markdown, and nothing needs migrating.

| | 0.19 | 0.20 |
|---|---|---|
| Hybrid search | 13.7 s | **2.5 s** |
| Recall | 20.5 s | **6.4 s** |
| Index build | 63 s | **6.1 s** |

| | |
|---|---|
| **Rust core** | `memthena-core` parses YAML frontmatter with one parser and decides who may see each record, for a whole batch at once. Ambiguous headers fail closed: duplicate keys, unknown aliases, custom tags and a misplaced BOM are rejected. The same binary runs search, index builds, the lookup service, the bundled embedder, the extractor, System One and the MCP server. |
| **Faster index builds** | A project is scanned in one process, and the bundled embedder loads its model once per build instead of once per record. |
| **Faster search** | Lexical search reads scores prepared by the core instead of starting a Python scorer for every query. |
| **Every platform** | Release archives carry `memthena-core` for Linux x86_64, Linux arm64, macOS arm64 and macOS x86_64. `memthena doctor` prints the binary it selected. |
| **0.20.1: macOS fix** | On macOS, search could try to run the Linux core and print `cannot execute binary file` before carrying on. The CLI now picks a core this machine can run, so the message is gone. |

`memthena-core` is required; if it is missing, Memthena stops with an error
rather than guessing. **No third-party model.** Hybrid search still uses
Memthena's own embedder. Full notes: [v0.20.0](docs/releases/v0.20.0.md),
[v0.20.1](docs/releases/v0.20.1.md). No vault migration.

### Which download?

Every release is on the [releases page](https://github.com/w00ch3a/Memthena/releases).
Check each archive against its `.sha256` file before unpacking.

| Archive | For |
|---|---|
| `llm-brain-VERSION-standalone.tar.gz` | The per-user command line (`memthena` on your PATH) and the MCP server. Unpack its `llm-brain/` folder to `~/.local/lib/llm-brain/VERSION/` and point `~/.local/bin/memthena` at its `bin/memthena`. The daily signed update keeps this install current. |
| `llm-brain-VERSION-plugin.tar.gz` | Codex, Claude Code and Gemini CLI. See [Install](docs/guide.md#install). |
| `llm-brain-VERSION-hermes.tar.gz` | Hermes Agent. Unpack it into `$HERMES_HOME/plugins/`, then run `hermes memory setup llm-brain`. |
| `llm-brain-VERSION-extractor.tar.gz` | Optional. Memthena's own extractor model, which turns episodes into memories. Normally installed with `memthena models install extractor`. |
| `llm-brain-VERSION-system-one-32m.tar.gz` | Optional. The larger System One model for keep and relevance decisions. Normally installed with `memthena models install system-one-32m`. |

From source, the checkout has no compiled core: run
`cargo build --release --locked --manifest-path core/Cargo.toml` first.

## What's new in 0.19

| | |
|---|---|
| **OKF v0.3** | Canonical knowledge is now produced and read as [Open Knowledge Format v0.3](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md). New bundles declare `okf_version: "0.3"`. Frontmatter uses YAML 1.2 and rejects duplicate keys, timestamps are RFC 3339, actors use `<scheme>:<id>` (only `human:` counts as human-reviewed), and consumers accept null, empty and single-item values and keep unknown fields, with warnings. `superseded_by` is followed, with new `okf retire` and `okf move` helpers. |
| **v0.2 to v0.3 migration** | Existing OKF v0.2 bundles stay v0.2 and readable until you migrate them. Run `migrate check` first: it is read-only and reports `okf_v02_bundles` and `bare_path_fields`. `migrate apply --all` then sets v0.3, rewrites v0.2 bare paths, keeps root `index.md` metadata, keeps secrets byte for byte and owner-only, keeps a backup and rollback, and is safe to run again. |
| **Mixed-version replication** | Replication writes v0.3 manifests and accepts v0.2 and v0.3 manifests, noting a mixed version; other versions are refused. |

Full notes: [v0.19.0](docs/releases/v0.19.0.md). Installing 0.19.0 or updating
with `update apply` does not change existing bundles. `upgrade apply` stages
the vault through the migration, so it converts OKF v0.2 bundles to v0.3. Run
`migrate check` first. Upgrade every install that shares a vault before it is
migrated: 0.18 and earlier report a lint error on a bundle whose root
`index.md` says v0.3.

## What's new in 0.18

| | |
|---|---|
| **Memthena's own embedder, on by default** | Search and packs are hybrid: lexical BM25F plus Memthena's tiny bundled embedder (4 MB, CPU only, no network). `MEMTHENA_EMBED=0` gives lexical-only search, as in 0.17. |
| **Chunked embedding** | Long records get one vector per overlapping 128-token window and score by their best window, so the end of a long record is searchable too. |
| **Vector floor** | Records that only the vector search found are dropped below cosine 0.30 (`MEMTHENA_VECTOR_MIN`) or more than 0.30 under the best match (`MEMTHENA_VECTOR_MARGIN`), so packs aren't padded with weak neighbours. Lexical hits are never dropped. |
| **Owner-only leak fix** | Automatic merge, contradiction and duplicate-title checks only compare records with the same audience, so a write can no longer merge into, retire or learn about a record its writer may not see. |
| **Faster calls, green CI** | Provider calls no longer wait at least a second each, the model-runtime probe runs once per command, and the test suite passes on macOS as well as Ubuntu. `doctor` no longer misreads a Hermes `plugins:` block that contains a comment line. |

**No third-party model.** No third-party or cloud model is used for
ingestion, retrieval, answering or judging. Memthena's own models are
optional; its embedder is on by default and tiny: `lbembed-v2-int4`, about
4 MB on disk (3,993,449 bytes), 7.4M parameters at 4-bit, run by `memthena-core`,
about 20–25 MB of RAM and about 30 ms per 512-token window on a CPU.
The first `index build` with it is slower than lexical-only (about 0.4 s per
record, measured in CI). See [Benchmarks](#benchmarks).

Full notes: [v0.18.0](docs/releases/v0.18.0.md). No vault migration; the next
`index build` adds the vectors.

## What's new in 0.17.1

| | |
|---|---|
| **Lock race fixed** | Two writers can no longer hold the vault lock at once. Clearing a stale lock now re-checks the owner first, so a live lock is never deleted. Upgrade every install that writes to a shared vault. |
| **Stricter checks** | CI on every change, ruff, mypy and shellcheck in the gate, ratchets against new swallowed errors, and a secret scan that catches a key and value split across lines. |

Full notes: [v0.17.1](docs/releases/v0.17.1.md). No vault migration.

## What's new in 0.17

| | |
|---|---|
| **Memthena's own extractor** | `reflect run --provider memthena` turns episodes into memories with a small Memthena-trained model (CPU only, no network). Install it with `memthena models install extractor`. |
| **No review queue** | Memthena decides every memory itself: committed, tentative (forgotten unless repeated) or dropped. Secrets are dropped and personal memories stay owner-only. `MEMTHENA_DECISIONS=review` brings the queue back. |
| **Contradictions caught** | A newer fact that contradicts an older one (a changed value, a new owner, a team move, different days) replaces it; stale echoes go with it. |
| **Local and offline** | Context-window budgets, a lean MCP tool profile, compact packs, a local embedder, quote-grounded candidates and one `MEMTHENA_OFFLINE=1` switch. Third-party models are bring-your-own only. |

Full notes: [v0.17.0](docs/releases/v0.17.0.md). No vault migration.

## What's new in 0.16

| | |
|---|---|
| **Hermes 1.0 ready** | The Hermes plugin uses only Hermes 1.0's public plugin API. The optional context engine is removed. |
| **Neural Expansion privacy fix** | Exports and snapshots now follow owner-only, secret and share-scope rules, and a bad link no longer fails the export. |
| **Safer memory** | Lessons are no wider than their evidence, flip-flops and source-dropping merges are held, and forgetting also clears record caches. |
| **Tidier recall** | Common query words count less, packs keep at most 2 records per session and show source counts, and high-risk packs flag changed code anchors. |
| **Capture provenance** | Captures record the writer model, flag hidden zero-width and bidi characters, and scheduled or sub-agent sessions stay read-only. |
| **Google Workspace rule** | Gmail and Drive content expires after 30 days, stays out of exports and eval sets, and `doctor workspace purge` removes it. |

Full notes: [v0.16.0](docs/releases/v0.16.0.md). No vault migration.

## What's new in 0.15

| | |
|---|---|
| **Much faster lookups** | On a 5,000-record brain, a repeated search takes about **32 ms**, down from 2.8 s in 0.14. MCP search answers in about **1 ms**. Project briefs and `browse show` went from 17–19 s to about 33 ms. Across all lookup commands it is about **112× faster** than 0.14. |
| **Resident lookup service** | A small per-user service keeps recent answers in memory and starts on its own with the MCP server and Hermes. If it isn't running, Memthena quietly reads the files as before. Answers are identical either way. |
| **Disputed memories sort themselves out** | When a newer claim has less backing than the current one, it is marked disputed instead of replacing it. Once enough independent sources agree, it takes over on its own. Nothing waits for a person. |
| **Current-only search** | Plain `search` now returns only current values. Add `--all-versions` to see every version, or `--historical` / `--as-of` for history. |
| **Neural Expansion fixed** | "My brain" pages show every current record, including ones edited since the last index build. Editing a record no longer breaks the export. |
| **Simpler** | `memthena help` lists 21 commands instead of about 60, and older command names still work. Fewer switches. Safety checks that used to wait for a human now resolve on the spot and are logged. |
| **Signed self-updates** | Your per-user install keeps itself current from memthena.com, signed and verified, with automatic rollback. Everything it sends is listed under [Updates](#updates). |

Speed figures are warm medians on a local disk, synthetic 5,000-record vault,
with answers held by the service. The first lookup after a change takes the
normal path. `pack build` and `bridge recall` write files, so only their
search step is served from memory (about 2–3× faster). Full notes:
[v0.15.0](docs/releases/v0.15.0.md). No vault migration.

## Benchmarks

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

## How it works

- **Files first.** Every lookup is computed from the Markdown files by the
  normal code path, with every visibility, scope, retraction and supersession
  rule applied.
- **Answers held in memory, never on disk.** The lookup service only replays
  an answer to the identical request (same build, arguments, folder and
  principal). Any write to the brain changes a generation token, and every
  held answer is dropped at once. A periodic sweep catches edits made outside
  Memthena. The cache folder holds file stamps only, never record content,
  and never lives in your vault.
- **One current value per fact.** When a value changes, every older copy is
  retired from packs, recall and search, but kept as history.
- **Weak claims can't overwrite strong ones.** A newer value with fewer
  independent sources stays a candidate. Packs show a short "disputed" note
  with counts only. When its support catches up, it is promoted
  automatically. `--overrule-belief` remains as an optional manual override.
- **Bad links are dropped, not held.** A reference to an unknown record, or one
  the writer can't see, is dropped and logged, and the memory is saved
  without it.

## Safety and privacy

- **Secrets stay put.** Secret-bearing records are kept byte for byte,
  owner-only, and are left out of every export, pack and share.
- **Each agent sees only what it may.** Principal and share-scope rules apply
  to search, packs, recall, MCP and Neural Expansion. Record ids are
  scope-checked, so an agent can't read or change a record by guessing its id.
- **Per-user by design.** Each OS user has their own install, brain, service
  and update job. The service's socket is owner-only (`0600`). Several users
  or agents on one machine never share state.
- **Your brain stays on your machine.** Memthena never sends memory
  anywhere, and no third-party or cloud model sees it. Its only internet traffic is the signed update check, plus
  release downloads when you run `upgrade` or `models install` yourself. See
  [Updates](#updates).
- **One writer at a time.** Writes take a vault lock. A lock is only cleared
  as stale after its owner is checked again, so two writers never run at once,
  even on a vault shared between machines (every install needs 0.17.1 or
  later).
- **Neural Expansion is private.** Exports are principal-filtered, written
  owner-only outside the vault, and never served to other machines. See
  [`neural-expansion/PRIVACY.md`](neural-expansion/PRIVACY.md).
- **Public releases are scanned.** Archives exclude vault records, captures,
  usernames, home paths, private addresses and host identifiers.

## Hermes and Neural Expansion

Neural Expansion is a read-only, offline graph view of your memory. In Hermes,
`/neural-expansion` shows a synthetic demo, and `/neural-expansion export`
builds this profile's brain once `"neural_expansion_export": true` is set. You
also get a **Neural Expansion** dashboard tab (loopback only, sandboxed, no
network). Profile setup and options: [Hermes guide](integrations/hermes/llm-brain/README.md).

## Two people, one server

Give each person their own OS account and brain, and run one stdio MCP server
per person over SSH. The OS keeps the brains apart, and nothing listens on a
port. See [Two people, one server, two brains](docs/guide.md#two-people-one-server-two-brains).

## Updates

A per-user install keeps itself up to date from the signed release channel
on memthena.com. Once a day, a small per-user job runs `memthena update
apply`. You don't need to do anything, and `memthena update off` stops it.
The only update network traffic is from that daily job and from `update
check` or `update apply` when you type them. Two other commands go online,
and only when you type them: `upgrade`, when it has no local release files,
and `models install`. Both download release files from GitHub. Nothing else
phones home.

```bash
memthena update status     # on or off, the daily job, last check, last result (no network)
memthena update check      # is there a newer signed release?
memthena update apply      # verify, install, self-check; rolls back by itself on failure
memthena update rollback   # go back to the version kept before the last update
memthena update off        # stop all update network calls, the daily job too (update on to undo)
memthena update unschedule # remove the daily job (update schedule puts it back)
```

`apply` asks nothing. It verifies, installs and checks the new version,
then either keeps it or puts the old one back.

**The daily job.** The job is installed for your user when the per-user
install is set up or upgraded, and again after each update. It is never
installed system-wide, never with `sudo`, and never for a git checkout or a
host plugin. Each machine and user gets a random time of day, and each run
waits up to another 30 minutes at random, so installs don't all call at once.
It runs `~/.local/bin/memthena update apply --scheduled`, which sends the
same two or three GET requests described below and nothing else. It writes
its output to `~/.local/state/llm-brain/update/scheduled.log`.

| System | What is installed | Remove it by hand |
|---|---|---|
| macOS | LaunchAgent `~/Library/LaunchAgents/com.memthena.update.plist`, loaded with `launchctl bootstrap gui/<your uid>` | `launchctl bootout gui/$(id -u)/com.memthena.update` and delete the file |
| Linux with systemd | `~/.config/systemd/user/memthena-update.service` and `.timer` (`OnCalendar` daily, `RandomizedDelaySec=1800`, `Persistent=true`), enabled with `systemctl --user` | `systemctl --user disable --now memthena-update.timer` and delete both files |
| Other Linux | one line in your own crontab, ending `# memthena-update`; your other lines are kept | `crontab -e` and delete that line |

`memthena update unschedule` does the removal for you and remembers it, so
later upgrades won't add the job back. `memthena update schedule` adds it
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
`MEMTHENA_STANDALONE_ROOT` when you set them. Your vault is never read or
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

This release ships with the production update key pinned. A build with
no pinned key refuses to check at all, sends nothing and installs no
daily job.

**Install, self-check and rollback.** An update installs into
`~/.local/lib/llm-brain/NEW/` and then switches the `~/.local/bin/memthena`
(and `llm-brain`) symlinks in one step. The old version folder is kept, and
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

**Turning it off.** There is one switch. `memthena update off` writes
`updates=off` to `~/.config/llm-brain/update.conf`, and
`MEMTHENA_UPDATE=0` (or the older `LLM_BRAIN_UPDATE=0`) does the same for a single
shell. While it is off, `check` and `apply`, including the daily job's runs,
print `update=off network=none` and make no request. `update on` turns
everything back on and restores the daily job. `rollback` and `status` still
work, because they need no network.

**Overrides**, for self-hosting and tests: `MEMTHENA_UPDATE_URL` sets
another manifest address (https only), and `MEMTHENA_UPDATE_PUBKEY` names a
minisign `.pub` file to trust instead of the pinned key. Both are read only
from your environment.


## Upgrading

```bash
memthena upgrade check --all --host auto --target VERSION
memthena upgrade apply --all --host auto --target VERSION --plan-hash HASH
memthena upgrade verify --receipt RECEIPT
```

`upgrade` handles host plugins and vault migrations. It keeps a backup and a
rollback tree, verifies before switching over, and never migrates a live vault
during ordinary use. Release notes: [`docs/releases/`](docs/releases/).

## Coming from LLM-Brain

Memthena is the same project, renamed. Your brain is untouched.

| | Before | Now |
|---|---|---|
| Command | `llm-brain` | `memthena` (`llm-brain` still works) |
| Settings | `LLM_BRAIN_*` | `MEMTHENA_*` (`LLM_BRAIN_*` still read; `MEMTHENA_*` wins if both are set) |
| Repository | `github.com/w00ch3a/LLM-Brain` | `github.com/w00ch3a/Memthena` (old links and clones redirect) |
| Vault format | | unchanged, no migration |
| Files on disk | `~/.local/state/llm-brain`, `~/.config/llm-brain`, … | unchanged, so older agents, rollbacks and other users' installs keep working |
| Plugin ids | `llm-brain` in Codex, Claude Code, Gemini CLI and Hermes | unchanged in 0.15, so existing installs update in place |

Nothing needs to change on your side. New scripts can use `memthena` and
`MEMTHENA_*`.

## More documentation

- [Full guide](docs/guide.md): every command and setting, retrieval controls,
  MCP server, maintenance, safety boundaries
- [Architecture](references/architecture.md) · [Evaluation](docs/evaluation.md) ·
  [Real-agent results](docs/real-eval-results.md)
- [Changelog](CHANGELOG.md) · [Releasing](RELEASING.md) ·
  [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

Development: `bash scripts/quick-gate.sh` for each change (the same check CI runs),
`bash tests/release-readiness-self-check.sh` before a release. Licence: [LICENSE](LICENSE).
