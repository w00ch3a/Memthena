#!/usr/bin/env python3
"""Memthena 0.9 helpers: label lineage, cascading invalidation and
working-memory/recall signals.

Read commands are pure functions of the vault files and ``--now``.  The few
write commands (``label-append``, ``working-append``, ``intention-patch``,
``summaries-build``) only ever *append* operational events or rewrite derived
files; the CLI (``bin/memthena``) holds the project lock and writes the audit
row around them.  Nothing here edits, promotes or deletes canonical OKF
records: labels live in an append-only ledger beside the vault, so history is
always traceable and a removed label is a new ``unlabel`` event.
"""

from __future__ import annotations

import argparse
from collections import deque
import datetime as dt
import hashlib
import json
import math
import os
import re
import select
import signal
import shutil
import sys
import unicodedata
import urllib.parse
from pathlib import Path, PurePath
from typing import Any, Optional

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import okf  # noqa: E402
import memory_signals as ms  # noqa: E402
from memory_signals import Vault, clean, iso, now_from, parse_time, ref_list, record_created  # noqa: E402

# >>> memthena-compat
# Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
# same rule as the CLI, for when this module is entered without the CLI.
for _name, _value in list(os.environ.items()):
    if _name.startswith("LLM_BRAIN_") and len(_name) > 10:
        if _value and not os.environ.get("MEMTHENA_" + _name[10:]):
            os.environ["MEMTHENA_" + _name[10:]] = _value
# <<< memthena-compat

LEDGER = Path("lineage") / "labels.tsv"
LEDGER_HEADER = "event_id\trecorded_at\taction\tref\tlabel\ttarget\tactor\treason\tprev"
WORKING = Path("working") / "items.tsv"
WORKING_HEADER = "event_id\trecorded_at\taction\titem_id\tkind\tsession\ttext"
LABEL_RE = re.compile(r"^[a-z][a-z0-9-]{0,40}(?::[A-Za-z0-9._/@+-]{1,160})?$")
OUTCOMES = ("KEEP", "STALE", "REPLACE", "UNKNOWN")
# Labels that mark a point where the decision tree changed.
CHANGE_LABELS = ("superseded-by", "revised", "retired", "retracted", "outcome", "decision-point", "branch")
CONSTRAINT_KINDS = ("prohibition", "non-amplification", "commitment")
STOP = set("the a an and or of to in on for with is are was were be by at as it this that from what which how why when who does do did not".split())


def _sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8", "replace")).hexdigest()


def _one(text: Any, limit: int = 160) -> str:
    value = re.sub(r"\s+", " ", clean(text)).strip().replace("\t", " ")
    return value if len(value) <= limit else value[: limit - 1].rstrip() + "…"


def _created(vault: Vault, path: Path) -> dt.datetime | None:
    return record_created(vault.meta(path))


def _terms(text: str) -> list[str]:
    seen: list[str] = []
    for token in re.findall(r"[a-z0-9]+", (text or "").lower()):
        if len(token) > 2 and token not in STOP and token not in seen:
            seen.append(token)
    return seen


# ------------------------------------------------------------ label ledger

def read_ledger(root: Path) -> list[dict[str, str]]:
    path = root / LEDGER
    rows: list[dict[str, str]] = []
    if not path.is_file() or path.is_symlink():
        return rows
    names = LEDGER_HEADER.split("\t")
    for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines()):
        if number == 0 or not line.strip():
            continue
        fields = line.split("\t")
        if len(fields) != len(names):
            continue
        rows.append(dict(zip(names, fields)))
    return rows


def verify_ledger(rows: list[dict[str, str]]) -> bool:
    prev = "root"
    for row in rows:
        body = "|".join(row[key] for key in ("recorded_at", "action", "ref", "label", "target", "actor", "reason"))
        if row["prev"] != prev or row["event_id"] != _sha(prev + "|" + body)[:16]:
            return False
        prev = row["event_id"]
    return True


def active_labels(vault: Vault) -> dict[str, dict[str, dict[str, str]]]:
    """ref -> label -> latest label event, after unlabel events are applied."""
    result: dict[str, dict[str, dict[str, str]]] = {}
    for row in read_ledger(vault.root):
        bucket = result.setdefault(row["ref"], {})
        if row["action"] == "label":
            bucket[row["label"]] = row
        elif row["action"] == "unlabel":
            bucket.pop(row["label"], None)
    return result


def derived_labels(vault: Vault) -> dict[str, list[tuple[str, str, str]]]:
    """Labels computed from existing lifecycle metadata (never stored).

    Returns ref -> [(label, target, date)].  These make supersession,
    retraction and state keys traceable with the same vocabulary as ledger
    labels without writing anything.
    """
    out: dict[str, list[tuple[str, str, str]]] = {}
    resolver = vault.resolver
    for path in vault.semantic_files():
        if not resolver.visible(path, strict_principal=True):
            continue
        meta = vault.meta(path)
        rel = vault.rel(path)
        when = _created(vault, path)
        stamp = iso(when) if when else ""
        key = clean(meta.get("brain_state_key"))
        if key:
            out.setdefault(rel, []).append((f"state:{key}", "", stamp))
        for field, label in (("brain_supersedes", "superseded-by"), ("brain_version_of", "revised")):
            for ref in ref_list(meta.get(field)):
                target = resolver.canonical_ref(ref)
                if target is None or target == path or not resolver.visible(target, strict_principal=True):
                    continue
                out.setdefault(vault.rel(target), []).append((label, rel, stamp))
                out.setdefault(rel, []).append(("supersedes" if label == "superseded-by" else "revision-of", vault.rel(target), stamp))
    retractions = vault.root / "okf" / "retractions"
    if retractions.is_dir():
        for path in sorted(retractions.glob("*.md")):
            try:
                meta, _ = okf.split_frontmatter(path)
            except okf.OkfError:
                continue
            target = resolver.canonical_ref(clean(meta.get("brain_retracts")))
            if target is None or not resolver.visible(target, strict_principal=True):
                continue
            gen = meta.get("generated")
            when = parse_time(gen.get("at")) if isinstance(gen, dict) else None
            out.setdefault(vault.rel(target), []).append(("retracted", f"okf/retractions/{path.name}", iso(when) if when else ""))
    for rel, row in procedure_lifecycle(vault, now_from("")).items():
        out.setdefault(rel, []).append((f"procedure:{row['state']}", "", ""))
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention":
            continue
        status = clean(meta.get("brain_intention_status")) or "open"
        if status != "open":
            out.setdefault(f"intentions/{path.name}", []).append((f"intention-{status}", "", clean(meta.get("brain_closed_at"))))
    return out


def labels_for(vault: Vault, ref: str, stored: dict | None = None, derived: dict | None = None) -> list[str]:
    stored = active_labels(vault) if stored is None else stored
    derived = derived_labels(vault) if derived is None else derived
    names = [label for label in stored.get(ref, {})]
    names += [label + (f":{target}" if target and label in ("superseded-by",) else "") for label, target, _ in derived.get(ref, [])]
    names += [label for label, _, _ in derived.get(ref, []) if label == "superseded-by"]
    return sorted(set(names))


def label_matches(names: list[str], wanted: str) -> bool:
    for name in names:
        if name == wanted or name.split(":", 1)[0] == wanted:
            return True
    return False


def command_label_validate(args: argparse.Namespace) -> int:
    label = args.label.strip()
    if not LABEL_RE.fullmatch(label):
        print("invalid label: use name or name:value (lowercase name)", file=sys.stderr)
        return 65
    if label.startswith("outcome:") and label.split(":", 1)[1] not in OUTCOMES:
        print("outcome labels must be outcome:KEEP|STALE|REPLACE|UNKNOWN", file=sys.stderr)
        return 65
    if label.startswith("constraint:") and label.split(":", 1)[1] not in CONSTRAINT_KINDS:
        print("constraint labels must be constraint:prohibition|non-amplification|commitment", file=sys.stderr)
        return 65
    return 0


def resolve_ref(vault: Vault, ref: str) -> str:
    if ref.startswith("intentions/") or ref.startswith("working/"):
        safe, error = okf.LifecycleResolver._safe_ref(ref)
        return "" if error else safe
    target = vault.resolver.canonical_ref(ref)
    if target is None or not vault.resolver.visible(target, strict_principal=False):
        return ""
    return vault.rel(target)


def command_label_append(args: argparse.Namespace) -> int:
    """Append one label/unlabel event (CLI holds the project lock)."""
    vault = Vault(args.project_dir, args.principal)
    ref = resolve_ref(vault, args.ref)
    if not ref:
        print(f"unknown or hidden record: {args.ref}", file=sys.stderr)
        return 66
    target = ""
    if args.target:
        target = resolve_ref(vault, args.target)
        if not target:
            print(f"unknown or hidden target: {args.target}", file=sys.stderr)
            return 66
    if command_label_validate(args):
        return 65
    rows = read_ledger(vault.root)
    if rows and not verify_ledger(rows):
        print("label ledger hash chain is broken; refusing to append", file=sys.stderr)
        return 65
    current = active_labels(vault).get(ref, {})
    if args.action == "label" and args.label in current and current[args.label]["target"] == target:
        print(f"label=unchanged ref={ref} label={args.label} event_id={current[args.label]['event_id']}")
        return 0
    if args.action == "unlabel" and args.label not in current:
        print(f"label {args.label} is not active on {ref}", file=sys.stderr)
        return 65
    prev = rows[-1]["event_id"] if rows else "root"
    now = iso(now_from(args.now))
    fields = [now, args.action, ref, args.label, target, _one(args.actor, 80), _one(args.reason, 300)]
    event_id = _sha(prev + "|" + "|".join(fields))[:16]
    path = vault.root / LEDGER
    path.parent.mkdir(parents=True, exist_ok=True)
    new = not path.exists()
    with path.open("a", encoding="utf-8") as stream:
        if new:
            stream.write(LEDGER_HEADER + "\n")
        stream.write("\t".join([event_id] + fields + [prev]) + "\n")
    print(f"label={args.action} ref={ref} label_name={args.label} target={target or '-'} event_id={event_id}")
    return 0


def command_labels(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    stored = active_labels(vault)
    derived = derived_labels(vault)
    refs = sorted(set(stored) | set(derived))
    if args.ref:
        wanted = resolve_ref(vault, args.ref) or args.ref
        refs = [ref for ref in refs if ref == wanted]
    rows = []
    for ref in refs:
        for label, row in sorted(stored.get(ref, {}).items()):
            rows.append({"ref": ref, "label": label, "target": row["target"], "source": "ledger", "at": row["recorded_at"], "reason": row["reason"], "event_id": row["event_id"]})
        for label, target, at in derived.get(ref, []):
            rows.append({"ref": ref, "label": label, "target": target, "source": "derived", "at": at, "reason": "", "event_id": ""})
    if args.label:
        rows = [row for row in rows if label_matches([row["label"]], args.label)]
    rows.sort(key=lambda row: (row["ref"], row["label"], row["at"]))
    if args.json:
        print(json.dumps({"status": "ok", "ledger_verified": verify_ledger(read_ledger(vault.root)), "labels": rows}, ensure_ascii=False, separators=(",", ":")))
        return 0
    print("ref\tlabel\ttarget\tsource\tat\treason")
    for row in rows:
        print(f"{row['ref']}\t{row['label']}\t{row['target'] or '-'}\t{row['source']}\t{row['at'] or '-'}\t{row['reason'] or '-'}")
    return 0


def command_label_filter(args: argparse.Namespace) -> int:
    """Filter a ranked TSV (path first) by --with / --without labels."""
    vault = Vault(args.project_dir, args.principal)
    stored = active_labels(vault)
    derived = derived_labels(vault)
    for line in Path(args.ranked).read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        ref = line.split("\t", 1)[0]
        names = labels_for(vault, ref, stored, derived)
        if any(not label_matches(names, want) for want in args.with_label or []):
            continue
        if any(label_matches(names, drop) for drop in args.without_label or []):
            continue
        print(line)
    return 0


# ------------------------------------------------------------- lineage view

def _component(vault: Vault, seeds: set[str], stored: dict, derived: dict, depth: int = 6) -> set[str]:
    edges: dict[str, set[str]] = {}

    def link(a: str, b: str) -> None:
        if a and b and a != b:
            edges.setdefault(a, set()).add(b)
            edges.setdefault(b, set()).add(a)

    for ref, items in derived.items():
        for label, target, _ in items:
            if label in ("superseded-by", "supersedes", "revised", "revision-of"):
                link(ref, target)
    for ref, labels in stored.items():
        for row in labels.values():
            link(ref, row["target"])
    for path in vault.semantic_files():
        meta = vault.meta(path)
        for field in ("brain_depends_on", "brain_derived_from"):
            for raw in ref_list(meta.get(field)):
                target = vault.resolver.canonical_ref(raw)
                if target is not None and vault.resolver.visible(target, strict_principal=True):
                    link(vault.rel(path), vault.rel(target))
    seen = set(seeds)
    frontier = set(seeds)
    for _ in range(depth):
        frontier = {n for ref in frontier for n in edges.get(ref, set())} - seen
        if not frontier:
            break
        seen |= frontier
    return {ref for ref in seen if not ref.startswith("okf/retractions/")}


def lineage_events(vault: Vault, refs: set[str], stored: dict, derived: dict) -> list[dict[str, Any]]:
    events: list[dict[str, Any]] = []
    for ref in sorted(refs):
        path = vault.resolver.canonical_ref(ref)
        title = vault.title(path) if path is not None else ref
        if path is not None:
            when = _created(vault, path)
            events.append({"at": iso(when) if when else "", "ref": ref, "title": title, "event": "recorded", "detail": "", "changed": False, "source": "record"})
        for label, target, at in derived.get(ref, []):
            if label in ("supersedes", "revision-of"):
                other = vault.resolver.canonical_ref(target)
                events.append({"at": at, "ref": ref, "title": title, "event": label, "detail": f"{target} ({vault.title(other) if other else target})", "changed": True, "source": "derived"})
            elif label == "retracted":
                events.append({"at": at, "ref": ref, "title": title, "event": "retracted", "detail": target, "changed": True, "source": "derived"})
        for label, row in stored.get(ref, {}).items():
            name = label.split(":", 1)[0]
            events.append({"at": row["recorded_at"], "ref": ref, "title": title, "event": f"label {label}", "detail": (row["target"] + " — " if row["target"] else "") + row["reason"], "changed": name in CHANGE_LABELS and label != "outcome:KEEP", "source": "ledger", "event_id": row["event_id"]})
    # Removed labels stay visible in the timeline as history.
    for row in read_ledger(vault.root):
        if row["action"] == "unlabel" and row["ref"] in refs:
            events.append({"at": row["recorded_at"], "ref": row["ref"], "title": row["ref"], "event": f"unlabel {row['label']}", "detail": row["reason"], "changed": False, "source": "ledger", "event_id": row["event_id"]})
    events.sort(key=lambda item: (item["at"] or "9999", item["ref"], item["event"]))
    return events


def current_heads(vault: Vault, refs: set[str], derived: dict, stored: dict) -> list[str]:
    heads = []
    for ref in sorted(refs):
        names = [label for label, _, _ in derived.get(ref, [])] + list(stored.get(ref, {}))
        if any(n in ("superseded-by", "retracted") for n in names):
            continue
        if any(n in ("retired", "outcome:STALE", "outcome:REPLACE") for n in names):
            continue
        heads.append(ref)
    return heads


def render_tree(vault: Vault, refs: set[str], derived: dict, stored: dict) -> list[str]:
    children: dict[str, list[str]] = {}
    has_parent: set[str] = set()
    for ref in refs:
        for label, target, _ in derived.get(ref, []):
            if label in ("supersedes", "revision-of") and target in refs:
                children.setdefault(target, []).append(ref)
                has_parent.add(ref)
        for label, row in stored.get(ref, {}).items():
            if label.split(":", 1)[0] in ("superseded-by", "branch") and row["target"] in refs:
                children.setdefault(ref, []).append(row["target"])
                has_parent.add(row["target"])
    lines: list[str] = []

    def walk(ref: str, prefix: str, seen: set[str]) -> None:
        path = vault.resolver.canonical_ref(ref)
        title = vault.title(path) if path is not None else ref
        marks = [label for label in labels_for(vault, ref, stored, derived) if label.split(":", 1)[0] in CHANGE_LABELS + ("constraint",)]
        lines.append(f"{prefix}{title} [{ref}]" + (f" {{{', '.join(marks)}}}" if marks else ""))
        if ref in seen:
            return
        for child in sorted(set(children.get(ref, []))):
            walk(child, prefix + "  └─ ", seen | {ref})

    for root in sorted(ref for ref in refs if ref not in has_parent):
        walk(root, "", set())
    return lines


def command_lineage(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    stored = active_labels(vault)
    derived = derived_labels(vault)
    seeds: set[str] = set()
    if args.ref:
        ref = resolve_ref(vault, args.ref)
        if ref:
            seeds.add(ref)
    if args.decision:
        for ref, labels in stored.items():
            for label in labels:
                if label in (f"decision-point:{args.decision}", f"branch:{args.decision}", f"topic:{args.decision}"):
                    seeds.add(ref)
    if args.topic:
        terms = _terms(args.topic)
        for path in vault.semantic_files():
            if not vault.resolver.visible(path, strict_principal=True):
                continue
            meta = vault.meta(path)
            hay = " ".join([vault.title(path), clean(meta.get("brain_state_key")), " ".join(ref_list(meta.get("tags")))]).lower()
            if terms and all(term in hay for term in terms):
                seeds.add(vault.rel(path))
        for ref, labels in stored.items():
            if any(label.split(":", 1)[-1].lower() == args.topic.lower() for label in labels):
                seeds.add(ref)
    refs = _component(vault, seeds, stored, derived) if seeds else set()
    events = lineage_events(vault, refs, stored, derived)
    heads = current_heads(vault, refs, derived, stored)
    tree = render_tree(vault, refs, derived, stored)
    changes = [item for item in events if item["changed"]]
    if args.json:
        print(json.dumps({"status": "ok" if refs else "empty", "derived": True, "records": sorted(refs), "current": heads,
                          "changes": len(changes), "timeline": events, "tree": tree}, ensure_ascii=False, separators=(",", ":")))
        return 0
    if not refs:
        print("lineage=empty (no visible records match; labels and supersession links seed the tree)")
        return 0
    print(f"LINEAGE ({len(refs)} records, {len(changes)} change point(s); derived, read-only)")
    print("Tree:")
    for line in tree:
        print(f"  {line}")
    print("Current: " + (", ".join(heads) if heads else "none (every branch is superseded, retracted, retired or stale)"))
    print("Timeline (* = decision tree changed here):")
    for item in events:
        mark = "*" if item["changed"] else " "
        detail = f" — {item['detail']}" if item["detail"] else ""
        print(f" {mark} {(item['at'] or 'undated')[:19]}  {item['event']}  {item['ref']}{detail}")
    return 0


# --------------------------------------------- #8 cascading invalidation

def invalidation_plan(vault: Vault, trigger_ref: str, max_depth: int = 3) -> list[dict[str, str]]:
    resolver = vault.resolver
    trigger = resolver.canonical_ref(trigger_ref)
    if trigger is None or not resolver.visible(trigger, strict_principal=True):
        return []
    tmeta = vault.meta(trigger)
    trel = vault.rel(trigger)
    tkey = clean(tmeta.get("brain_state_key"))
    tdate = _created(vault, trigger)
    killed: dict[str, str] = {}
    for raw in ref_list(tmeta.get("brain_supersedes")):
        target = resolver.canonical_ref(raw)
        if target is not None and target != trigger:
            killed[vault.rel(target)] = "explicit supersession"
    if not resolver.effective(trigger):
        killed[trel] = "trigger is retracted or not effective"
    plan: dict[str, dict[str, str]] = {}

    def put(ref: str, outcome: str, reason: str, depth: int) -> None:
        rank = {"REPLACE": 3, "STALE": 2, "UNKNOWN": 1, "KEEP": 0}
        old = plan.get(ref)
        if old is None or rank[outcome] > rank[old["outcome"]]:
            plan[ref] = {"ref": ref, "outcome": outcome, "reason": reason, "depth": str(depth), "trigger": trel}

    for ref, why in killed.items():
        if ref != trel:
            put(ref, "REPLACE", why, 0)
    # Same state key, older, still effective: the later observation implicitly
    # replaces it even without an explicit `supersedes` (STALE Type II).
    for path in vault.semantic_files():
        if path == trigger or not resolver.visible(path, strict_principal=True):
            continue
        meta = vault.meta(path)
        rel = vault.rel(path)
        if tkey and clean(meta.get("brain_state_key")) == tkey and resolver.effective(trigger):
            when = _created(vault, path)
            if when is not None and tdate is not None and when < tdate:
                put(rel, "REPLACE", f"older holder of state {tkey}", 0)
                killed.setdefault(rel, f"implicit: state {tkey}")
            elif when is None or tdate is None:
                put(rel, "UNKNOWN", f"shares state {tkey}; dates unknown", 0)
    # Counterfactual check (StateGraph): before a dependent is marked STALE,
    # ask whether it would still hold without the invalidated premise.  An
    # alternative support path is an effective record that supports it
    # (incoming brain_supports) or a premise it lists in
    # brain_also_supported_by, which is not itself being invalidated.  A
    # declared weak dependence (brain_dependence: weak) is UNKNOWN, not STALE.
    counterfactual = True
    incoming: dict[str, set[str]] = {}
    effective_rel: dict[str, bool] = {}
    deps: dict[str, set[str]] = {}
    for path in vault.semantic_files():
        if not resolver.visible(path, strict_principal=True):
            continue
        rel = vault.rel(path)
        effective_rel[rel] = bool(resolver.effective(path))
        for raw in ref_list(vault.meta(path).get("brain_supports")):
            target = resolver.canonical_ref(raw)
            if target is not None:
                incoming.setdefault(vault.rel(target), set()).add(rel)
        deps[rel] = {vault.rel(t) for field in ("brain_depends_on", "brain_derived_from") for raw in ref_list(vault.meta(path).get(field)) for t in [resolver.canonical_ref(raw)] if t is not None}
    # Records downstream of an invalidated record by pure topology are not
    # independent witnesses, whatever order they are visited in.
    tainted = set(killed)
    grew = True
    while grew:
        grew = False
        for rel, needs in deps.items():
            if rel not in tainted and needs & tainted:
                tainted.add(rel)
                grew = True

    def surviving_paths(rel: str, meta: dict[str, Any], gone: set[str]) -> list[str]:
        also = {vault.rel(t) for raw in ref_list(meta.get("brain_also_supported_by")) for t in [resolver.canonical_ref(raw)] if t is not None}
        out = []
        for ref in sorted(incoming.get(rel, set()) | also):
            row = plan.get(ref)
            if ref in gone or ref in tainted or ref == trel or not effective_rel.get(ref, False):
                continue
            if row is not None and row["outcome"] in {"STALE", "REPLACE"}:
                continue
            out.append(ref)
        return out

    # Propagate along dependency topology.
    frontier = set(killed)
    for depth in range(1, max_depth + 1):
        nxt: set[str] = set()
        for path in vault.semantic_files():
            if path == trigger or not resolver.visible(path, strict_principal=True):
                continue
            meta = vault.meta(path)
            rel = vault.rel(path)
            refs_by_field = {field: {vault.rel(t) for raw in ref_list(meta.get(field)) for t in [resolver.canonical_ref(raw)] if t is not None} for field in ("brain_depends_on", "brain_derived_from", "brain_supports", "brain_conflicts")}
            hit_dep = (refs_by_field["brain_depends_on"] | refs_by_field["brain_derived_from"]) & frontier
            if hit_dep:
                premise = sorted(hit_dep)[0]
                if counterfactual:
                    alive = surviving_paths(rel, meta, set(killed) | frontier)
                    if alive:
                        put(rel, "KEEP", f"counterfactual: still holds without {premise} via {alive[0]}", depth)
                        continue
                    if clean(meta.get("brain_dependence")).lower() == "weak":
                        put(rel, "UNKNOWN", f"weak dependence on invalidated {premise}; uncertain, not stale", depth)
                        continue
                put(rel, "STALE", f"depends on invalidated {premise}", depth)
                nxt.add(rel)
                continue
            if refs_by_field["brain_supports"] & frontier:
                independent = (len(meta.get("sources")) if isinstance(meta.get("sources"), list) else 0) + len(refs_by_field["brain_supports"] - frontier)
                put(rel, "KEEP" if independent >= 1 else "UNKNOWN", "supports an invalidated record" + ("; has its own sources" if independent >= 1 else "; no independent support"), depth)
            elif refs_by_field["brain_conflicts"] & frontier:
                put(rel, "UNKNOWN", "conflicted with an invalidated record", depth)
        frontier = nxt - set(plan) | nxt
        if not nxt:
            break
    return sorted(plan.values(), key=lambda row: (int(row["depth"]), row["outcome"], row["ref"]))


def command_invalidate(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    rows = invalidation_plan(vault, args.trigger, args.max_depth)
    if args.json:
        print(json.dumps({"status": "ok", "derived": True, "trigger": args.trigger, "plan": rows}, separators=(",", ":")))
        return 0
    print("ref\toutcome\tdepth\treason\ttrigger")
    for row in rows:
        print(f"{row['ref']}\t{row['outcome']}\t{row['depth']}\t{row['reason']}\t{row['trigger']}")
    return 0


# ---------------------------------------------------- #1 recency re-rank

def command_recency(args: argparse.Namespace) -> int:
    """Soft access-recency bias: ×1.5 for just-used, decaying to a ×0.7 floor.

    Nothing is filtered; never-used records sit at the floor together so the
    lexical order among them is unchanged.  Output keeps input columns and
    appends a ``recency`` multiplier column.
    """
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    table, _ = ms.usage_table(vault)
    half = max(args.half_life_days, 0.1)
    rows = []
    for line in Path(args.ranked).read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        fields = line.split("\t")
        try:
            score = float(fields[1])
        except (IndexError, ValueError):
            score = 0.0
        last = table.get(fields[0], {}).get("last_used") if fields[0] in table else None
        if last is None:
            mult = args.floor
        else:
            age = max((now - last).total_seconds() / 86400.0, 0.0)
            mult = args.floor + (args.peak - args.floor) * math.pow(0.5, age / half)
        rows.append((score * mult, fields, mult))
    rows.sort(key=lambda row: (-row[0], row[1][0]))
    for score, fields, mult in rows:
        out = list(fields)
        if len(out) > 1:
            out[1] = f"{score:.6f}"
        print("\t".join(out + [f"{mult:.3f}"]))
    return 0


# -------------------------------------------- #2 named-gate abstention

def gate_report(vault: Vault, query: str, now: dt.datetime) -> dict[str, Any]:
    terms = _terms(query)
    counts = {"relevance": 0, "validity": 0, "applicability": 0, "risk": 0}
    examples: dict[str, list[str]] = {key: [] for key in counts}
    matched = eligible = 0
    resolver = vault.resolver
    for path in vault.semantic_files():
        meta = vault.meta(path)
        # 0.10 #9: a record scoped to another principal does not exist for
        # this caller, so its words must not even be matched or counted.
        if (clean(meta.get("brain_sensitivity")) or "internal") == "internal" and not resolver.visible(path, strict_principal=True):
            continue
        hay = (vault.title(path) + " " + vault.body(path) + " " + clean(meta.get("brain_state_key"))).lower()
        if not terms or not any(term in hay for term in terms):
            continue
        matched += 1
        rel = vault.rel(path)
        sensitivity = clean(meta.get("brain_sensitivity")) or "internal"
        gate, reason = "", ""
        if sensitivity != "internal" or clean(meta.get("brain_commitment")) == "quarantine" or "quarantine" in clean(meta.get("brain_review_state")):
            gate, reason = "risk", f"sensitivity {sensitivity}" if sensitivity != "internal" else "quarantined"
        elif not resolver.visible(path, strict_principal=True):
            gate, reason = "applicability", "not visible to this principal"
        elif (vault.root / "okf" / "retractions" / f"{path.stem}.md").is_file():
            gate, reason = "validity", "retracted"
        elif not resolver.effective(path):
            gate, reason = "validity", f"not approved ({clean(meta.get('brain_review_state')) or clean(meta.get('status'))})"
        elif path in vault.superseded():
            gate, reason = "validity", "superseded"
        elif (parse_time(meta.get("brain_valid_to")) or now + dt.timedelta(days=1)) <= now:
            gate, reason = "validity", "validity window ended"
        elif clean(meta.get("brain_loading_temperature")) == "cold":
            gate, reason = "applicability", "cold tier (use --include-cold)"
        elif (parse_time(meta.get("brain_valid_from")) or now) > now:
            gate, reason = "applicability", "not yet valid"
        else:
            eligible += 1
            continue
        counts[gate] += 1
        if len(examples[gate]) < 3:
            # Hidden or risky records are counted, never named.
            examples[gate].append(rel + f" ({reason})" if gate in ("validity",) else reason)
    if matched == 0:
        counts["relevance"] = 1
        examples["relevance"].append("no record shares a content word with the query")
    refused = [gate for gate in ("relevance", "validity", "applicability", "risk") if counts[gate]]
    primary = "none" if eligible else (max(refused, key=lambda g: counts[g]) if refused else "relevance")
    advice = {
        "relevance": "rephrase the query or capture the missing knowledge",
        "validity": "the matching memory is outdated or unapproved; check corrections, lineage or review",
        "applicability": "memory exists but is out of scope (principal, cold tier or validity start)",
        "risk": "matching memory is withheld by sensitivity or quarantine policy",
        "none": "eligible memory exists; widen the limit or check the intent",
    }[primary]
    return {"query_terms": terms, "matched": matched, "eligible": eligible, "gates": counts, "examples": examples, "primary_gate": primary, "advice": advice}


def command_gates(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    report = gate_report(vault, args.query, now_from(args.now))
    if args.json:
        print(json.dumps({"status": "ok", "derived": True, **report}, ensure_ascii=False, separators=(",", ":")))
        return 0
    if args.metadata:
        print(f"abstain_gate={report['primary_gate']}")
        for gate, count in report["gates"].items():
            print(f"abstain_{gate}_count={count}")
        return 0
    print("gate\trefused\texamples")
    for gate in ("relevance", "validity", "applicability", "risk"):
        print(f"{gate}\t{report['gates'][gate]}\t{'; '.join(report['examples'][gate]) or '-'}")
    print(f"primary_gate={report['primary_gate']} eligible={report['eligible']} advice={report['advice']}")
    return 0


# ----------------------------------------- #9 sufficiency-gated recall

def eligible_files(vault: Vault, now: dt.datetime) -> list[Path]:
    return [path for path in vault.semantic_files() if vault.eligible(path, now)]


def bm25_rank(vault: Vault, files: list[Path], query: str) -> list[tuple[str, float]]:
    import contextlib
    import io
    import tempfile
    with tempfile.NamedTemporaryFile("w", delete=False, suffix=".paths") as handle:
        handle.write("\n".join(str(p) for p in files))
        name = handle.name
    buffer = io.StringIO()
    try:
        with contextlib.redirect_stdout(buffer):
            ms.command_bm25(argparse.Namespace(project_dir=str(vault.root), paths_file=name, query=query, hint_path=[]))
    finally:
        os.unlink(name)
    rows = []
    for line in buffer.getvalue().splitlines():
        parts = line.split("\t")
        rows.append((parts[0], float(parts[1])))
    return rows


def sufficiency_loop(vault: Vault, query: str, now: dt.datetime, batch: int, maximum: int, target: float) -> dict[str, Any]:
    terms = _terms(query)
    ranked = bm25_rank(vault, eligible_files(vault, now), query)
    taken: list[str] = []
    covered: set[str] = set()
    steps = []
    stop = "exhausted"
    stored = active_labels(vault)
    for start in range(0, min(len(ranked), maximum), max(batch, 1)):
        chunk = [ref for ref, _ in ranked[start:start + batch]][: maximum - len(taken)]
        before = len(covered)
        for ref in chunk:
            path = vault.resolver.canonical_ref(ref)
            text = (vault.title(path) + " " + vault.body(path)).lower() if path else ""
            covered |= {term for term in terms if term in text}
            taken.append(ref)
        coverage = len(covered) / len(terms) if terms else 1.0
        gain = (len(covered) - before) / len(terms) if terms else 0.0
        contradictions = []
        refs = set(taken)
        for ref in taken:
            path = vault.resolver.canonical_ref(ref)
            meta = vault.meta(path) if path else {}
            for raw in ref_list(meta.get("brain_conflicts")):
                other = vault.resolver.canonical_ref(raw)
                if other is not None and vault.rel(other) in refs:
                    contradictions.append(f"{ref}<>{vault.rel(other)}")
            if any(label in ("outcome:UNKNOWN",) for label in stored.get(ref, {})):
                contradictions.append(f"{ref}:outcome-unknown")
        step = {"fetched": len(taken), "sufficiency": round(coverage, 3), "missing": sorted(set(terms) - covered),
                "contradiction": len(contradictions), "continue_utility": round(gain, 3)}
        steps.append(step)
        if coverage >= target and not contradictions:
            stop = "sufficient"
            break
        if start > 0 and gain == 0.0:
            stop = "no-gain"
            break
        if len(taken) >= maximum:
            stop = "budget"
            break
    if not ranked:
        stop = "empty"
    return {"query_terms": terms, "selected": taken, "stop": stop, "steps": steps, "candidates": len(ranked)}


def command_sufficiency(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    result = sufficiency_loop(vault, args.query, now_from(args.now), args.batch, args.max, args.target)
    if args.json:
        print(json.dumps({"status": "ok", "derived": True, **result}, ensure_ascii=False, separators=(",", ":")))
        return 0
    if args.count_only:
        print(len(result["selected"]))
        return 0
    print("step\tfetched\tsufficiency\tmissing\tcontradiction\tcontinue_utility")
    for index, step in enumerate(result["steps"], 1):
        print(f"{index}\t{step['fetched']}\t{step['sufficiency']}\t{','.join(step['missing']) or '-'}\t{step['contradiction']}\t{step['continue_utility']}")
    print(f"stop={result['stop']} selected={','.join(result['selected']) or 'none'}")
    return 0


# -------------------------------------------- #6 folder summary indexes

def summary_text(vault: Vault, folder: Path) -> str:
    rel_folder = folder.relative_to(vault.root).as_posix()
    lines = [f"# {rel_folder} — derived summary index", "",
             "Derived and rebuildable (`memthena browse build`). Raw files stay authoritative; open them before relying on details.", ""]
    files = sorted(p for p in folder.glob("*.md") if p.is_file() and not p.is_symlink() and p.name != "README.md")
    subdirs = sorted(p for p in folder.iterdir() if p.is_dir() and not p.is_symlink())
    if subdirs:
        lines.append("## Folders")
        for sub in subdirs:
            count = len(list(sub.rglob("*.md")))
            lines.append(f"- `{sub.name}/` — {count} file(s)")
        lines.append("")
    groups: dict[str, list[str]] = {}
    for path in files:
        try:
            meta, body = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        resolved = path.resolve()
        if resolved in vault.resolver.file_set and not vault.resolver.visible(resolved, strict_principal=True):
            continue
        if clean(meta.get("brain_sensitivity") or "internal") != "internal" or ref_list(meta.get("brain_principal")):
            continue  # restricted or principal-scoped records are counted only
        if (vault.root / "okf" / "retractions" / path.name).is_file():
            continue  # retracted: forgetting sticks; the tombstone keeps lineage
        when = record_created(meta)
        key = when.strftime("%Y-%m") if when else "undated"
        title = clean(meta.get("title")) or path.stem
        summary = _one(ms.first_sentence(body, 140), 140)
        state = ""
        if resolved in vault.resolver.file_set:
            state = " (superseded)" if resolved in vault.superseded() else ("" if vault.resolver.effective(resolved) else " (not effective)")
        dropped = len(retracted_sources(vault.root, vault.rel(path)))
        if dropped:
            state += f" ({dropped} source{'s' if dropped != 1 else ''} retracted)"
        groups.setdefault(key, []).append(f"- [{title}]({path.name}){state}: {summary}" if summary else f"- [{title}]({path.name}){state}")
    for key in sorted(groups, reverse=True):
        lines.append(f"## {key}")
        lines.extend(sorted(groups[key]))
        lines.append("")
    hidden = len(files) - sum(len(v) for v in groups.values())
    if hidden:
        lines.append(f"({hidden} restricted, scoped, retracted or unreadable file(s) not summarised.)")
    return "\n".join(lines).rstrip() + "\n"


def summary_folders(vault: Vault) -> list[Path]:
    out = []
    for top in ("okf", "episodes"):
        base = vault.root / top
        if not base.is_dir() or base.is_symlink():
            continue
        out.append(base)
        out.extend(sorted(p for p in base.rglob("*") if p.is_dir() and not p.is_symlink() and "retractions" not in p.parts))
    return out


def command_summaries(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    # Derived summaries live with the index in this user's cache (--index-dir,
    # set by the CLI); the vault is only read.
    target = Path(args.index_dir or vault.root) / "indexes" / "summaries"
    if args.action == "build":
        target.mkdir(parents=True, exist_ok=True)
        written = 0
        names = set()
        for folder in summary_folders(vault):
            name = folder.relative_to(vault.root).as_posix().replace("/", "__") + ".md"
            names.add(name)
            path = target / name
            text = summary_text(vault, folder)
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                tmp = path.with_suffix(".tmp")
                tmp.write_text(text, encoding="utf-8")
                tmp.replace(path)
                written += 1
        for stale in target.glob("*.md"):
            if stale.name not in names:
                stale.unlink()  # derived only
        print(f"summaries=built folders={len(names)} written={written} dir={target}")
        return 0
    folder = vault.root / (args.folder or "okf")
    safe, error = okf.LifecycleResolver._safe_ref(args.folder or "okf")
    if error or not folder.is_dir():
        print(f"unknown folder: {args.folder}", file=sys.stderr)
        return 66
    sys.stdout.write(summary_text(vault, vault.root / safe))
    return 0


# -------------------------------------- #7 progressive state disclosure

def state_rows(vault: Vault, now: dt.datetime) -> list[dict[str, str]]:
    rows = []
    for path in vault.semantic_files():
        meta = vault.meta(path)
        key = clean(meta.get("brain_state_key"))
        if not key or not vault.eligible(path, now):
            continue
        rows.append({"key": key, "ref": vault.rel(path), "summary": _one(ms.lead_sentences(vault.body(path), 120), 120),
                     "hash": hashlib.sha256(path.read_bytes()).hexdigest()[:12]})
    rows.sort(key=lambda row: (row["key"], row["ref"]))
    return rows


def command_state(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    rows = state_rows(vault, now)
    if args.action == "index":
        previous: dict[str, dict[str, str]] = {}
        if args.since:
            for line in Path(args.since).read_text(encoding="utf-8").splitlines()[1:]:
                parts = line.split("\t")
                if len(parts) >= 4:
                    previous[parts[1]] = {"key": parts[0], "hash": parts[3]}
        print("key\tref\tsummary\thash" + ("\tchange" if args.since else ""))
        seen = set()
        for row in rows:
            seen.add(row["ref"])
            change = ""
            if args.since:
                old = previous.get(row["ref"])
                change = "\tadded" if old is None else ("\tupdated" if old["hash"] != row["hash"] else "\tunchanged")
                if change == "\tunchanged" and args.changes_only:
                    continue
            print(f"{row['key']}\t{row['ref']}\t{row['summary']}\t{row['hash']}{change}")
        if args.since:
            for ref, old in sorted(previous.items()):
                if ref not in seen:
                    print(f"{old['key']}\t{ref}\t-\t{old['hash']}\tremoved")
        return 0
    wanted = args.key
    matches = [row for row in rows if row["key"] == wanted or row["ref"] == wanted]
    if not matches:
        print(f"no current state for {wanted}", file=sys.stderr)
        return 66
    for row in matches:
        path = vault.resolver.canonical_ref(row["ref"])
        print(f"## {row['key']} — {vault.title(path)} [{row['ref']}]\n")
        print(vault.body(path).strip() + "\n")
    return 0


# ------------------------------------------------- #10 working memory

def read_working(root: Path) -> list[dict[str, str]]:
    path = root / WORKING
    names = WORKING_HEADER.split("\t")
    rows = []
    if path.is_file() and not path.is_symlink():
        for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines()):
            fields = line.split("\t")
            if number and len(fields) == len(names):
                rows.append(dict(zip(names, fields)))
    return rows


def open_working(root: Path, session: str = "") -> list[dict[str, str]]:
    items: dict[str, dict[str, str]] = {}
    for row in read_working(root):
        if row["action"] == "add":
            items[row["item_id"]] = dict(row, status="open")
        elif row["item_id"] in items:
            items[row["item_id"]]["status"] = row["action"]
    result = [item for item in items.values() if item["status"] == "open" and (not session or item["session"] in ("", "-", session))]
    return sorted(result, key=lambda item: (item["recorded_at"], item["item_id"]))


def command_working(args: argparse.Namespace) -> int:
    root = Path(args.project_dir).resolve()
    now = iso(now_from(args.now))
    if args.action == "list":
        items = open_working(root, args.session) if args.status == "open" else read_working(root)
        if args.json:
            print(json.dumps({"status": "ok", "items": items}, ensure_ascii=False, separators=(",", ":")))
            return 0
        print("item_id\tkind\tsession\tstatus\trecorded_at\ttext")
        for item in items:
            print(f"{item['item_id']}\t{item['kind']}\t{item['session']}\t{item.get('status', item['action'])}\t{item['recorded_at']}\t{item['text']}")
        return 0
    if args.action == "add":
        if args.kind not in ("todo", "binding", "constraint"):
            print("--kind must be todo, binding or constraint", file=sys.stderr)
            return 64
        item_id = "wm_" + _sha(f"{args.text}|{args.kind}|{args.session}|{now}")[:12]
        fields = [now, "add", item_id, args.kind, _one(args.session, 80) or "-", _one(args.text, 300)]
    else:
        ids = {item["item_id"] for item in open_working(root)}
        if args.item not in ids:
            print(f"working item is not open: {args.item}", file=sys.stderr)
            return 65
        item_id = args.item
        fields = [now, args.action, item_id, "-", "-", _one(args.text or args.action, 300)]
    path = root / WORKING
    path.parent.mkdir(parents=True, exist_ok=True)
    new = not path.exists()
    with path.open("a", encoding="utf-8") as stream:
        if new:
            stream.write(WORKING_HEADER + "\n")
        stream.write("\t".join([_sha("|".join(fields))[:16]] + fields) + "\n")
    print(f"working={args.action} item_id={item_id}")
    return 0


# ------------------------------------------- retraction completion
#
# `retract --source REF` retracts one source (receipt) behind a claim.  When
# another independent source still backs the claim, only a receipt tombstone
# is written (okf/retractions/receipts/<id>--src-<sha12>.md; type Retraction,
# brain_retracts_source, brain_source_of, no brain_retracts) and the claim
# stays active.  A full retraction then finishes with `retract-finish`: purge
# retracted content from query logs / pack receipts / feedback text (ids and
# the tombstone stay), drop derived embeddings, and verify every derived store,
# failing closed with the stores that did not update.

RECEIPT_TOMBSTONES = Path("okf") / "retractions" / "receipts"


def _record_lists_source(root: Path, rel: str, source: str) -> bool:
    target = Path(root) / rel
    if not target.is_file():
        return False
    try:
        meta, body = okf.split_frontmatter(target)
    except (OSError, okf.OkfError):
        return False
    if clean(meta.get("brain_source_ref")) == source:
        return True
    if source in [clean(x) for x in ref_list(meta.get("brain_corroborating_sources"))]:
        return True
    for entry in okf._as_list(meta.get("sources")):
        if isinstance(entry, dict) and clean(entry.get("resource")) == source:
            return True
        if isinstance(entry, str) and clean(entry) == source:
            return True
    return False


def retracted_sources(root: Path, rel: str) -> set[str]:
    """Source keys already retracted (receipt tombstones) for record REL.

    A receipt without its completion marker is an unfinished strip. If the
    record still lists that source, the strip did not finish, so the source
    still backs the claim and the same retraction can be retried."""
    folder = Path(root) / RECEIPT_TOMBSTONES
    out: set[str] = set()
    if not folder.is_dir():
        return out
    for path in sorted(folder.glob("*.md")):
        try:
            meta, _ = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        source = clean(meta.get("brain_retracts_source"))
        if clean(meta.get("brain_source_of")) == rel and source:
            done = path.with_name(path.name + ".done")
            if not done.is_file() and _record_lists_source(Path(root), rel, source):
                continue
            out.add(source)
    return out


def receipt_record_hashes(root: Path, rel: str) -> set[str]:
    """Record hashes saved on source-retraction receipts before a partial strip."""
    folder = Path(root) / RECEIPT_TOMBSTONES
    out: set[str] = set()
    if not folder.is_dir():
        return out
    for path in sorted(folder.glob("*.md")):
        if path.is_symlink():
            continue
        try:
            meta, _ = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        if clean(meta.get("brain_source_of")) != rel:
            continue
        digest = clean(meta.get("brain_record_hash_before")).lower()
        if len(digest) == 64 and all(c in "0123456789abcdef" for c in digest):
            out.add(digest)
    return out


def _record_embedded_sources(meta: dict[str, Any]) -> list[str]:
    """Return distinct embedded independent source keys on a merged record:
    brain_corroborating_sources and multi-source OKF sources[].resource entries.
    A single sources[] entry on a record that already carries brain_source_ref
    is the OKF citation label for that same source, not a second independent
    source."""
    keys: list[str] = []
    seen: set[str] = set()
    for item in ref_list(meta.get("brain_corroborating_sources")):
        k = clean(item)
        if k and k not in seen:
            seen.add(k)
            keys.append(k)
    okf_resources: list[str] = []
    for entry in okf._as_list(meta.get("sources")):
        if isinstance(entry, dict):
            res = clean(entry.get("resource"))
            # "review record <id>" is the promotion's pointer back to its own
            # review item, not an independent source (as merge_source_keys).
            if res.startswith("review record "):
                continue
            if res and res not in okf_resources:
                okf_resources.append(res)
    if len(okf_resources) >= 2:
        for res in okf_resources:
            if res not in seen:
                seen.add(res)
                keys.append(res)
    return keys


def source_carriers(vault: Vault, target: Path) -> dict[str, list[str]]:
    """Source key -> records carrying it (the target itself, embedded merged
    sources on target, current human verification, and supporting records)."""
    # Callers may pass an unresolved path (/var -> /private/var on macOS);
    # canonical_ref returns resolved paths, so compare in resolved form.
    target = okf.resolve_path(target)
    trel = vault.rel(target)
    tmeta = vault.meta(target)
    out: dict[str, list[str]] = {_source_key(tmeta, trel): [trel]}
    for emb in _record_embedded_sources(tmeta):
        out.setdefault(emb, []).append(trel)
    # Only a human review still current after the last edit counts.
    if okf.human_review_state(tmeta) == "current":
        out.setdefault("human-verification", []).append(trel)
    superseded = vault.superseded()
    for path in vault.semantic_files():
        if path == target or path in superseded or not vault.resolver.effective(path):
            continue
        if not _supporting_visible(vault, path):
            continue
        meta = vault.meta(path)
        if any(vault.resolver.canonical_ref(item) == target for item in ref_list(meta.get("brain_supports"))):
            out.setdefault(_source_key(meta, vault.rel(path)), []).append(vault.rel(path))
    return out


def command_retract_source_plan(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    target = vault.root / args.ref
    if not target.is_file():
        print(f"memthena: canonical item missing: {args.ref}", file=sys.stderr)
        return 66
    # Direct callers get the same scope check the CLI applies before this plan.
    if not _supporting_visible(vault, target):
        print(f"memthena: canonical item missing in this scope: {args.ref}", file=sys.stderr)
        return 66
    carriers = source_carriers(vault, target)
    done = retracted_sources(vault.root, args.ref)
    live = {key: refs for key, refs in carriers.items() if key not in done}
    wanted = clean(args.source)
    key = ""
    if wanted in live:
        key = wanted
    else:  # a supporting record path also names its source
        for candidate, refs in live.items():
            if wanted in refs and wanted != args.ref:
                key = candidate
                break
    if not key:
        print(f"backing=0 key= remaining={len(live)} sources={','.join(sorted(live)) or 'none'}")
        return 0
    remaining = sorted(k for k in live if k != key)
    print(f"backing=1 key={key} remaining={len(remaining)} sources={','.join(remaining) or 'none'} carriers={','.join(live[key])}")
    return 0


def _strip_ref_error(root: Path, ref: str) -> str:
    """Why REF may not be rewritten by retract-source-strip, or "" when it is a
    regular file (or missing) inside the resolved project root."""
    raw = str(ref or "")
    if not raw.strip():
        return "empty ref"
    if raw.startswith(("/", "\\")) or os.path.isabs(raw) or PurePath(raw).drive:
        return "absolute ref"
    if ".." in raw.replace("\\", "/").split("/"):
        return "ref contains a .. path component"
    root_res = root.resolve()
    target = root / raw
    if target.is_symlink():
        return "ref is a symlink"
    resolved = Path(os.path.realpath(target))
    if root_res not in resolved.parents:
        return "ref resolves outside the project"
    # A symlinked parent directory that stays inside the project is still a
    # link we refuse to rewrite through.
    current = root
    for part in PurePath(raw).parts:
        current = current / part
        if current.is_symlink():
            return "ref passes through a symlink"
    return ""


def _ref_token_present(text: str, ref: str) -> bool:
    """True when REF occurs in TEXT as a whole reference token: not embedded in
    a longer path or name (sources/b.md does not match sources/b.md.backup,
    old-sources/b.md or sources/b.markdown)."""
    if not ref:
        return False
    pattern = r"(?<![A-Za-z0-9_./~%-])" + re.escape(ref) + r"(?![A-Za-z0-9_/~%-]|\.[A-Za-z0-9_])"
    return re.search(pattern, text) is not None


def _derived_markdown_files(folder: Path) -> list[Path]:
    """Regular *.md files under FOLDER.  Never descends into symlinked
    directories and never returns symlink files."""
    out: list[Path] = []
    if folder.is_symlink() or not folder.is_dir():
        return out
    for dirpath, dirnames, filenames in os.walk(folder, followlinks=False):
        dirnames[:] = sorted(d for d in dirnames if not os.path.islink(os.path.join(dirpath, d)))
        for name in sorted(filenames):
            if not name.endswith(".md"):
                continue
            path = Path(dirpath) / name
            if path.is_symlink() or not path.is_file():
                continue
            out.append(path)
    return out


def _normalize_preamble_line(line: str) -> str:
    """LINE without leading or trailing whitespace and without leading or
    trailing Unicode format characters (category "Cf": UTF-8 BOMs U+FEFF,
    zero-width characters, U+200E, U+180E, U+00AD, U+2061, ...), removed
    repeatedly until stable.  Whitespace before a BOM used to hide the BOM
    (only a BOM at the very start of the line was stripped), and a line of
    only zero-width characters was taken as content, so a scoped file could
    look unfenced and lose its brain_principal.  Only five invisible
    characters used to be stripped, so other Cf characters before "---" hid
    the fence the same way.  A line made only of these characters becomes
    empty, i.e. blank."""
    while True:
        stripped = line.strip()
        start, end = 0, len(stripped)
        while start < end and unicodedata.category(stripped[start]) == "Cf":
            start += 1
        while end > start and unicodedata.category(stripped[end - 1]) == "Cf":
            end -= 1
        stripped = stripped[start:end].strip()
        if stripped == line:
            return stripped
        line = stripped


def _frontmatter_preamble_end(text: str) -> int | None:
    """Index of the line that opens the YAML frontmatter fence, skipping the
    YAML document preamble: any number of UTF-8 BOMs and zero-width format
    characters, mixed with whitespace, on any preamble line, blank lines,
    '#' comment lines, '%' directive lines (%YAML, %TAG) and '...'
    document-end lines, optionally followed by whitespace and a '#'
    comment.  None when TEXT has no fenced frontmatter."""
    for index, line in enumerate(text.splitlines()):
        stripped = _normalize_preamble_line(line)
        if (not stripped or stripped.startswith("#") or stripped.startswith("%")
                or re.match(r"^\.\.\.(?:\s|#|$)", stripped)):
            continue
        return index if stripped.startswith("---") else None
    return None


def _opens_frontmatter_fence(text: str) -> bool:
    """True when TEXT opens a YAML frontmatter fence, possibly after a YAML
    document preamble (see _frontmatter_preamble_end).  Used to tell a fenced
    file whose frontmatter does not parse (fail closed for a scoped caller)
    from a truly unfenced hand-written derived file."""
    return _frontmatter_preamble_end(text) is not None


def _strip_frontmatter_preamble(text: str) -> str:
    """TEXT from its opening frontmatter fence, without any YAML document
    preamble and without whitespace, BOMs or zero-width characters around
    the fence on the fence line; TEXT unchanged when it has no fenced
    frontmatter or no preamble."""
    index = _frontmatter_preamble_end(text)
    if index is None:
        return text
    lines = text.splitlines(keepends=True)
    raw_fence = lines[index]
    body_part = raw_fence.rstrip("\r\n")
    ending = raw_fence[len(body_part):]
    fence = _normalize_preamble_line(body_part) + ending
    if index == 0 and fence == lines[0]:
        return text
    return fence + "".join(lines[index + 1:])


# A top-level YAML block-mapping key line: a plain key, or a quoted key,
# followed by ':' and a space or the end of the line.
_UNFENCED_KEY_LINE = re.compile(r"""^(?:[^\s#\-?:,\[\]{}'"!&*|>%@`][^:]*|"[^"\n]*"|'[^'\n]*')\s*:(?:\s|$)""")
# Top-level lines that continue a YAML node: block sequence items, explicit
# keys/values, flow collections.
_UNFENCED_CONT_LINE = re.compile(r"^(?:-(?:\s|$)|[?:](?:\s|$)|[\{\[]|\*[^\s:]+\s*:)")


def _unfenced_preamble(norm: str) -> bool:
    return (not norm or norm.startswith("#") or norm.startswith("%")
            or bool(re.match(r"^\.\.\.(?:\s|#|$)", norm)))


def _unfenced_yaml_line(raw: str) -> str:
    """RAW header line prepared for the YAML loader: Cf characters removed
    from its edges and from its leading whitespace (a BOM or zero-width
    character on a key line used to be stripped by the line readers).  When
    that leading run held a Cf character its whitespace was preamble noise
    and is dropped too; otherwise real indentation is kept."""
    line = raw.rstrip("\r\n")
    i, saw_cf = 0, False
    while i < len(line) and (line[i].isspace() or unicodedata.category(line[i]) == "Cf"):
        if unicodedata.category(line[i]) == "Cf":
            saw_cf = True
        i += 1
    prefix, body = line[:i], line[i:]
    while body and (unicodedata.category(body[-1]) == "Cf"):
        body = body[:-1]
    indent = "" if saw_cf else "".join(c for c in prefix if c in " \t")
    return indent + body.rstrip()


def _unfenced_header_block(text: str, stop_at_blank: bool) -> tuple[list[str], bool, bool]:
    """(lines, complete, started) of the leading unfenced header block of TEXT.

    Skips the YAML document preamble before the first header line (blank
    lines, '#' comments, '%' directives, '...' lines, whitespace and Cf
    characters).  '#' comment lines inside the block are kept (YAML ignores
    them); '%' directive and '...' lines inside the block are dropped, as
    the older line readers skipped them.  With STOP_AT_BLANK the block ends
    at the first blank line after it started (the _derived_meta boundary);
    otherwise blank lines inside the block are kept, as the older visibility
    reader read past them.  The block ends at the first line that cannot
    belong to a YAML block mapping: an unindented line that is neither a key
    line nor a continuation line (body text such as "backed by ...").
    COMPLETE is false when such a line, or a '---' line, ended the block
    while later non-blank lines exist that were not examined."""
    block: list[str] = []
    started = False
    lines = text.splitlines()
    for idx, raw in enumerate(lines):
        norm = _normalize_preamble_line(raw)
        if not started:
            if _unfenced_preamble(norm):
                continue
            started = True
        elif not norm:
            if stop_at_blank:
                return block, True, started
            block.append("")
            continue
        elif norm.startswith("%") or re.match(r"^\.\.\.(?:\s|#|$)", norm):
            continue
        if norm.startswith("#"):
            block.append("#" + norm[1:])
            continue
        line = _unfenced_yaml_line(raw)
        if not line[:1] in (" ", "\t") and not (_UNFENCED_KEY_LINE.match(line) or _UNFENCED_CONT_LINE.match(line)):
            rest = [r for r in lines[idx + 1:] if _normalize_preamble_line(r)]
            return block, not rest, started
        block.append(line)
    while block and not block[-1]:
        block.pop()
    return block, True, started


def _yaml_mapping_or_none(lines: list[str]) -> Optional[dict[str, Any]]:
    if not any(line.strip() for line in lines):
        return None
    try:
        loaded = okf.yaml.load("\n".join(lines) + "\n", Loader=okf.UniqueKeyLoader)
    except Exception:
        return None
    if not isinstance(loaded, dict) or not all(isinstance(k, str) for k in loaded):
        return None
    return loaded


def _unfenced_header(text: str) -> tuple[Optional[dict[str, Any]], bool]:
    meta, ambiguous = _unfenced_header_parsed(text)
    if ambiguous and meta is None:
        return meta, ambiguous
    return _alias_key_header(text, meta, ambiguous)


def _unfenced_header_parsed(text: str) -> tuple[Optional[dict[str, Any]], bool]:
    """(metadata, ambiguous) of an unfenced derived file's leading header.

    The older line readers only accepted ^[A-Za-z_][A-Za-z0-9_]*\\s*: keys
    with single-line values, so a hyphenated or quoted key, a block list
    ("brain_principal:" / "  - bob") or a multi-line earlier value ended the
    header and dropped brain_principal: the file looked unscoped.  The block
    is parsed with the OKF YAML loader instead.  AMBIGUOUS is true when the
    block did not parse as a YAML mapping, when it ended early with lines
    left, or when a disclosure key is empty (null) but indented or sequence
    lines follow the block, so its real value was not captured."""
    block, complete, started = _unfenced_header_block(text, stop_at_blank=False)
    if not started or not any(line.strip() for line in block):
        # A leading line that is not a header key ends the block before it
        # starts collecting: header keys further down were never read.
        return {}, _tail_disclosure_hint(text, {})
    meta = _yaml_mapping_or_none(block)
    if meta is None:
        return None, True
    if _header_key_has_format_char(text):
        return meta, True
    if _tail_disclosure_hint(text, meta):
        # The unparsed tail still holds a disclosure key (in any YAML
        # spelling), a fence around one, or the list value of a null
        # disclosure key.  This also runs when the block looks complete
        # because the non-key line that ended it is the last line: that
        # line can itself be an anchored or tagged disclosure key
        # ('&k brain_principal: bob'), which the block never collected
        # (Belle 20261223-0024).  An empty tail makes the hint false.
        return meta, True
    if _null_disclosure_with_sequence(block, meta):
        return meta, True
    return meta, False


# An alias used as a mapping key: '*k : bob', '*k: bob', '? *k', '- *k : bob',
# or '*k :' inside a flow mapping.
_ALIAS_KEY_USE = re.compile(
    r"(?:^|[\s\[{,?-])\*[^\s\[\]{},:]+\s*:"
    r"|^\s*(?:-\s+)?\?\s+(?:[!&]\S*\s+)*\*[^\s\[\]{},]+\s*$")


# A YAML alias in any position (key or value, e.g. a merge value '<<: *m'),
# or a merge key '<<' used as a key.  PyYAML only allows [A-Za-z0-9_-] in
# alias names, so the name must end at whitespace, a flow indicator, ':' or
# '#'; this keeps Markdown such as '*emphasis*' or a bullet '* item' from
# counting as an alias (Alexis 20261223-0037 #1, #2).
_ALIAS_OR_MERGE_USE = re.compile(
    r"(?:^|[\s\[{,?-])\*[A-Za-z0-9_-]+(?=$|[\s\[\]{},:#])"
    r"|(?:^|[\s\[{,?-])(?:<<|\"<<\"|'<<')\s*:")


# A block scalar header line: '>' with optional indentation/chomping
# indicators and an optional comment.  '> quoted text' is a Markdown
# blockquote (Alexis 20261223-0043 #1b).
_BLOCK_SCALAR_HEADER_LINE = re.compile(r"^[|>](?:[1-9][+-]?|[+-][1-9]?)?(?:\s+#.*|\s*)$")

# Genuine YAML triggers that make a rebuilt document which does not load
# fail closed: an explicit '?' key whose value is an alias (same line, with
# or without a tag, anchor or trailing comment), and a merge key '<<'.
# A bare alias elsewhere ('*note') may be Markdown and does not.
_GENUINE_ALIAS_KEY_OR_MERGE = re.compile(
    r"(?:^|\s|[\[{,])(?:-\s+)?\?\s+(?:[!&]\S*\s+)*\*[A-Za-z0-9_-]+(?=$|[\s\[\]{},:#])"
    r"|(?:^|\s|[\[{,])(?:-\s+)?\?\s+(?:[!&]\S*\s+)*<<(?=$|\s|#|:)"
    # A merge tag (!!merge or !<tag:yaml.org,2002:merge>) makes the key a
    # merge whatever its spelling, including quoted "<<" (Alexis 20261223-0053).
    # Untagged quoted "<<" is not a merge and is left alone.
    r"|^\s*(?:-\s+)?\?(?:\s+[!&]\S+)*\s+(?:!!merge|!<tag:yaml\.org,2002:merge>)(?=$|\s|#)"
    r"|(?:^|[\s\[{,?-])(?:!!merge|!<tag:yaml\.org,2002:merge>)(?=$|[\s:])"
    r"|(?:^|[\s\[{,?-])(?:<<|\"<<\"|'<<')\s*:")
_EXPLICIT_KEY_ONLY_LINE = re.compile(
    r"(?:^|\s|[\[{,])(?:-\s+)?\?(?:\s+[!&]\S*)*\s*(?:#.*)?$")
_ALIAS_NODE_LINE = re.compile(r"^\s*(?:[!&]\S*\s+)*\*[A-Za-z0-9_-]+(?=$|[\s\[\]{},:#])")
# A merge key '<<' (optionally tagged or anchored) alone on the line after a
# bare '?', i.e. an explicit-key merge whose ':' is on a later line
# (Alexis 20261223-0048 #1).
_MERGE_NODE_LINE = re.compile(
    r"^\s*(?:[!&]\S*\s+)*<<\s*(?:#.*)?$"
    r"|^\s*(?:[!&]\S*\s+)*(?:!!merge|!<tag:yaml\.org,2002:merge>)(?:\s.*)?$")
# A line that is only YAML node properties (tags and/or anchors, optional
# comment).  An explicit '?' key may put these on their own lines before the
# key node, so explicit_pending must survive them (Belle 20261223-0055).
_NODE_PROPERTY_ONLY_LINE = re.compile(
    r"^\s*(?:(?:!<(?:[^>\n]*)>|![^\s]*|&[^\s]+)\s*)+(?:#.*)?$")




def _nonspecific_tag_inner_is_bang(inner: str) -> bool:
    return urllib.parse.unquote(inner) == "!"


def _canonical_nonspecific_merge_tags(line: str) -> str:
    """Rewrite a non-specific '!' tag that sits before a '<<' key to '!!merge'.

    PyYAML leaves tag '!' unresolved and then resolves it by value, even on a
    quoted scalar, so '! "<<"', "! '<<'", '! <<', '!<!> "<<"' and
    '!<%21> "<<"' are merge keys (Belle 20261223-0068).  Detection only."""
    def repl_verbatim(match: re.Match[str]) -> str:
        if _nonspecific_tag_inner_is_bang(match.group(2)):
            return match.group(1) + "!!merge" + match.group(3)
        return match.group(0)

    line = re.sub(
        r"(^|[\s\[{,?-])!<([^>\n]*)>(\s*(?:&[^\s]+\s+)*)(?=(?:\"<<\"|'<<'|<<)(?=$|[\s:#]))",
        repl_verbatim,
        line,
    )

    def repl_bang(match: re.Match[str]) -> str:
        return match.group(1) + "!!merge" + match.group(2)

    # A bare '!' (not '!!' and not '!<') followed by whitespace, then a '<<' key.
    return re.sub(
        r"(^|[\s\[{,?-])!(?!!|<)(\s+(?:&[^\s]+\s+)*)(?=(?:\"<<\"|'<<'|<<)(?=$|[\s:#]))",
        repl_bang,
        line,
    )


def _canonical_verbatim_merge_tags(line: str) -> str:
    """Rewrite percent-encoded merge tags to '!!merge' for detection only.
    PyYAML percent-decodes verbatim '!<...>' and secondary '!!' tags before
    resolving them, so '!<tag:yaml.org,2002:%6derge>' and '!!%6derge' are
    both the merge tag (Alexis 20261223-0058, 20261223-0067).
    The rebuilt document itself is left unchanged."""
    line = _canonical_nonspecific_merge_tags(line)
    if "%" not in line:
        return line

    def repl_verbatim(match: re.Match[str]) -> str:
        inner = match.group(1)
        if urllib.parse.unquote(inner) == "tag:yaml.org,2002:merge":
            return "!!merge"
        return match.group(0)

    def repl_secondary(match: re.Match[str]) -> str:
        if urllib.parse.unquote(match.group(2)) == "merge":
            return match.group(1) + "!!merge"
        return match.group(0)

    if "!<" in line:
        line = re.sub(r"!<([^>\n]*)>", repl_verbatim, line)
    return re.sub(r"(^|[\s\[{,?-])!!([^\s\[\]{},:#]+)", repl_secondary, line)



_QUOTED_OR_PLAIN_MERGE_NODE_LINE = re.compile(
    r"^\s*(?:[!&]\S*\s+)*(?:<<|\"<<\"|'<<')\s*(?:#.*)?$")
_NONSPEC_TAG_ONLY_LINE = re.compile(
    r"^\s*(?:&[^\s]+\s+)*(?:!(?!!|<)|!<(?:[^>\n]*)>)(?:\s+&[^\s]+)*(?:\s+#.*)?\s*$")


def _line_ends_with_nonspecific_tag(line: str) -> bool:
    """True when LINE is only a non-specific '!' tag (optionally anchored),
    or an explicit '?' whose last node property is that tag."""
    stripped = line.strip()
    if not stripped or stripped.startswith('#'):
        return False
    if _NONSPEC_TAG_ONLY_LINE.match(line):
        inner = re.search(r'!<([^>\n]*)>', stripped)
        if inner and urllib.parse.unquote(inner.group(1)) != '!':
            return False
        return True
    # '? !' or '? !<!>' possibly with anchors, nothing after the tag.
    m = re.match(
        r"^\s*(?:-\s+)?\?(?:\s+(?:&[^\s]+|!<(?:[^>\n]*)>|!(?!!|<)[^\s]*))*\s*(?:#.*)?$",
        line,
    )
    if not m:
        return False
    tail = re.sub(r"\s+#.*$", "", stripped)
    if re.search(r"(?:^|\s)!<([^>\n]*)>$", tail):
        inner = re.search(r'!<([^>\n]*)>$', tail)
        return bool(inner and urllib.parse.unquote(inner.group(1)) == '!')
    return bool(re.search(r"(?:^|\s)!(?!!|<)$", tail))


def _alias_key_lines(text: str) -> tuple[list[str], bool, bool]:
    """(lines, alias_key, legacy_key) of TEXT rebuilt as one YAML document: document
    markers dropped, prose lines turned into comments, everything else kept
    so anchors and aliases stay together.  ALIAS_KEY is true when a kept
    line uses an alias as a mapping key, or contains any YAML alias or a
    merge key, so anchors in the header and aliases or merges in the tail
    are loaded together (Alexis 20261223-0037 #1, #2)."""
    out: list[str] = []
    alias_key = False
    legacy_key = False
    explicit_pending = False
    nonspec_pending = False
    for raw in text.splitlines():
        if _is_fence_line(raw):
            continue
        norm = _normalize_preamble_line(raw)
        if norm.startswith("%") or re.match(r"^\.\.\.(?:\s|#|$)", norm):
            continue
        line = _strip_inline_doc_marker(_unfenced_yaml_line(raw))
        stripped = line.lstrip()
        keep = (not stripped or stripped.startswith("#") or line[:1] in (" ", "\t")
                or bool(_UNFENCED_KEY_LINE.match(line)) or bool(_UNFENCED_CONT_LINE.match(line))
                or stripped[:1] in ("{", "[", "?", "-", "!", "&", "*", '"', "'", ":")
                or bool(_BLOCK_SCALAR_HEADER_LINE.match(stripped))
                or stripped.startswith("<<"))
        if not keep:
            out.append("# " + stripped)
            continue
        cleaned_line = _canonical_verbatim_merge_tags(_strip_ignorable_key_chars(line))
        if _ALIAS_KEY_USE.search(cleaned_line):
            alias_key = legacy_key = True
        elif _ALIAS_OR_MERGE_USE.search(cleaned_line):
            alias_key = True
        if _GENUINE_ALIAS_KEY_OR_MERGE.search(cleaned_line):
            legacy_key = True
        elif explicit_pending and (_ALIAS_NODE_LINE.match(cleaned_line)
                                   or _MERGE_NODE_LINE.match(cleaned_line)):
            # '?' on one line and its alias key on the next (Alexis 20261223-0043 #1),
            # or its merge key '<<' on the next (Alexis 20261223-0048 #1).
            legacy_key = True
        elif nonspec_pending and _QUOTED_OR_PLAIN_MERGE_NODE_LINE.match(cleaned_line):
            # '?' then a non-specific '!' tag, then a quoted or plain '<<'
            # on a later line: PyYAML resolves that key as a merge
            # (Belle 20261223-0068).
            legacy_key = True
        if cleaned_line.strip() and not cleaned_line.lstrip().startswith("#"):
            if explicit_pending and _NODE_PROPERTY_ONLY_LINE.match(cleaned_line):
                # '?' then a tag or anchor on its own line, key node later
                # (Belle 20261223-0055 #1, #2).
                if _line_ends_with_nonspecific_tag(cleaned_line):
                    nonspec_pending = True
                elif not re.match(r"^\s*(?:&[^\s]+\s*)+(?:#.*)?$", cleaned_line):
                    # A specific tag such as '!!str' forces a string key.
                    nonspec_pending = False
            else:
                was_pending = explicit_pending
                explicit_pending = bool(_EXPLICIT_KEY_ONLY_LINE.search(cleaned_line))
                if _line_ends_with_nonspecific_tag(cleaned_line) and (was_pending or explicit_pending or cleaned_line.lstrip().startswith('?')):
                    nonspec_pending = True
                elif not (explicit_pending and _NODE_PROPERTY_ONLY_LINE.match(cleaned_line)):
                    nonspec_pending = False
        out.append(line)
    return out, alias_key, legacy_key


class _MergeUniqueKeyLoader(okf.UniqueKeyLoader):
    """okf.UniqueKeyLoader with YAML merge keys ('<<') resolved as PyYAML's
    SafeLoader does.  UniqueKeyLoader replaces the mapping constructor and so
    lost merge support ('could not determine a constructor for the tag
    tag:yaml.org,2002:merge').  Duplicate explicit keys are still rejected;
    a key brought in by a merge yields to an explicit key, as in SafeLoader."""


def _construct_mapping_with_merge(loader: Any, node: Any, deep: bool = False) -> dict[Any, Any]:
    if isinstance(node, okf.yaml.nodes.MappingNode):
        explicit: set[Any] = set()
        for key_node, _ in node.value:
            if key_node.tag == "tag:yaml.org,2002:merge":
                continue
            key = loader.construct_object(key_node, deep=deep)
            try:
                duplicate = key in explicit
            except TypeError as exc:
                raise okf.yaml.constructor.ConstructorError(
                    "while constructing a mapping", node.start_mark,
                    "found an unhashable key", key_node.start_mark) from exc
            if duplicate:
                raise okf.yaml.constructor.ConstructorError(
                    "while constructing a mapping", node.start_mark,
                    f"found duplicate key {key!r}", key_node.start_mark)
            explicit.add(key)
        loader.flatten_mapping(node)
    return okf.yaml.constructor.SafeConstructor.construct_mapping(loader, node, deep=deep)


_MergeUniqueKeyLoader.add_constructor(
    okf.yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _construct_mapping_with_merge)



# --- PyYAML parser-event oracle for merge and alias keys.
#
# The regex detectors in _alias_key_lines missed one YAML spelling of a merge
# key per review round (escaped "\x3c\x3c", block scalars, anchors after a
# non-specific '!', split flow '? !').  This oracle asks PyYAML instead.
#
# PyYAML's composer resolves a scalar's tag from the parser event: an event
# whose tag is None or the non-specific '!' is resolved by value when the
# event's implicit flag allows it, which is how '! "<<"', '!<!> "\x3c\x3c"',
# '? ! |- <<' and every other spelling become tag:yaml.org,2002:merge.  The
# oracle reads the parser events directly and applies the same rule, so it
# also sees the events emitted before an error, and it does not depend on
# anchor/alias bookkeeping (duplicate anchors, undefined aliases), which are
# composer errors rather than structure.
#
# Rebuilt documents often contain breaker prose ('!bang prose', '{bad') that
# stops the parser.  The events before the error are inspected, then the
# offending lines (context mark, problem mark, and the line where the last
# parsed node began) are neutralised, by commenting or, for indented lines,
# blanking, and parsing is retried breadth-first.  A merge key counts when it
# is seen in a variant that neutralised no more lines than the fewest
# neutralisations that made some variant parse completely: neutralising more
# can turn block-scalar content into a plain '<<' key, which would be a false
# positive.  Every undecidable outcome (parse budget exhausted, recursion
# limit, no candidate line, no complete parse, any unexpected exception)
# returns True, so the caller fails closed.
_YAML_MERGE_TAG = "tag:yaml.org,2002:merge"


class _OracleBudget(Exception):
    pass


def _oracle_scan(lines: list[str], st: dict[str, int]) -> tuple[list[Any], Optional[BaseException], bool, Any]:
    """Parse LINES into PyYAML parser events, keeping those emitted before an
    error.  Returns (events, error or None, complete, loader)."""
    Y = okf.yaml
    st["parses"] += 1
    loader = okf.UniqueKeyLoader("\n".join(lines) + "\n")
    events: list[Any] = []
    try:
        while loader.check_event():
            events.append(loader.get_event())
            if len(events) > st["max_events"]:
                raise _OracleBudget()
        return events, None, True, loader
    except Y.YAMLError as exc:
        return events, exc, False, loader
    except RecursionError as exc:
        return events, exc, False, loader


def _oracle_key_flags(events: list[Any], loader: Any) -> tuple[bool, bool]:
    """(merge key seen, alias or complex key seen) among the mapping keys in
    the event prefix EVENTS, using the composer's tag resolution rule."""
    Y = okf.yaml
    E = Y.events
    stack: list[list[Any]] = []  # ['doc'] | ['seq'] | ['map', expecting_key]
    merge = False
    alias_complex = False
    scalar_node = Y.nodes.ScalarNode

    def node_done() -> None:
        if stack and stack[-1][0] == "map":
            stack[-1][1] = not stack[-1][1]

    def begin_node(alias: bool = False, scalar: Any = None, complex_start: bool = False) -> None:
        nonlocal merge, alias_complex
        if not (stack and stack[-1][0] == "map" and stack[-1][1]):
            return
        if alias or complex_start:
            alias_complex = True
        elif scalar is not None:
            tag = scalar.tag
            if tag is None or tag == "!":
                tag = loader.resolve(scalar_node, scalar.value, scalar.implicit)
            if tag == _YAML_MERGE_TAG:
                merge = True

    for ev in events:
        kind = type(ev)
        if kind is E.DocumentStartEvent:
            stack = [["doc"]]
        elif kind is E.StreamEndEvent:
            break
        elif kind is E.AliasEvent:
            begin_node(alias=True)
            node_done()
        elif kind is E.ScalarEvent:
            begin_node(scalar=ev)
            node_done()
        elif kind is E.SequenceStartEvent:
            begin_node(complex_start=True)
            stack.append(["seq"])
        elif kind is E.MappingStartEvent:
            begin_node(complex_start=True)
            stack.append(["map", True])
        elif kind is E.SequenceEndEvent or kind is E.MappingEndEvent:
            if stack:
                stack.pop()
            node_done()
    return merge, alias_complex


def _oracle_usable(work: list[str], ln: int) -> bool:
    return 0 <= ln < len(work) and bool(work[ln].strip()) and not work[ln].lstrip().startswith("#")


def _oracle_candidates(work: list[str], exc: BaseException, events: list[Any]) -> list[int]:
    """Lines to neutralise after a parse error: the context and problem
    lines, and the line where the last parsed node began (which opens an
    unterminated quote or flow collection)."""
    marks: list[int] = []
    for mark in (getattr(exc, "context_mark", None), getattr(exc, "problem_mark", None)):
        if mark is not None and mark.line not in marks:
            marks.append(mark.line)
    for ev in reversed(events):
        ln = ev.start_mark.line
        if _oracle_usable(work, ln):
            if ln not in marks:
                marks.append(ln)
            break
    out = [ln for ln in marks if _oracle_usable(work, ln)]
    if out:
        return out
    # Nothing usable at the marks (error at end of stream): walk back from
    # the problem to the nearest usable lines.
    for mark_line in marks:
        j = min(mark_line, len(work)) - 1
        steps = 0
        while j >= 0 and steps < 2:
            if _oracle_usable(work, j) and j not in out:
                out.append(j)
                steps += 1
            j -= 1
    return out


def _compose_events_have_merge_or_alias_key(lines: list[str]) -> bool:
    """True when the rebuilt LINES have a mapping key that PyYAML resolves as
    a merge key, an alias key or a complex key, or when that cannot be
    decided (fail closed)."""
    try:
        if any("\t" in ln for ln in lines):
            # PyYAML rejects a tab used as separation or indentation, so such
            # a tab makes the document invalid without changing the intended
            # structure.  Judge the tab-normalised text as well (detection
            # only), so a merge key written with tabs is still recognised.
            if _oracle_search([ln.replace("\t", " ") for ln in lines]):
                return True
        return _oracle_search(lines)
    except Exception:
        return True


def _oracle_search(lines: list[str], max_parses: int = 3000, max_neutral: int = 150,
                   max_events: int = 400000) -> bool:
    st = {"parses": 0, "max_events": max_events}
    queue: deque[tuple[list[str], int]] = deque([(list(lines), 0)])
    seen: set[tuple[str, ...]] = set()
    alias_complex_at: Optional[int] = None
    min_clean: Optional[int] = None
    while queue:
        if st["parses"] >= max_parses:
            return True
        work, neutral = queue.popleft()
        if min_clean is not None and neutral > min_clean:
            # Breadth-first: a variant that parsed completely with fewer
            # neutralisations exists, and nothing deeper can change the
            # decision, so stop instead of exploring the remaining variants.
            break
        key = tuple(work)
        if key in seen:
            continue
        seen.add(key)
        events, exc, complete, loader = _oracle_scan(work, st)
        merge, alias_complex = _oracle_key_flags(events, loader)
        if merge and complete and (min_clean is None or neutral <= min_clean):
            # Breadth-first: every later variant neutralised at least as many lines.
            return True
        if merge and neutral == 0:
            # The untouched prefix already shows the merge key, so it is real
            # even if the parse later fails.
            return True
        if merge:
            # A merge seen only in an incomplete variant that was produced by
            # neutralising a line can be an artefact (commenting a '!!str' tag
            # line turns the next '<<' into a merge).  Do not count it; if no
            # variant parses completely the search fails closed below.
            continue
        if alias_complex and (alias_complex_at is None or neutral < alias_complex_at):
            alias_complex_at = neutral
        if complete:
            if min_clean is None or neutral < min_clean:
                min_clean = neutral
            continue
        if isinstance(exc, (RecursionError, _OracleBudget)):
            return True
        if neutral >= max_neutral:
            return True
        cands = _oracle_candidates(work, exc, events) if exc is not None else []
        if not cands:
            # Nothing can be neutralised: this branch is undecidable.
            return True
        for ln in cands:
            commented = list(work)
            commented[ln] = "#" + work[ln]
            queue.append((commented, neutral + 1))
            if work[ln][:1] in (" ", "\t"):
                # An indented line may be block-scalar content, where a '#'
                # comment would end the scalar; also try blanking it.
                blanked = list(work)
                blanked[ln] = ""
                queue.append((blanked, neutral + 1))
    if alias_complex_at is not None and (min_clean is None or alias_complex_at <= min_clean):
        return True
    return min_clean is None


def _alias_key_header(text: str, meta: Optional[dict[str, Any]], ambiguous: bool
                      ) -> tuple[Optional[dict[str, Any]], bool]:
    """Resolve an alias used as a mapping key against anchors anywhere in
    TEXT.  The header block stops at a prose line, and the tail scan parses
    the tail alone, so 'a: &k brain_principal' and a later '*k : bob' split
    by prose (or behind a leading stray line) were never loaded together and
    the file looked unscoped (Belle 20261223-0031).  When such an alias key
    exists, the whole file is rebuilt with prose lines commented out and
    loaded with anchors kept.  A load failure or duplicate key is ambiguous.
    Disclosure keys found this way are merged into META; a conflict with a
    value META already holds is ambiguous."""
    lines, alias_key, legacy_key = _alias_key_lines(text)
    if not alias_key:
        # A merge key whose value holds no alias ('<<: {brain_principal: bob}',
        # '? <<' / ': {...}', or a complex key built from one) never sets
        # alias_key, so the oracle has to run here too; otherwise those
        # spellings skipped the fail-closed path that the aliased ones take.
        if not _compose_events_have_merge_or_alias_key(lines):
            return meta, ambiguous
        alias_key = legacy_key = True
    if not legacy_key and _compose_events_have_merge_or_alias_key(lines):
        # PyYAML's own parser events decide whether a key is a merge key
        # (any spelling: escapes, block scalars, '!' tags, anchors, flow),
        # or an alias/complex key, so legacy_key fails closed on a load
        # failure for all of them (card 20261223-0004).
        legacy_key = True
    body = "\n".join(lines)

    def attempt(src: str) -> tuple[Any, bool, bool]:
        try:
            return okf.yaml.load(src + "\n", Loader=_MergeUniqueKeyLoader), False, True
        except Exception as exc:
            return None, "found duplicate key" in str(exc), False

    value, duplicate, ok = attempt(body)
    if not ok and not duplicate:
        # Strip unknown tags only; anchors must stay so aliases resolve.
        # Canonicalize percent-encoded merge tags first, and never strip a
        # merge tag: removing '!!merge' turns '? !!merge "a"' into an
        # ordinary key, the cleaned load then succeeds, and a merged
        # brain_principal is missed (Alexis 20261223-0067 #1).
        canon = "\n".join(_canonical_verbatim_merge_tags(part) for part in body.split("\n"))
        def _keep_verbatim(match: re.Match[str]) -> str:
            inner = match.group(0)[len(match.group(1)) + 2 : -1]
            decoded = urllib.parse.unquote(inner)
            if decoded in ("tag:yaml.org,2002:merge", "!"):
                return match.group(0)
            return match.group(1)
        cleaned = re.sub(
            r"(^|[\s\[{,])!<(?:[^>\n]*)>",
            _keep_verbatim, canon)
        cleaned = re.sub(
            r"(^|[\s\[{,])!(?!!merge(?:$|[\s\[\]{},:#]))(?!<tag:yaml\.org,2002:merge>)(?!<(?:!|%21)>)(?![\s]|$)(?:<[^>\n]*>|[^\s\[{},]*)",
            r"\1", cleaned)
        if cleaned != body:
            value, duplicate, ok = attempt(cleaned)
    if not duplicate and ok and isinstance(value, dict) \
            and not all(isinstance(k, str) for k in value):
        # An unrelated non-string key ('1: 2', 'true: 1') does not hide the
        # string keys: inspect those as usual (Alexis 20261223-0043 #1a).
        if not (_meta_key_has_format_char(value) or _meta_key_has_padded_disclosure(value)
                or _value_names_disclosure(value)):
            # Loaded, and no disclosure found among its keys.
            return meta, ambiguous
        # Otherwise the shared checks below read string keys and nested
        # values, and merge any top-level disclosure key.
    elif duplicate or not ok or not isinstance(value, dict):
        # A rebuilt document that does not load cannot itself name a
        # disclosure.  An alias used as a key (the 0031 trigger), an explicit
        # '?' alias key or a merge key keeps failing closed here; a document
        # triggered merely by some other alias (a Markdown '*note' line)
        # keeps the verdict the header and tail scans already reached.
        if not duplicate and not legacy_key:
            return meta, ambiguous
        return meta, True
    if _meta_key_has_format_char(value):
        return meta, True
    if not _value_names_disclosure(value):
        return meta, ambiguous
    if _meta_key_has_padded_disclosure(value):
        return meta, True
    merged = dict(meta or {})
    for key in _DISCLOSURE_KEYS:
        if key in value:
            if key in merged and merged[key] not in (None, "", []) and merged[key] != value[key]:
                return meta, True
            merged[key] = value[key]
    return merged, ambiguous


_DISCLOSURE_KEYS = ("brain_principal", "brain_audience", "brain_sensitivity", "sensitivity",
                    "brain_owner_only", "brain_share_scope", "brain_share_owner", "brain_share_agent")
_DISCLOSURE_KEY_LINE = re.compile(
    r"^[\s\-?]*[\"\x27]?(" + "|".join(_DISCLOSURE_KEYS) + r")[\"\x27]?\s*:")



def _is_ignorable_key_char(ch: str) -> bool:
    """Cf, default-ignorable, and combining marks can sit inside a key name
    and make 'brain_principal' look like a different key."""
    code = ord(ch)
    if unicodedata.category(ch) in ("Cf", "Mn", "Me"):
        return True
    return (code in (0x034F, 0x115F, 0x1160, 0x3164, 0xFFA0)
            or 0x180B <= code <= 0x180D
            or 0xFE00 <= code <= 0xFE0F
            or 0xE0100 <= code <= 0xE01EF)


def _strip_ignorable_key_chars(s: str) -> str:
    return "".join(c for c in s if not _is_ignorable_key_char(c))


def _strip_format_chars(s: str) -> str:
    return "".join(c for c in s if unicodedata.category(c) != "Cf")


def _unfenced_header_tail(text: str) -> list[str]:
    """Lines of TEXT from the line that ended the unfenced header block
    (stop_at_blank=False) onward; [] when the block ran to the end.  Mirrors
    the loop in _unfenced_header_block."""
    started = False
    lines = text.splitlines()
    for idx, raw in enumerate(lines):
        norm = _normalize_preamble_line(raw)
        if not started:
            if _unfenced_preamble(norm):
                continue
            started = True
        elif not norm:
            continue
        elif norm.startswith("%") or re.match(r"^\.\.\.(?:\s|#|$)", norm):
            continue
        if norm.startswith("#"):
            continue
        line = _unfenced_yaml_line(raw)
        if not line[:1] in (" ", "\t") and not (_UNFENCED_KEY_LINE.match(line) or _UNFENCED_CONT_LINE.match(line)):
            return lines[idx:]
    return []


def _is_fence_line(raw: str) -> bool:
    norm = _strip_format_chars(_normalize_preamble_line(raw)).strip()
    # A document marker may carry a trailing comment: '--- # comment'.
    return re.match(r"^(?:---|\.\.\.)(?:\s*(?:#.*)?)$", norm) is not None


def _yaml_any_or_none(lines: list[str]) -> Any:
    body = "\n".join(_unfenced_yaml_line(line) for line in lines)
    if not body.strip():
        return None
    try:
        return okf.yaml.load(body + "\n", Loader=okf.UniqueKeyLoader)
    except Exception:
        return None


def _strip_inline_doc_marker(line: str) -> str:
    """LINE without a leading '---' document marker that carries inline YAML
    ('--- {brain_principal: bob}').  A bare '---' or '...' is left alone."""
    stripped = line.lstrip()
    indent = line[:len(line) - len(stripped)]
    if stripped.startswith("---") and len(stripped) > 3 and stripped[3].isspace():
        return indent + stripped[3:].lstrip()
    return line


def _strip_yaml_node_props(text: str) -> str:
    """TEXT without local tags ('!str', '!<...>') and anchors ('&a') that
    sit before a node.  Unknown local tags make the safe loader fail, which
    used to hide a disclosure key written as '!str brain_principal: bob'."""
    text = re.sub(r"(^|[\s\[{,])!<[^>\n]*>", r"\1", text)
    # Full tag tokens, including secondary/named handles ('!a!b') and '!!foo'.
    text = re.sub(r"(^|[\s\[{,])!(?:<[^>\n]*>|[^\s\[{},]*)", r"\1", text)
    text = re.sub(r"(^|[\s\[{,])&[^\s\[\]{},]+", r"\1", text)
    return text


# A tag ('!t', '!!str', '!<...>') or anchor ('&a') at the end of a prefix.
_TRAILING_NODE_PROP = re.compile(r"(?:!<(?:[^>\n]*)>|[!&][^\s\[\]{},]*)\Z")


def _dq_scalar_open_at_end(text: str) -> bool:
    """True when TEXT ends inside a double-quoted scalar, tracking unescaped
    quotes: '\\"' and '\\\\' pairs are skipped inside double quotes, and
    quotes inside single-quoted scalars (where '' is an escaped quote) do not
    count.  Counting every '"' missed a continuation after an earlier '\"'
    on the same line (Alexis 20261223-0037 #3)."""
    state = ""  # "", '"', "'" or "|" (block scalar body)
    i, n = 0, len(text)
    while i < n:
        ch = text[i]
        if state == '"':
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                state = ""
        elif state == "'":
            if ch == "'":
                if i + 1 < n and text[i + 1] == "'":
                    i += 2
                    continue
                state = ""
        elif state == "|":
            pass
        else:
            # Node properties are single tokens: a '>' or '|' inside a verbatim
            # tag ('!<urn:x:>', '!<tag:x:str->') or an anchor must not be read
            # as a block scalar indicator (Alexis 20261223-0048 #2).
            if ch == "!" and text.startswith("!<", i) \
                    and (i == 0 or text[i - 1] in " \t:,-[{?"):
                end = text.find(">", i + 2)
                if end != -1:
                    i = end + 1
                    continue
            elif ch in "!&" and (i == 0 or text[i - 1] in " \t:,-[{?") \
                    and i + 1 < n and text[i + 1] not in " \t\n":
                m = re.match(r"[!&][^\s\[\]{},]*", text[i:])
                if m and len(m.group(0)) > 1:
                    i += len(m.group(0))
                    continue
            if ch in "|>" and (i == 0 or text[i - 1] in " \t:-[{,") \
                    and re.match(r"[|>](?:[1-9][+-]?|[+-][1-9]?)?(?:\s|$)", text[i:]) \
                    and _block_indicator_position(text, i):
                state = "|"
            elif ch in "\"'":
                # A quote opens a quoted scalar only at a node start, possibly
                # after node properties (tags '!t' / '!!str' / '!<...>' and
                # anchors '&a'), as in '!!str "brain_\\' (Alexis 20261223-0043 #2).
                prefix = text[:i].rstrip(" \t")
                while True:
                    m = _TRAILING_NODE_PROP.search(prefix)
                    if not m or (m.start() > 0 and prefix[m.start() - 1] not in " \t:,-[{?"):
                        break
                    shorter = prefix[:m.start()].rstrip(" \t")
                    if m.start() > 0 and prefix[m.start() - 1] not in " \t":
                        prefix = shorter
                        break
                    prefix = shorter
                j = len(prefix) - 1
                if j < 0 or text[j] in ":-,[{?":
                    state = ch
        i += 1
    return state == '"'


def _block_indicator_position(text: str, i: int) -> bool:
    """True when the '|' or '>' at I follows only a key/value indicator on
    its line, so it opens a block scalar rather than being plain text."""
    prefix = text[:i].rstrip(" \t")
    if not prefix:
        return True
    return prefix.endswith((":", "-", "?")) or bool(re.search(r":\s(?:[!&]\S*\s*)*$", text[:i]))


def _yaml_tail_load(lines: list[str]) -> tuple[Any, bool]:
    """(value, duplicate) for a tail fragment.  DUPLICATE is true when the
    UniqueKeyLoader rejects a duplicate mapping key: that is ambiguous, not
    'no metadata'.  Other load errors return (None, False).  Local tags are
    stripped and the load retried when the first load fails."""
    prepared = [_strip_inline_doc_marker(_unfenced_yaml_line(line)) for line in lines]
    # Join a double-quoted scalar that continues with a trailing backslash.
    # PyYAML rejects that spelling, but it is the YAML line-continuation form
    # of a quoted key ('"brain_\\' / 'principal": bob').
    joined: list[str] = []
    buf = ""
    for line in prepared:
        # A double-quoted escaped line break folds and drops the indentation
        # of the next line, so join the continued line left-stripped
        # (Alexis 20261223-0032 #2).
        piece = buf + line.lstrip(" 	") if buf else line
        if piece.rstrip().endswith("\\") and _dq_scalar_open_at_end(piece.rstrip()):
            buf = piece.rstrip()[:-1]
            continue
        joined.append(piece)
        buf = ""
    if buf:
        joined.append(buf)
    prepared = joined
    body = "\n".join(prepared)
    if not body.strip():
        return None, False

    def attempt(text: str) -> tuple[Any, bool, bool]:
        try:
            return okf.yaml.load(text + "\n", Loader=okf.UniqueKeyLoader), False, True
        except Exception as exc:
            return None, "found duplicate key" in str(exc), False

    value, duplicate, ok = attempt(body)
    if duplicate:
        return None, True
    if ok:
        return value, False
    cleaned = _strip_yaml_node_props(body)
    if cleaned == body:
        return None, False
    value, duplicate, ok = attempt(cleaned)
    if duplicate:
        return None, True
    return (value if ok else None), False


def _value_names_disclosure(value: Any) -> bool:
    """True when VALUE (parsed YAML) has a disclosure key, a key holding a
    format character, or is a non-empty sequence (a list value that may
    belong to a null disclosure key above)."""
    if isinstance(value, dict):
        for key, sub in value.items():
            if isinstance(key, str):
                if any(_is_ignorable_key_char(c) for c in key):
                    return True
                if _strip_format_chars(key).strip() in _DISCLOSURE_KEYS:
                    return True
            if _value_names_disclosure(sub):
                return True
        return False
    if isinstance(value, (list, tuple)):
        return bool(value)
    return False


def _tail_disclosure_hint(text: str, meta: dict[str, Any]) -> bool:
    """True when the unparsed tail of an incomplete unfenced header may hold
    disclosure metadata: a YAML document after a '---'/'...' line that parses
    as a mapping or sequence, a duplicate key inside such a document, a tail
    that parses as a mapping or sequence naming disclosure, a disclosure key
    line in any YAML spelling, or an indented/sequence line while META holds
    an empty disclosure key."""
    tail = _unfenced_header_tail(text)
    if not tail:
        return False
    fences = [i for i, raw in enumerate(tail) if _is_fence_line(raw)]
    if fences:
        # Text between a '---' and the next '---'/'...' (or the end) is read
        # as a YAML document: flow mappings, explicit '?' keys and quoted
        # escapes included.  A duplicate key is ambiguous.  A lone prose
        # '---' rule is followed by prose, which does not parse as a mapping.
        bounds = fences + [len(tail)]
        for a, b in zip(bounds, bounds[1:]):
            doc, duplicate = _yaml_tail_load(tail[a + 1:b])
            if duplicate:
                return True
            if isinstance(doc, dict) or (isinstance(doc, list) and doc):
                return True
    # Scan every tail line, including lines after a fence.  Slicing to the
    # first fence used to skip a disclosure key written after prose inside
    # or after that document.
    doc, duplicate = _yaml_tail_load(tail)
    if duplicate or _value_names_disclosure(doc):
        return True
    for i, raw in enumerate(tail):
        prepared = _strip_inline_doc_marker(raw)
        if any(ch in prepared for ch in (":", "{", "[")):
            item, dup = _yaml_tail_load([prepared])
            if dup or _value_names_disclosure(item):
                return True
        probe = _strip_ignorable_key_chars(prepared).strip()
        stripped_props = _strip_yaml_node_props(probe).strip()
        if (probe[:1] in ("{", "[", "?", "-", "!", "&", "*", '"', "'", ":")
                or stripped_props[:1] in ("{", "[", "?", "-", '"', "'", ":")
                or any(ch in stripped_props for ch in ("{", "[", "?"))
                or probe.count('"') % 2 == 1 or probe.endswith("\\")):
            for j in range(i + 1, len(tail) + 1):
                span, dup = _yaml_tail_load(tail[i:j])
                if dup or _value_names_disclosure(span):
                    return True
        # Explicit YAML key: '? brain_principal' with the value on a later ':' line.
        if probe.startswith("?"):
            key = probe[1:].strip().strip("\"'")
            key = re.sub(r"^(?:[!&*]\S*\s+)+", "", key).strip().strip("\"'")
            if _strip_ignorable_key_chars(key) in _DISCLOSURE_KEYS:
                return True
        tagged = re.sub(r"^(?:[!&*]\S*\s+)+", "", probe)
        m = _DISCLOSURE_KEY_LINE.match(tagged)
        if m:
            return True
    empty = [k for k in _DISCLOSURE_KEYS if k in meta and meta[k] in (None, "", [])]
    if empty:
        for raw in tail:
            if raw[:1] in (" ", "\t") or raw.lstrip().startswith("-"):
                return True
    return False


def _meta_key_has_format_char(meta: Any) -> bool:
    """True when any mapping key (nested mappings and lists included) holds a
    Unicode format character."""
    if isinstance(meta, dict):
        for key, value in meta.items():
            if isinstance(key, str) and any(_is_ignorable_key_char(c) for c in key):
                return True
            if _meta_key_has_format_char(value):
                return True
    elif isinstance(meta, (list, tuple)):
        return any(_meta_key_has_format_char(v) for v in meta)
    return False


def _meta_key_has_padded_disclosure(meta: Any) -> bool:
    """True when a mapping key is a disclosure key padded with whitespace,
    such as 'brain_principal\n' from an explicit key written as a clip or
    keep block scalar ('? >' / '? |' / '? >+') or a quoted key ending in
    '\n'.  Lookups use the exact key, so the padding hid the scope
    (Alexis 20261223-0032 #3)."""
    if isinstance(meta, dict):
        for key, sub in meta.items():
            if isinstance(key, str):
                stripped = key.strip().strip("\u00a0").strip()
                if key not in _DISCLOSURE_KEYS and stripped in _DISCLOSURE_KEYS:
                    return True
            if _meta_key_has_padded_disclosure(sub):
                return True
    elif isinstance(meta, (list, tuple)):
        return any(_meta_key_has_padded_disclosure(v) for v in meta)
    return False


def _header_key_has_format_char(text: str) -> bool:
    """True when a header-like line's key (before its ':') holds a Unicode
    format character, which would hide the key from every key match."""
    for raw in text.splitlines():
        line = raw.strip()
        if ":" not in line:
            continue
        key = line.split(":", 1)[0]
        # A BOM or other format character at either edge of the key is a
        # preamble marker, not a hidden key name.  Only format characters
        # inside the key (brain_<U+200B>principal) hide it from key matching.
        while key and (key[0].isspace() or unicodedata.category(key[0]) == "Cf"):
            key = key[1:]
        while key and key[-1].isspace():
            key = key[:-1]
        if any(_is_ignorable_key_char(c) for c in key) and \
                _strip_ignorable_key_chars(key).strip().strip("\"'").replace("-", "_").isidentifier():
            return True
    return False


def _null_disclosure_with_sequence(block: list[str], meta: dict[str, Any]) -> bool:
    """True when a disclosure key is present but empty (null) and an
    indented or sequence line follows it: its value may be the list."""
    nulls = [k for k in _DISCLOSURE_KEYS if k in meta and meta[k] is None]
    if not nulls:
        return False
    seen = False
    for line in block:
        if seen and (line[:1] in (" ", "\t") or line.lstrip().startswith("-")):
            return True
        probe = _strip_format_chars(line).strip()
        m = _DISCLOSURE_KEY_LINE.match(probe)
        if m and m.group(1) in nulls and not probe.split(":", 1)[1].strip():
            seen = True
    return False


def _legacy_unfenced_meta(text: str) -> dict[str, Any]:
    """The older line reader of _principal_visible_file for unfenced files,
    kept for callers without a principal (and without strict mode) when the
    YAML header does not parse."""
    meta = _derived_meta(text)
    for line in text.splitlines():
        line = _normalize_preamble_line(line)
        stripped_line = line
        if (not stripped_line or stripped_line.startswith("#") or stripped_line.startswith("%")
                or re.match(r"^\.\.\.(?:\s|#|$)", stripped_line)):
            continue
        m = re.match(r"^(brain_principal|brain_audience|brain_sensitivity|sensitivity|brain_owner_only|brain_share_scope|brain_share_owner|brain_share_agent)\s*:\s*(.*?)\s*$", line)
        if m:
            meta.setdefault(m.group(1), m.group(2).strip().strip("\"'"))
        elif re.match(r"^[A-Za-z_][A-Za-z0-9_]*\s*:", line):
            continue
        else:
            break
    return meta


def _fence_after_non_header_lines(text: str) -> bool:
    """True when TEXT was judged unfenced but a later line normalises to
    start with "---" and the leading lines before it were not parsed as
    header keys: the "---" may open a frontmatter fence hidden behind
    leading lines the preamble rules do not skip."""
    lines = text.splitlines()
    fence = None
    for idx, raw in enumerate(lines):
        if _normalize_preamble_line(raw).startswith("---"):
            fence = idx
            break
    if fence is None or fence == 0:
        return False
    before = lines[:fence]
    content = 0
    for raw in before:
        norm = _normalize_preamble_line(raw)
        if _unfenced_preamble(norm) or norm.startswith("#"):
            continue
        content += 1
    if not content:
        return True
    block, _, _ = _unfenced_header_block("\n".join(before) + "\n", stop_at_blank=False)
    kept = sum(1 for line in block if line.strip() and not line.startswith("#"))
    if kept < content:
        return True
    return _yaml_mapping_or_none(block) is None


def _principal_visible_file(path: Path, principal: str) -> bool:
    """Python twin of bin/memthena principal_visible (okf.disclosed) for any
    record or derived file, including context packs and projections that the
    OKF resolver does not index.  Unreadable or unparsable files fail closed."""
    try:
        raw = path.read_bytes()
        text = raw.decode("utf-8")
    except (OSError, UnicodeDecodeError):
        return False
    fenced = _opens_frontmatter_fence(text)
    try:
        meta, _ = okf.split_frontmatter_text(_strip_frontmatter_preamble(text) if fenced else text)
    except okf.OkfError:
        strict = os.environ.get("MEMTHENA_STRICT_PRINCIPAL", "0") == "1"
        # Fenced frontmatter that does not parse must not be treated as
        # unscoped: a scoped or strict caller cannot see it.
        if fenced and (principal or strict):
            return False
        # Hand-written derived files may omit the --- fences: parse the
        # leading unfenced header block as YAML (see _unfenced_header).
        parsed, ambiguous = _unfenced_header(text)
        strict = os.environ.get("MEMTHENA_STRICT_PRINCIPAL", "0") == "1"
        if ambiguous and (principal or strict):
            return False
        if parsed is None:
            # Not a YAML mapping: scoped/strict callers fail closed; callers
            # without a principal keep the older line reader.
            if principal or strict:
                return False
            meta = _legacy_unfenced_meta(text)
        else:
            meta = parsed
        if (principal or strict) and _fence_after_non_header_lines(text):
            return False
    if not isinstance(meta, dict):
        return False
    strict = os.environ.get("MEMTHENA_STRICT_PRINCIPAL", "0") == "1"
    if (principal or strict) and _meta_key_has_padded_disclosure(meta):
        return False
    if (principal or strict) and _meta_key_has_format_char(meta):
        # A format character inside a key name (brain_<U+200B>principal) hides
        # the key from every lookup, so the file would look unscoped.
        return False

    def field(name: str) -> Any:
        value = meta.get(name)
        if name == "brain_sensitivity" and value is None:
            value = meta.get("sensitivity")
        if value is None or isinstance(value, (str, list, tuple)):
            return value
        return str(value).lower() if isinstance(value, bool) else str(value)

    strict = os.environ.get("MEMTHENA_STRICT_PRINCIPAL", "0") == "1"
    return okf.disclosed(field, principal, secret=okf.secret_bearing(raw), strict=strict)


def _supporting_visible(vault: Vault, path: Path) -> bool:
    """A scoped caller (vault.principal set) only counts supporting records it
    can see, with the principal_visible rule.  Unscoped callers are unchanged."""
    if not vault.principal:
        return True
    return _principal_visible_file(path, vault.principal)


_STRIP_EXTRA_SECRET = re.compile(
    rb"(?i:(?:api[_-]?key|secret|password|token)[ \t]*[:=][ \t]*'[A-Za-z0-9_./+=-]{8,}')"
    rb"|(?i:[a-z][a-z0-9+.-]*://[^/\s:@]+:[^/\s:@]+@)"
)


def _rewrite_protected(raw_bytes: bytes, meta: dict[str, Any]) -> bool:
    """Records that retract-source-strip must leave byte-for-byte: secret-bearing,
    owner-only, restricted/private (legacy key "sensitivity" included), or
    share-scoped to this-owner / this-agent.

    Also protects single-quoted assignment secrets and URI credentials
    (user:pass@host) without widening global secret patterns."""
    if okf.secret_bearing(raw_bytes) or _STRIP_EXTRA_SECRET.search(raw_bytes or b""):
        return True
    if okf.owner_only_flag(meta.get("brain_owner_only")):
        return True
    sensitivity = meta.get("brain_sensitivity")
    if sensitivity is None:
        sensitivity = meta.get("sensitivity")
    if clean(sensitivity).strip("\"'").lower() in {"restricted", "private"}:
        return True
    return clean(meta.get("brain_share_scope")).strip("\"'").lower() in {"this-owner", "this-agent"}


def _source_footnote_ids(meta: dict[str, Any]) -> dict[str, set[str]]:
    """Source key -> OKF sources[].id values (footnote labels) citing it."""
    out: dict[str, set[str]] = {}
    for entry in okf._as_list(meta.get("sources")):
        if isinstance(entry, dict):
            res = clean(entry.get("resource"))
            eid = clean(entry.get("id"))
            if res and eid:
                out.setdefault(res, set()).add(eid)
    return out


_DERIVED_REF_LINE = re.compile(
    r"^(brain_evidence_refs|brain_source_ref|brain_corroborating_sources|brain_association_a|brain_association_b)"
    r"\s*:\s*(.*?)\s*$")


def _derived_meta(text: str) -> dict[str, Any]:
    """Frontmatter of a derived file.  Hand-written packs may omit the ---
    fences; then read the leading key: value lines instead.  Fenced
    frontmatter preceded by a YAML document preamble (BOMs, blank lines, '#'
    comments, '%' directives, '...' lines; see _frontmatter_preamble_end) is
    parsed after skipping that preamble."""
    try:
        meta, _ = okf.split_frontmatter_text(text)
        return meta if isinstance(meta, dict) else {}
    except okf.OkfError:
        meta = {}  # not plain frontmatter: try the preamble-aware and unfenced readers
    if _opens_frontmatter_fence(text):
        body = _strip_frontmatter_preamble(text)
        if body != text:
            try:
                meta, _ = okf.split_frontmatter_text(body)
                return meta if isinstance(meta, dict) else {}
            except okf.OkfError:
                # Fenced but unparsable: same result as an unprefixed one.
                return {}
    # Read the leading unfenced header as YAML too, so reference keys after
    # a hyphenated or quoted key, or written as a block list, are not lost.
    block, _, started_block = _unfenced_header_block(text, stop_at_blank=True)
    parsed = _yaml_mapping_or_none(block) if started_block else None
    if parsed is not None:
        return parsed
    meta = {}
    started = False
    for line in text.splitlines():
        line = _normalize_preamble_line(line)
        stripped = line
        if not started and (stripped.startswith("%") or re.match(r"^\.\.\.(?:\s|#|$)", stripped)
                           or stripped.startswith("#")):
            continue
        if not stripped:
            if started:
                break
            continue
        started = True
        match = _DERIVED_REF_LINE.match(line)
        if match:
            meta[match.group(1)] = match.group(2).strip().strip("\"'")
            continue
        if re.match(r"^[A-Za-z_][A-Za-z0-9_]*\s*:", line):
            continue
        break
    return meta


def _structured_backing_refs(meta: dict[str, Any]) -> set[str]:
    """Exact reference tokens a derived file declares as its backing: evidence
    refs, sources, source ref, corroborating sources and association ends."""
    refs: set[str] = set()
    for key in ("brain_evidence_refs", "brain_source_ref", "brain_corroborating_sources",
                "brain_association_a", "brain_association_b"):
        for item in ref_list(meta.get(key)):
            token = clean(item).strip("\"'`")
            if token and token != "none":
                refs.add(token)
    for entry in okf._as_list(meta.get("sources")):
        if isinstance(entry, dict):
            token = clean(entry.get("resource"))
            if token:
                refs.add(token)
        elif isinstance(entry, str) and clean(entry):
            refs.add(clean(entry))
    return refs


_EXPANSION_RE = re.compile(r"^Expansion: <code>([^<]*)</code>\s*$")


def _pack_sections(text: str) -> list[tuple[int, int, str]]:
    """(start, end, expansion ref) for each selected-record section of a real
    context pack ("### Title" ... "Expansion: <code>REF</code>")."""
    lines = text.splitlines(keepends=True)
    offsets = []
    pos = 0
    for line in lines:
        offsets.append(pos)
        pos += len(line)
    sections: list[tuple[int, int, str]] = []
    start: Optional[int] = None
    in_front = len(lines) > 0 and lines[0].strip() == "---"
    front_done = not in_front
    for idx, line in enumerate(lines):
        if not front_done:
            if idx > 0 and line.strip() == "---":
                front_done = True
            continue
        if line.startswith("### "):
            if start is not None:
                sections.append((start, offsets[idx], ""))
            start = offsets[idx]
            continue
        match = _EXPANSION_RE.match(line.rstrip("\r\n"))
        if match and start is not None:
            sections.append((start, offsets[idx] + len(line), match.group(1).strip()))
            start = None
    if start is not None:
        sections.append((start, len(text), ""))
    return sections


def _strip_footnotes(text: str, ids: set[str]) -> str:
    if not ids:
        return text
    out = []
    for line in text.splitlines(keepends=True):
        if any(line.lstrip().startswith(f"[^{rid}]:") for rid in ids):
            continue
        for rid in ids:
            line = line.replace(f"[^{rid}]", "")
        out.append(line)
    return "".join(out)


def command_retract_source_strip(args: argparse.Namespace) -> int:
    """Source-aware revocation on multi-source merged records (arXiv 2612.28144):
    1. Strip ONLY the revoked source citation from the merged record's sources[]
       and brain_corroborating_sources (no over-redaction; secret-bearing,
       owner-only, restricted/private and share-scoped records stay byte-for-byte).
    2. Purge derived context-packs/projections of the retracted record that are
       backed solely by the revoked source (no over-retention through stale
       summaries/packs).  Derived files that do not reference the record stay.
       Real packs/projections that quote the record keep their excerpt but lose
       the revoked source's footnote citations while another source backs it.
    A scoped --principal never rewrites or deletes a file it cannot see."""
    root = Path(args.project_dir)
    ref = str(args.ref)
    problem = _strip_ref_error(root, ref)
    if problem:
        print(f"memthena: retract-source-strip refused: {problem}: {ref}", file=sys.stderr)
        return 65
    target = root / ref
    principal = clean(getattr(args, "principal", "") or "")
    revoked = clean(args.source)
    stripped = 0
    derived_purged = 0
    derived_refreshed = 0
    remaining_list = [x.strip() for x in (args.remaining or "").split(",") if x.strip() and x.strip() != "none"]
    record_meta: dict[str, Any] = {}
    record_hash = ""
    if target.is_file():
        raw_bytes = target.read_bytes()
        record_hash = hashlib.sha256(raw_bytes).hexdigest()
        try:
            record_meta, _ = okf.split_frontmatter(target)
        except okf.OkfError:
            record_meta = {}
    footnote_ids = _source_footnote_ids(record_meta)
    revoked_ids = set(footnote_ids.get(revoked, set()))
    # Sources already revoked earlier (receipt tombstones) are not live backing.
    dead_sources = {revoked} | retracted_sources(root, ref) if revoked else set()
    live_remaining = [x for x in remaining_list if x not in dead_sources]
    remaining_set = set(live_remaining)
    real_remaining_set = {x for x in remaining_set if x != "human-verification"}
    # Packs and projections cite records by project-relative path
    # ("Expansion: <code>okf/claims/x.md</code>", brain_evidence_refs,
    # brain_source_ref, brain_association_a/b).  Only files derived from the
    # retracted record are candidates for the purge.
    record_rel = Path(ref).as_posix()
    record_refs = {record_rel}
    if record_rel.startswith("okf/"):
        record_refs.add(record_rel[len("okf/"):])
    root_res = root.resolve()
    target_hidden = bool(principal) and target.is_file() and not _principal_visible_file(target, principal)
    # Preflight: every derived folder this strip may delete from or rewrite in
    # must be writable before anything is unlinked, so a permission failure
    # (exit 74) leaves every derived file in place and the same confirmation
    # token stays valid for the retry.
    if revoked and not target_hidden:
        for sub in ("context-packs", "projections"):
            folder = root / sub
            if folder.is_symlink() or not folder.is_dir():
                continue
            if not _derived_markdown_files(folder):
                continue
            if not os.access(folder, os.W_OK | os.X_OK):
                print(f"memthena: retract-source-strip could not remove derived file: {sub} is not writable", file=sys.stderr)
                return 74
            for dirpath, dirnames, filenames in os.walk(folder, followlinks=False):
                if any(n.endswith(".md") for n in filenames) and not os.access(dirpath, os.W_OK | os.X_OK):
                    print(f"memthena: retract-source-strip could not remove derived file: {Path(dirpath).name} is not writable", file=sys.stderr)
                    return 74
    for sub in ("context-packs", "projections"):
        if target_hidden:
            break
        for path in _derived_markdown_files(root / sub):
            resolved = Path(os.path.realpath(path))
            if root_res not in resolved.parents:
                continue
            if not revoked:
                continue
            # Scoped principal: never read for decisions, rewrite or delete a
            # derived file that principal cannot see (full-retraction rule).
            if principal and not _principal_visible_file(path, principal):
                continue
            try:
                raw = path.read_bytes()
                text = raw.decode("utf-8", errors="replace")
            except OSError:
                continue
            cites_record = any(_ref_token_present(text, r) for r in record_refs)
            known_hashes = {record_hash} if record_hash else set()
            known_hashes |= receipt_record_hashes(root, ref)
            if not cites_record and not any(h and h in text for h in known_hashes):
                continue
            dmeta = _derived_meta(text)
            backing = _structured_backing_refs(dmeta) - record_refs
            # A look-alike of a revoked or remaining source (sources/b.md.backup,
            # sources/a.md.old is different: see below) is not independent backing
            # only when it extends a remaining source; a look-alike of the revoked
            # source alone means the file is not backed by the revoked source.
            def _extends(token: str, keys: set[str]) -> bool:
                # Only an explicit dot-suffix look-alike (sources/b.md.backup).
                # A longer independent source (sources/10 vs sources/1) is not one.
                # sources/a.md is a different source from sources/a, not a
                # look-alike of it: a plain file extension right after the key
                # names another file.  A look-alike adds a suffix after the
                # key's own extension (sources/b.md.backup).
                for k in keys:
                    if not k or token == k or not token.startswith(k + "."):
                        continue
                    suffix = token[len(k) + 1:]
                    # A numbered sibling (sources/b.md.1) is a source of its own.
                    if suffix.isdigit():
                        continue
                    if "." not in k.rsplit("/", 1)[-1] and suffix.isalnum():
                        continue
                    return True
                return False
            live_backing = {b for b in backing
                            if b not in dead_sources and b != "human-verification"
                            and not _extends(b, real_remaining_set | dead_sources)}
            if backing and not (backing & dead_sources) and all(_extends(b, dead_sources) for b in backing):
                # Every declared ref is only a look-alike of the revoked source.
                continue
            revoked_backing = bool(backing & dead_sources) or _ref_token_present(text, revoked)
            # Footnote labels of sources that still back the record.
            live_ids: set[str] = set()
            dead_ids: set[str] = set()
            for key, ids in footnote_ids.items():
                if key in dead_sources:
                    dead_ids |= ids
                else:
                    live_ids |= ids
            quoted_live = any(f"[^{rid}]" in text for rid in live_ids)
            if not live_remaining:
                # Last source revoked: derived files of the record backed only
                # by revoked sources do not survive.
                if live_backing:
                    continue
                try:
                    path.unlink()
                    derived_purged += 1
                except OSError as error:
                    print(f"memthena: retract-source-strip could not remove derived file: {path.name}: {error}", file=sys.stderr)
                    return 74
                continue
            if live_backing:
                keep = True
            elif backing and revoked_backing:
                # Declares only revoked sources as backing; keep only if it
                # quotes a still-live source citation of the record.
                keep = quoted_live
            elif backing:
                # Declares backing, none of it revoked: leave it.
                continue
            elif revoked_backing and not quoted_live and not any(_ref_token_present(text, rem) for rem in real_remaining_set):
                # No declared backing, names the revoked source and nothing
                # that still backs the record: revoked-only derived content.
                keep = False
            else:
                # No declared backing (real pack/projection quoting the record):
                # a snapshot of the record, still backed while a source remains.
                keep = True
            if not keep:
                try:
                    path.unlink()
                    derived_purged += 1
                except OSError as error:
                    print(f"memthena: retract-source-strip could not remove derived file: {path.name}: {error}", file=sys.stderr)
                    return 74
                continue
            if not revoked_backing and not any(f"[^{rid}]" in text for rid in revoked_ids):
                continue
            # Refresh stale revoked-only content: drop the revoked source's
            # footnote citations copied from the record.
            if not revoked_ids:
                continue
            sections = _pack_sections(text)
            if sections and cites_record:
                pieces = []
                cursor = 0
                for start, end, expansion in sections:
                    pieces.append(text[cursor:start])
                    chunk = text[start:end]
                    if expansion in record_refs or any(_ref_token_present(chunk, r) for r in record_refs):
                        chunk = _strip_footnotes(chunk, revoked_ids)
                    pieces.append(chunk)
                    cursor = end
                pieces.append(text[cursor:])
                new_text = "".join(pieces)
            else:
                new_text = _strip_footnotes(text, revoked_ids)
            if new_text != text:
                try:
                    okf._atomic_write_text(path, new_text)
                    derived_refreshed += 1
                except (OSError, okf.OkfError):
                    print(f"memthena: retract-source-strip could not refresh derived file: {path.name}", file=sys.stderr)
                    return 74
    # Partial strip only, and only after derived files are refreshed or purged,
    # so a derived failure leaves the canonical record and its footnote ids intact
    # and the same strip can be retried. Last-source retraction (--remaining none)
    # keeps provenance on the canonical record.
    if target.is_file() and revoked and clean(args.remaining or "") != "none":
        raw_bytes = target.read_bytes()
        meta: dict[str, Any] = {}
        body = ""
        parsed = False
        if not okf.secret_bearing(raw_bytes):
            meta, body = okf.split_frontmatter(target)
            parsed = True
        protected = _rewrite_protected(raw_bytes, meta) if parsed else True
        hidden = bool(principal) and not _principal_visible_file(target, principal)
        # Protected records and records a scoped principal cannot see stay byte-for-byte.
        if parsed and not protected and not hidden:
            changed = False
            corrob = ref_list(meta.get("brain_corroborating_sources"))
            if corrob:
                kept_corrob = [c for c in corrob if clean(c) != revoked]
                if len(kept_corrob) != len(corrob):
                    stripped += len(corrob) - len(kept_corrob)
                    changed = True
                    if kept_corrob:
                        meta["brain_corroborating_sources"] = ", ".join(kept_corrob)
                    else:
                        meta.pop("brain_corroborating_sources", None)
            raw_sources = meta.get("sources")
            if not okf._is_absent(raw_sources):
                items = okf._as_list(raw_sources)
                kept_sources = []
                removed_ids: set[str] = set()
                src_changed = False
                for entry in items:
                    if isinstance(entry, dict) and clean(entry.get("resource")) == revoked:
                        stripped += 1
                        src_changed = True
                        changed = True
                        eid = clean(entry.get("id"))
                        if eid:
                            removed_ids.add(eid)
                    else:
                        kept_sources.append(entry)
                if src_changed:
                    if kept_sources:
                        meta["sources"] = kept_sources
                    else:
                        meta.pop("sources", None)
                    if removed_ids:
                        body = _strip_footnotes(body, removed_ids)
            if clean(meta.get("brain_source_ref")) == revoked:
                # Never replace it with the synthetic "human-verification" marker:
                # use the first remaining real source, else drop the revoked ref.
                real_remaining = [x for x in live_remaining if x != "human-verification"]
                if real_remaining:
                    meta["brain_source_ref"] = real_remaining[0]
                else:
                    meta.pop("brain_source_ref", None)
                stripped += 1
                changed = True
            if changed:
                try:
                    okf.dump_document(target, meta, body)
                except OSError as error:
                    print(f"memthena: retract-source-strip could not rewrite record: {target.name}: {error}", file=sys.stderr)
                    return 74
    print(f"retract_source_strip=ok stripped={stripped} derived_purged={derived_purged} derived_refreshed={derived_refreshed}")
    return 0




def _purge_refs(value: Any, rel: str, tomb: str) -> Any:
    if isinstance(value, list):
        return [tomb if item == rel else _purge_refs(item, rel, tomb) for item in value]
    if isinstance(value, str):
        return value.replace(rel, tomb)
    return value


def _mentions(text: str, needles: list[str]) -> bool:
    return any(needle and needle in text for needle in needles)


def purge_receipts(root: Path, rel: str, cid: str, chash: str) -> int:
    path = root / "audit" / "retrieval-receipts.jsonl"
    if not path.is_file():
        return 0
    tomb = f"okf/retractions/{cid}.md"
    needles = [rel, chash]
    changed = 0
    import fcntl
    with open(path, "r+", encoding="utf-8") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        rows = stream.read().splitlines()
        out = []
        for line in rows:
            try:
                row = json.loads(line)
            except ValueError:
                out.append(line)
                continue
            if not isinstance(row, dict) or not _mentions(line, needles):
                out.append(line)
                continue
            keep = {"schema", "receipt_identity_version", "receipt_id", "recorded_at", "surface", "project_id",
                    "selected", "rendered_selection", "evidence_refs", "retrieval_mode", "degraded", "intent",
                    "principal", "context_truncated", "context_rendered_count", "evidence_opened", "evidence_incomplete"}
            row = {k: _purge_refs(v, rel, tomb) for k, v in row.items() if k in keep}
            row["query_sha256"] = "purged"
            row["purged_for"] = cid
            out.append(json.dumps(row, sort_keys=True))
            changed += 1
        if changed:
            tmp = path.with_name(path.name + f".tmp.{os.getpid()}")
            tmp.write_text("".join(item + "\n" for item in out), encoding="utf-8")
            os.replace(tmp, path)
    return changed


def purge_feedback(root: Path, rel: str, cid: str, chash: str, packs: set[str]) -> int:
    folder = root / "feedback"
    if not folder.is_dir():
        return 0
    marker = f"purged: retracted {cid}"
    changed = 0
    for path in sorted(folder.glob("*.md")):
        text = path.read_text(encoding="utf-8", errors="replace")
        try:
            meta, _ = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        if clean(meta.get("brain_purged_for")) == cid:
            continue
        if clean(meta.get("brain_pack_ref")) not in packs and not _mentions(text, [rel, chash, f"{cid}.md"]):
            continue
        lines = text.split("\n")
        head, body, fences = [], [], 0
        for line in lines:
            if fences < 2:
                if line == "---":
                    fences += 1
                    if fences == 2:
                        head.append(f"brain_purged_for: {cid}")
                    head.append(line)
                    continue
                if line.startswith("brain_notes:"):
                    line = f'brain_notes: "{marker}"'
                head.append(line)
            else:
                body.append(line)
        kept = []
        for line in body:  # keep the ids block (Pack/hash/usefulness/principal)
            kept.append(line)
            if line.startswith("Principal:"):
                break
        new = "\n".join(head + kept + ["", marker, ""])
        tmp = path.with_name(path.name + f".tmp.{os.getpid()}")
        tmp.write_text(new, encoding="utf-8")
        os.replace(tmp, path)
        changed += 1
    return changed


def command_retract_finish(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    root = vault.root
    rel, cid, chash = args.ref, args.id, args.hash
    record = root / rel
    title = ""
    if record.is_file():
        try:
            title = clean(okf.split_frontmatter(record)[0].get("title"))
        except okf.OkfError:
            title = ""
    packs = {item for item in (args.affected or "").split(",") if item.startswith("context-packs/")}
    stores: list[tuple[str, str, str]] = []
    failed: list[str] = []

    def report(name: str, state: str, detail: str) -> None:
        stores.append((name, state, detail))
        if state == "failed":
            failed.append(name)

    try:
        report("receipts", "ok", f"purged={purge_receipts(root, rel, cid, chash)}")
    except OSError as error:
        report("receipts", "failed", f"error={type(error).__name__}")
    try:
        report("feedback", "ok", f"purged={purge_feedback(root, rel, cid, chash, packs)}")
    except OSError as error:
        report("feedback", "failed", f"error={type(error).__name__}")

    # Derived index files live in this user's cache (--index-dir); an index
    # an older release left in the vault is checked too, so forgetting stays
    # complete either way.  Cache paths are reported as cache:indexes/...
    bases: list[tuple[Path, str]] = []
    if args.index_dir:
        bases.append((Path(args.index_dir), "cache:"))
    bases.append((root, ""))

    # Embeddings: vectors are keyed by the canonical file hash.
    removed = 0
    left: list[str] = []
    for base_dir, label in bases:
        embeddings = base_dir / "indexes" / "embeddings"
        for path in sorted(embeddings.glob(f"{chash}-*")) if chash and embeddings.is_dir() else []:
            try:
                path.unlink()
                removed += 1
            except OSError:
                pass
        left += [label + p.name for p in sorted(embeddings.glob(f"{chash}-*"))] if chash and embeddings.is_dir() else []
    report("embeddings", "failed" if left else "ok", f"removed={removed}" + (f" residual={','.join(left)}" if left else ""))

    # Search index: no index file may still name the record or its hash.
    residual = []
    for base_dir, label in bases:
        indexes = base_dir / "indexes"
        if not indexes.is_dir():
            continue
        embeddings = indexes / "embeddings"
        for path in sorted(indexes.rglob("*")):
            if not path.is_file() or embeddings in path.parents or (indexes / "summaries") in path.parents:
                continue
            if path.suffix not in {".tsv", ".txt", ".json", ".md", ".jsonl"}:
                continue
            try:
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            if _mentions(text, [rel, chash]):
                residual.append(label + path.relative_to(base_dir).as_posix())
    report("search-index", "failed" if residual else "ok", f"residual={','.join(residual) or 'none'}")

    # Folder summaries: indexes/summaries and the generated okf index.md.
    summary_residual = []
    for base_dir, label in bases:
        summaries = base_dir / "indexes" / "summaries"
        if not summaries.is_dir():
            continue
        for folder in summary_folders(vault):
            name = folder.relative_to(root).as_posix().replace("/", "__") + ".md"
            text = summary_text(vault, folder)
            target = summaries / name
            if not target.exists() or target.read_text(encoding="utf-8") != text:
                tmp = target.with_suffix(".tmp")
                tmp.write_text(text, encoding="utf-8")
                tmp.replace(target)
        for path in sorted(summaries.glob("*.md")):
            if f"]({record.name})" in path.read_text(encoding="utf-8", errors="replace"):
                summary_residual.append(label + path.relative_to(base_dir).as_posix())
    folder_index = record.parent / "index.md"
    if folder_index.is_file() and okf._bf_is_ours(folder_index):
        for line in folder_index.read_text(encoding="utf-8", errors="replace").splitlines():
            if f"]({record.name})" in line and ((title and title in line) or " - " in line):
                summary_residual.append(folder_index.relative_to(root).as_posix())
                break
    report("folder-summary", "failed" if summary_residual else "ok", f"residual={','.join(summary_residual) or 'none'}")

    # Parsed-record cache (this user's cache, lib/okf.py RecordCache): it holds
    # raw record bytes, so a file that names the record or its hash is
    # dropped whole (a cold cache, rebuilt on the next read).
    cache_base = Path(os.environ.get("MEMTHENA_CACHE_DIR") or os.path.join(
        os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache"), "llm-brain"))
    dropped, kept_copies = 0, []
    for path in sorted((cache_base / "records").glob("*.pickle")) if (cache_base / "records").is_dir() else []:
        try:
            data = path.read_bytes()
        except OSError:
            continue
        if not any(item and item.encode("utf-8", "surrogateescape") in data for item in (rel, chash)):
            continue
        try:
            path.unlink()
            dropped += 1
        except OSError:
            kept_copies.append(path.name)
    report("record-cache", "failed" if kept_copies else "ok", f"dropped={dropped}" + (f" residual={','.join(kept_copies)}" if kept_copies else ""))

    # Neural Expansion exports live outside the vault; we cannot rewrite them,
    # so any registered page that still carries the record fails closed.
    registry = root / "audit" / "neural-expansion-exports.tsv"
    stale = []
    if registry.is_file():
        outputs = []
        for line in registry.read_text(encoding="utf-8", errors="replace").splitlines()[1:]:
            parts = line.split("\t")
            if len(parts) >= 3 and parts[2] not in outputs:
                outputs.append(parts[2])
        for output in outputs:
            page = Path(output)
            try:
                text = page.read_text(encoding="utf-8", errors="replace") if page.is_file() else ""
            except OSError:
                text = ""
            if _mentions(text, [rel, chash, title if len(title) >= 8 else ""]):
                stale.append(output)
    report("neural-expansion-export", "failed" if stale else "ok", f"stale={','.join(stale) or 'none'}")

    for name, state, detail in stores:
        print(f"derived_store={name} state={state} {detail}")
    print(f"failed_stores={','.join(failed) or 'none'}")
    return 0

# ------------------------------------------- #4 standing constraints

APPLIES_WHEN_KEYS = {"project": "project", "host": "host", "task": "task", "task_type": "task"}


def parse_applies_context(value: str) -> dict[str, str]:
    """'project=a;host=b;task=c' -> {key: value}; empty values are dropped."""
    out: dict[str, str] = {}
    for clause in (value or "").split(";"):
        key, sep, val = clause.partition("=")
        key = APPLIES_WHEN_KEYS.get(key.strip().lower(), "")
        if sep and key and val.strip():
            out[key] = val.strip()
    return out


def applies_when_ok(value: Any, context: Optional[dict[str, str]], relaxes: Any = False) -> bool:
    """26 Oct: brain_applies_when scope check (mirrors applies_when_filter in
    bin/memthena).  Fails open: a clause hides only when the caller's value
    for that key is known and different.  Unknown/generic/mcp host, missing
    task or project never hide; a malformed clause or unknown key shows the
    record with a one-line memthena: warning on stderr.

    17 Nov #1: a record that relaxes a safeguard (brain_relaxes_safeguard:
    true) fails closed instead: it shows only when it names a task scope and
    the caller's task positively matches it (no wildcard, no unknown task)."""
    if context is None:
        return True
    text = clean(value).strip().strip("\"'").strip()
    if relaxes_flag(relaxes) and safeguard_scope_enforced():
        return safeguard_scope_matches(text, context)
    if text in ("", "null", "~"):
        return True
    bad = False
    for clause in text.split(";"):
        clause = clause.strip()
        if not clause:
            continue
        key, sep, want = clause.partition("=")
        key = APPLIES_WHEN_KEYS.get(key.strip().lower(), "")
        if not sep or not key or not want.strip():
            bad = True
            continue
        have = (context.get(key, "") or "").strip()
        if key == "host" and have.lower() in ("generic", "mcp", "unknown"):
            have = ""
        if not have:
            continue
        wanted = [item.strip() for item in want.split(",")]
        if "*" not in wanted and have.lower() not in {item.lower() for item in wanted}:
            return False
    if bad:
        import sys as _sys
        print(f"memthena: warning: malformed brain_applies_when {text!r} (shown anyway)", file=_sys.stderr)
    return True


def constraint_rows(vault: Vault, now: dt.datetime, applies: Optional[dict[str, str]] = None) -> list[dict[str, str]]:
    stored = active_labels(vault)
    rows = []
    for path in vault.semantic_files():
        if not vault.eligible(path, now):
            continue
        if not applies_when_ok(vault.meta(path).get("brain_applies_when"), applies, vault.meta(path).get("brain_relaxes_safeguard")):
            continue
        rel = vault.rel(path)
        kind = clean(vault.meta(path).get("brain_constraint"))
        for label in stored.get(rel, {}):
            if label.startswith("constraint:"):
                kind = label.split(":", 1)[1]
        if kind in CONSTRAINT_KINDS:
            rows.append({"kind": kind, "ref": rel, "title": vault.title(path), "text": _one(ms.lead_sentences(vault.body(path), 200), 200)})
    for item in open_working(vault.root):
        if item["kind"] == "constraint":
            rows.append({"kind": "prohibition", "ref": f"working/{item['item_id']}", "title": "Working constraint", "text": item["text"]})
    order = {kind: index for index, kind in enumerate(CONSTRAINT_KINDS)}
    rows.sort(key=lambda row: (order.get(row["kind"], 9), row["ref"]))
    return rows


def constraints_due(turn: int, every: int) -> bool:
    return turn > 0 and every > 0 and turn >= every and turn % every == 0


def command_constraints(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    rows = constraint_rows(vault, now_from(args.now))
    due = constraints_due(args.turn, args.every) if args.turn else True
    print(f"kind\tref\ttitle\ttext\t(due={'true' if due else 'false'})")
    if due:
        for row in rows:
            print(f"{row['kind']}\t{row['ref']}\t{row['title']}\t{row['text']}")
    return 0


# ------------------------------------- #5 / #11 intention lifecycle

def intention_phase(meta: dict[str, Any], due: str, now: dt.datetime, revisions: int) -> str:
    status = clean(meta.get("brain_intention_status")) or "open"
    if status in ("done", "cancelled"):
        return f"decided-{status}"
    quiet = parse_time(meta.get("brain_quiet_until"))
    if quiet is not None and quiet > now:
        return "quiet"
    if clean(meta.get("brain_intention_once")).lower() == "true" and clean(meta.get("brain_last_fired_at")):
        return "quiet"
    if clean(meta.get("brain_last_surfaced_at")):
        return "proposed"
    if due:
        return "filtered-due"
    return "revised" if revisions else "formed"


def patches(root: Path, intention_id: str) -> list[list[str]]:
    path = root / "intentions" / f"{intention_id}.patches.tsv"
    if not path.is_file() or path.is_symlink():
        return []
    return [line.split("\t") for line in path.read_text(encoding="utf-8").splitlines()[1:] if line.strip()]


def command_intention_patch(args: argparse.Namespace) -> int:
    root = Path(args.project_dir).resolve()
    path = root / "intentions" / f"{args.intention_id}.patches.tsv"
    new = not path.exists()
    with path.open("a", encoding="utf-8") as stream:
        if new:
            stream.write("recorded_at\tpatch\told\tnew\treason\n")
        stream.write("\t".join([iso(now_from(args.now)), args.patch, _one(args.old, 200), _one(args.new, 200), _one(args.reason, 200)]) + "\n")
    print(f"intention_patch={args.patch} intention_id={args.intention_id}")
    return 0


def command_board(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    rows = []
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention":
            continue
        scope = ref_list(meta.get("brain_principal"))
        if scope and vault.principal not in scope:
            continue
        iid = clean(meta.get("brain_intention_id")) or path.stem
        status = clean(meta.get("brain_intention_status")) or "open"
        due = ms.intention_due(vault, meta, now, args.task or "", []) if status == "open" else ""
        revs = len(patches(vault.root, iid))
        rows.append((intention_phase(meta, due, now, revs), iid, f"{clean(meta.get('brain_trigger_kind'))}:{clean(meta.get('brain_trigger_value'))}", revs, clean(meta.get("brain_intention_action"))))
    order = ["filtered-due", "formed", "revised", "quiet", "decided-done", "decided-cancelled"]
    rows.sort(key=lambda row: (order.index(row[0]) if row[0] in order else 9, row[1]))
    print("phase\tid\ttrigger\trevisions\taction")
    for row in rows:
        print("\t".join(str(v) for v in row))
    return 0


def command_observe(args: argparse.Namespace) -> int:
    """Proactively observe hidden state before intentions come due (read-only)."""
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    print("id\tdue_in_days\tobservation\tdetail")
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention" or (clean(meta.get("brain_intention_status")) or "open") != "open":
            continue
        scope = ref_list(meta.get("brain_principal"))
        if scope and vault.principal not in scope:
            continue
        iid = clean(meta.get("brain_intention_id")) or path.stem
        kind = clean(meta.get("brain_trigger_kind"))
        value = clean(meta.get("brain_trigger_value"))
        observe_key = clean(meta.get("brain_intention_observe")) or (value if kind == "state" else "")
        days = "-"
        if kind == "date":
            when = parse_time(value)
            if when is None:
                continue
            delta = (when - now).total_seconds() / 86400.0
            if delta > args.within_days:
                continue
            days = f"{max(delta, 0):.1f}"
        if observe_key:
            fp = ms.state_fingerprint(vault, observe_key, now)
            baseline = clean(meta.get("brain_trigger_baseline"))
            obs = "state-none" if fp == "none" else ("state-changed" if baseline and fp != baseline else "state-unchanged")
            holders = [row["ref"] for row in state_rows(vault, now) if row["key"] == observe_key]
            print(f"{iid}\t{days}\t{obs}\t{observe_key}: {', '.join(holders) or 'no current holder'}")
        elif kind == "date":
            print(f"{iid}\t{days}\tupcoming\t{_one(meta.get('brain_intention_action'), 120)}")
    return 0


def completed_cues(vault: Vault, now: dt.datetime, task: str, days: int = 7) -> list[str]:
    """Done intentions whose cue would fire again: tell the agent not to repeat."""
    lines = []
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention" or clean(meta.get("brain_intention_status")) != "done":
            continue
        closed = parse_time(meta.get("brain_closed_at"))
        if closed is None or (now - closed).days > days or closed > now:
            continue
        probe = dict(meta, brain_intention_status="open", brain_quiet_until="", brain_last_fired_at="")
        if clean(meta.get("brain_trigger_kind")) == "date" or ms.intention_due(vault, probe, now, task, ms.hints_from(task, [])):
            lines.append(f"- Already done {closed.date().isoformat()}: {clean(meta.get('brain_intention_action'))} (`{clean(meta.get('brain_intention_id')) or path.stem}`) — do not repeat.")
    return sorted(lines)


# --------------------------------------------------- pack extras

def command_pack_extras(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    out: list[str] = []
    if args.turn:
        applies = parse_applies_context(args.applies_context) if args.applies_context else None
        rows = constraint_rows(vault, now, applies) if constraints_due(args.turn, args.every) else []
        if rows:
            out.append(f"## Standing Constraints — still in force at turn {args.turn}\n")
            out += [f"- {row['kind'].upper()}: {row['title']}: {row['text']} [{row['ref']}]" for row in rows]
            out.append("")
    items = open_working(vault.root, args.session)
    if items:
        out.append("## Working Memory — open, short-horizon (not durable knowledge)\n")
        out += [f"- [{item['kind']}] {item['text']} (`{item['item_id']}`)" for item in items[:12]]
        out.append("")
    ruled = ruled_out_matches(vault, args.task)
    if ruled:
        out.append("## Already Ruled Out — tried before; do not retry without new evidence\n")
        out += ruled
        out.append("")
    done = completed_cues(vault, now, args.task)
    if done:
        out.append("## Completed Intentions — cue matched but already done\n")
        out += done
        out.append("")
    selected = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()] if args.selected else []
    stored = active_labels(vault)
    if selected and stored:
        derived = derived_labels(vault)
        lines = []
        for ref in selected:
            names = [n for n in labels_for(vault, ref, stored, derived) if not n.startswith("state:")]
            if ref in stored and names:
                lines.append(f"- `{ref}`: {', '.join(names)}")
        if lines:
            out.append("## Lineage Labels — see `memthena lineage show` for where the decision changed\n")
            out += lines
            out.append("")
    disputed = disputed_notes(vault, selected) if selected and args.disputed else []
    if disputed:
        out.append("## Disputed Values — the current value stands\n")
        out += disputed
        out.append("")
    attempts = attempt_lines(vault, args.task, selected, args.evidence)
    if attempts:
        out.append("## Tried and Reverted — real diffs kept as evidence\n")
        out += attempts
        out.append("")
    procedures = procedure_pack_lines(vault, now, selected)
    if procedures:
        out.append("## Procedure Status — derived from runs since the last change\n")
        out += procedures
        out.append("")
    if args.state_index:
        rows = state_rows(vault, now)
        if rows:
            out.append("## State Index — thin; open details with `memthena state open PROJECT KEY`\n")
            out += [f"- {row['key']}: {row['summary']} [{row['ref']}]" for row in rows[:40]]
            out.append("")
    if not selected:
        report = gate_report(vault, args.task, now)
        out.append(f"## Recall Gates — nothing selected (primary gate: {report['primary_gate']})\n")
        out += [f"- {gate}: {count} refused" for gate, count in report["gates"].items() if count]
        out.append(f"- Next step: {report['advice']}")
        out.append("")
    sys.stdout.write("\n".join(out) + ("\n" if out else ""))
    return 0


def command_brief_extras(args: argparse.Namespace) -> int:
    root = Path(args.project_dir).resolve()
    items = open_working(root)
    for item in items[:6]:
        print(f"- [{item['kind']}] {item['text']} ({item['item_id']})")
    return 0


# ------------------------------------------------- 0.10: history labels (#2)

def history_state(vault: Vault, path: Path, now: dt.datetime, derived: dict) -> tuple[str, str]:
    """(state, one-line label) for a record as of ``now``; deterministic and small."""
    rel = vault.rel(path)
    entries = derived.get(rel, [])
    recorded = _created(vault, path)
    if recorded is not None and recorded > now:
        # #13: a record written after the as-of date is not visible evidence
        # for that date, however well it matches.
        return "future", f"RECORDED AFTER the as-of date ({recorded.date().isoformat()}); not evidence as of {now.date().isoformat()}"
    for label, target, stamp in entries:
        when = parse_time(stamp)
        if label == "retracted" and (when is None or when <= now):
            return "retracted", f"RETRACTED{(' on ' + when.date().isoformat()) if when else ''} (`{target}`)"
    later = []
    for label, target, stamp in entries:
        when = parse_time(stamp)
        if label in ("superseded-by", "revised") and (when is None or when <= now):
            later.append((when or now, target))
    if later:
        when, target = sorted(later)[-1]
        tpath = vault.resolver.canonical_ref(target)
        title = _one(vault.title(tpath), 80) if tpath is not None else target
        return "historical", f"HISTORICAL, superseded by `{target}` ({title}) on {when.date().isoformat()}"
    meta = vault.meta(path)
    valid_to = parse_time(meta.get("brain_valid_to"))
    if valid_to is not None and valid_to <= now:
        return "expired", f"EXPIRED on {valid_to.date().isoformat()} (valid_to)"
    key = clean(meta.get("brain_state_key"))
    created = _created(vault, path)
    if key and created is not None:
        newer = []
        for other in vault.semantic_files():
            if other == path or clean(vault.meta(other).get("brain_state_key")) != key:
                continue
            if not vault.resolver.effective(other) or not vault.resolver.visible(other, strict_principal=True):
                continue
            when = _created(vault, other)
            if when is not None and created < when <= now:
                newer.append((when, vault.rel(other)))
        if newer:
            when, target = sorted(newer)[-1]
            # A shared state key is a hint, not a supersession: say so.
            return "older-value", f"OLDER VALUE for state `{key}`; newer record `{target}` on {when.date().isoformat()} (not an explicit supersession)"
    return "current", f"CURRENT as of {now.date().isoformat()}"


def command_history_states(args: argparse.Namespace) -> int:
    """Selected refs in observed-time order with their resolver state label."""
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    derived = derived_labels(vault)
    refs = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()]
    rows = []
    for index, ref in enumerate(refs):
        path = vault.resolver.canonical_ref(ref)
        if path is None:
            rows.append((dt.datetime.max.replace(tzinfo=dt.timezone.utc), index, ref, "", "unknown"))
            continue
        state, label = history_state(vault, path, now, derived)
        created = _created(vault, path) or dt.datetime.max.replace(tzinfo=dt.timezone.utc)
        rows.append((created, index, ref, label, state))
    for created, _, ref, label, state in sorted(rows, key=lambda row: (row[0], row[1])):
        observed = "" if created.year == dt.MAXYEAR else iso(created)
        print(f"{ref}\t{observed}\t{state}\t{label}")
    return 0


# ------------------------------- #1 no re-promotion of old versions

def _content_set(text: str) -> set[str]:
    return {token for token in re.findall(r"[a-z0-9]+", (text or "").lower()) if len(token) > 2 and token not in STOP}


def superseded_match(vault: Vault, review: Path, now: dt.datetime) -> dict[str, str]:
    """Does this candidate repeat a version that has already been replaced
    (explicitly superseded, revised, retracted, or an older value of its state
    key)?  A candidate that itself supersedes the replacement is a deliberate
    rollback and is left to the belief check."""
    meta, body = okf.split_frontmatter(review)
    text = clean(meta.get("title")) + "\n" + body
    terms = _content_set(text)
    tokens = {t.lower() for t in ms.answer_tokens(text)}
    if not terms:
        return {"verdict": "ok"}
    targets = {vault.resolver.canonical_ref(ref) for field in ("brain_supersedes", "brain_version_of") for ref in ref_list(meta.get(field))}
    derived = derived_labels(vault)
    best: tuple[float, Path, str] | None = None
    for path in vault.semantic_files():
        if not vault.resolver.visible(path, strict_principal=True):
            continue
        state, label = history_state(vault, path, now, derived)
        if state not in ("historical", "older-value", "retracted", "expired"):
            continue
        other = vault.title(path) + "\n" + vault.body(path)
        other_terms = _content_set(other)
        if not other_terms:
            continue
        jaccard = len(terms & other_terms) / len(terms | other_terms)
        if jaccard < 0.8 or tokens != {t.lower() for t in ms.answer_tokens(other)}:
            continue
        if best is None or jaccard > best[0]:
            best = (jaccard, path, label)
    if best is None:
        return {"verdict": "ok"}
    replacement = ""
    for label, target, _ in derived.get(vault.rel(best[1]), []):
        if label in ("superseded-by", "revised") and target:
            replacement = target
    if replacement:
        rpath = vault.resolver.canonical_ref(replacement)
        if rpath is not None and rpath in targets:
            return {"verdict": "ok"}
    return {"verdict": "hold", "matches": vault.rel(best[1]), "label": best[2], "similarity": f"{best[0]:.2f}"}


def command_superseded_match(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    row = superseded_match(vault, Path(args.review), now_from(args.now))
    print("\t".join([row["verdict"], row.get("matches", ""), row.get("label", ""), row.get("similarity", "")]))
    return 0


# ------------------------------------------- flip-flop guard

def flip_flop(vault: Vault, review: Path) -> dict[str, str]:
    """Does this candidate swap its state key back to an earlier value
    (A -> B -> A)?  Values are compared by the terms that distinguish the
    key's records from each other (what all of them share is dropped), so a
    reworded revert still counts.  "hold" names the earlier record it repeats."""
    meta, body = okf.split_frontmatter(review)
    key = clean(meta.get("brain_state_key"))
    if not key:
        return {"verdict": "ok"}
    records = []
    for path in vault.semantic_files():
        if clean(vault.meta(path).get("brain_state_key")) != key or not vault.resolver.visible(path, strict_principal=True):
            continue
        records.append((_created(vault, path) or dt.datetime.min.replace(tzinfo=dt.timezone.utc), vault.rel(path),
                        _content_set(vault.title(path) + "\n" + vault.body(path))))
    if len(records) < 2:
        return {"verdict": "ok"}
    records.sort()
    mine = _content_set(clean(meta.get("title")) + "\n" + body)
    shared = set.intersection(mine, *(terms for _, _, terms in records))
    # How much of a value's distinguishing terms the candidate carries.
    carries = lambda value: len(own & value) / len(value) if value else 0.0
    own = mine - shared
    current = records[-1][2] - shared
    if not own or carries(current) >= 0.5:
        return {"verdict": "ok"}
    for _, rel, terms in reversed(records[:-1]):
        older = terms - shared
        if older and older != current and carries(older) >= 0.6:
            return {"verdict": "hold", "matches": rel, "current": records[-1][1], "changes": str(len(records))}
    return {"verdict": "ok"}


def command_flip_flop(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    row = flip_flop(vault, Path(args.review))
    print("\t".join([row["verdict"], row.get("matches", ""), row.get("current", ""), row.get("changes", "")]))
    return 0


# ------------------------- #2 current packs drop replaced versions

def current_filter(vault: Vault, refs: list[str], now: dt.datetime, window_days: int, min_uses: int) -> tuple[list[tuple[str, str]], list[str]]:
    """(drops, notices) for a current (not historical, not as-of) pack.
    Drops: selected records that are an older value of their state key, or
    superseded/revised/retracted (search already drops explicit ones).
    Notices: for a selected current record that replaced a well-used version
    within ``window_days``, one line "changed on DATE: was X, now Y"."""
    derived = derived_labels(vault)
    drops: list[tuple[str, str]] = []
    notices: list[str] = []
    kept: list[Path] = []
    for ref in refs:
        path = vault.resolver.canonical_ref(ref)
        if path is None:
            continue
        state, label = history_state(vault, path, now, derived)
        if state in ("historical", "older-value", "retracted"):
            drops.append((ref, label))
        else:
            kept.append(path)
    try:
        table, _ = ms.usage_table(vault)
    except Exception:
        table = {}
    lead = lambda p: _one(ms.lead_sentences(vault.body(p), 120), 120)
    for path in kept:
        created = _created(vault, path)
        if created is None or created > now or (now - created).days > window_days:
            continue
        meta = vault.meta(path)
        predecessors: list[Path] = []
        for field in ("brain_supersedes", "brain_version_of"):
            for ref in ref_list(meta.get(field)):
                target = vault.resolver.canonical_ref(ref)
                if target is not None and target != path:
                    predecessors.append(target)
        key = clean(meta.get("brain_state_key"))
        if key and not predecessors:
            older = []
            for other in vault.semantic_files():
                if other == path or clean(vault.meta(other).get("brain_state_key")) != key:
                    continue
                when = _created(vault, other)
                if when is not None and when < created and vault.resolver.effective(other):
                    older.append((when, other))
            if older:
                predecessors.append(sorted(older)[-1][1])
        for old in predecessors:
            if not vault.resolver.visible(old, strict_principal=True):
                continue
            entry = table.get(vault.rel(old)) or {}
            uses = int(entry.get("uses", 0)) + int(entry.get("useful", 0)) + int(entry.get("partial", 0))
            if uses < min_uses:
                continue
            notices.append(f"Changed on {created.date().isoformat()}: was \"{lead(old)}\" (`{vault.rel(old)}`), now \"{lead(path)}\" (`{vault.rel(path)}`).")
    return drops, notices


def command_current_filter(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    refs = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()]
    drops, notices = current_filter(vault, refs, now_from(args.now), args.window_days, args.min_uses)
    for ref, label in drops:
        print(f"drop\t{ref}\t{label}")
    for line in notices:
        print(f"notice\t{line}")
    return 0


# ------------------------------------ first-seen dates are stable

def _episode_first_seen(meta: dict) -> dt.datetime | None:
    return parse_time(meta.get("brain_first_seen_at")) or parse_time(meta.get("timestamp"))


def _norm_body(text: str) -> str:
    text = re.sub(r"^\s*# [^\n]*\n", "", text or "", count=1)
    return " ".join(text.split()).lower()


def first_seen(root: Path, source_hash: str = "", review: str = "") -> dt.datetime | None:
    """Earliest date this content was first retained: across episodes with the
    same source hash (re-ingest of identical bytes), the review's own field,
    its provenance episode, and canonical records with the same normalised
    body (re-extraction).  Never later than any candidate."""
    candidates: list[dt.datetime] = []
    hashes = {source_hash} if source_hash else set()
    episode_ids: set[str] = set()
    body = ""
    if review:
        try:
            meta, body = okf.split_frontmatter(Path(review))
        except (okf.OkfError, OSError):
            meta, body = {}, ""
        when = parse_time(meta.get("brain_first_seen_at"))
        if when:
            candidates.append(when)
        if clean(meta.get("brain_source_hash_sha256")):
            hashes.add(clean(meta.get("brain_source_hash_sha256")))
        provenance = clean(meta.get("brain_provenance"))
        if provenance.startswith("episode://"):
            episode_ids.add(provenance[len("episode://"):])
    episodes = root / "episodes"
    if (hashes or episode_ids) and episodes.is_dir():
        for path in episodes.rglob("*.md"):
            if path.is_symlink() or not path.is_file():
                continue
            try:
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            if not any(item and item in text for item in hashes | episode_ids):
                continue
            try:
                meta, _ = okf.split_frontmatter(path)
            except okf.OkfError:
                continue
            if clean(meta.get("brain_source_hash_sha256")) in hashes or clean(meta.get("brain_episode_id")) in episode_ids:
                when = _episode_first_seen(meta)
                if when:
                    candidates.append(when)
    wanted = _norm_body(body)
    if wanted and len(wanted) >= 24 and (root / "okf").is_dir():
        probe = wanted.split(" ")[0]
        for path in (root / "okf").rglob("*.md"):
            if path.parent.name == "retractions" or path.is_symlink() or not path.is_file():
                continue
            try:
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            if probe not in text.lower():
                continue
            try:
                meta, other = okf.split_frontmatter(path)
            except okf.OkfError:
                continue
            if _norm_body(other) == wanted:
                when = parse_time(meta.get("brain_first_seen_at")) or record_created(meta)
                if when:
                    candidates.append(when)
    return min(candidates) if candidates else None


def command_first_seen(args: argparse.Namespace) -> int:
    when = first_seen(Path(args.project_dir), args.source_hash, args.review)
    if when:
        print(iso(when))









# ---------------------------------------- #13 historical sufficiency

def historical_sufficiency(vault: Vault, refs: list[str], now: dt.datetime, task: str = "") -> list[dict[str, str]]:
    """Per state key touched by the selection: does the evidence visible as of
    ``now`` determine one value?  Only records recorded by ``now`` count; a
    matching later record is never used to fill the gap."""
    derived = derived_labels(vault)
    keys: list[str] = []
    for ref in refs:
        path = vault.resolver.canonical_ref(ref)
        if path is None:
            continue
        key = clean(vault.meta(path).get("brain_state_key"))
        if key and key not in keys:
            keys.append(key)
    # A record that had expired by the date is not selected at all, yet the
    # question may be about its key: a key every word of which is in the task
    # is checked too, so the gap is reported instead of silently skipped.
    task_terms = set(_terms(task))
    if task_terms:
        for path in vault.semantic_files():
            key = clean(vault.meta(path).get("brain_state_key"))
            words = [w for w in re.findall(r"[a-z0-9]+", key.lower()) if len(w) > 2]
            if key and key not in keys and words and all(w in task_terms for w in words) \
                    and vault.resolver.visible(path, strict_principal=True):
                keys.append(key)
    rows = []
    for key in keys:
        holders = []
        for path in vault.semantic_files():
            if clean(vault.meta(path).get("brain_state_key")) != key:
                continue
            if not vault.resolver.visible(path, strict_principal=True):
                continue
            holders.append(path)
        visible = [p for p in holders if (_created(vault, p) or now) <= now]
        later = len(holders) - len(visible)
        current = []
        for path in visible:
            state, _ = history_state(vault, path, now, derived)
            if state == "current":
                current.append(vault.rel(path))
        if len(current) == 1:
            rows.append({"key": key, "status": "determined", "ref": current[0],
                         "reason": f"one value is in force as of {now.date().isoformat()}"})
            continue
        if not visible:
            reason = "nothing about it was recorded by this date"
        elif not current:
            reason = "every value recorded by this date had been superseded, retracted or had expired"
        else:
            reason = f"{len(current)} competing values were in force"
        if later:
            reason += f"; {later} later record(s) exist but are not evidence for this date"
        rows.append({"key": key, "status": "insufficient", "ref": ",".join(sorted(current)) or "-", "reason": reason})
    return rows


def command_historical_sufficiency(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    refs = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()]
    for row in historical_sufficiency(vault, refs, now_from(args.now), args.task):
        print(f"{row['key']}\t{row['status']}\t{row['ref']}\t{row['reason']}")
    return 0


# --------------------------------------------- 0.10: session handover (#3)

HANDOVER_LIMIT = 8


def handover_changes(vault: Vault, since: dt.datetime, now: dt.datetime, limit: int = HANDOVER_LIMIT) -> list[str]:
    """Approved changes visible to this principal since ``since``: new or
    re-verified records, supersessions and retractions.  Newest first."""
    events: list[tuple[dt.datetime, str]] = []
    seen: set[str] = set()
    derived = derived_labels(vault)
    for ref, entries in derived.items():
        for label, target, stamp in entries:
            when = parse_time(stamp)
            if when is None or not (since < when <= now):
                continue
            path = vault.resolver.canonical_ref(ref)
            title = _one(vault.title(path), 70) if path is not None else ref
            if label == "superseded-by":
                events.append((when, f"- {when.date().isoformat()} superseded: {title} → `{target}`"))
                seen.add(target)
            elif label == "retracted":
                events.append((when, f"- {when.date().isoformat()} retracted: {title} (`{ref}`)"))
    for path in vault.semantic_files():
        if not vault.eligible(path, now, include_cold=True):
            continue
        rel = vault.rel(path)
        if rel in seen:
            continue
        meta = vault.meta(path)
        times = [record_created(meta), parse_time(meta.get("brain_reviewed_at")), *ms.verification_times(meta)]
        changed = max([t for t in times if t is not None and since < t <= now], default=None)
        if changed is not None:
            events.append((changed, f"- {changed.date().isoformat()} new or re-verified: {_one(vault.title(path), 70)} (`{rel}`)"))
    events.sort(key=lambda item: (item[0], item[1]), reverse=True)
    lines = [line for _, line in events[:limit]]
    if len(events) > limit:
        lines.append(f"- … {len(events) - limit} more; run `memthena lineage show` or search for detail")
    return lines


def _touches(text: str) -> set[str]:
    found = {"path:" + match.group(1).strip("./") for match in ms.PATH_HINT_RE.finditer(text or "")}
    found |= {"state:" + match.group(1) for match in re.finditer(r"\bstate[:=]\s*([A-Za-z0-9_.-]+)", text or "")}
    return found


def handover_collisions(vault: Vault, session: str = "", limit: int = 6) -> list[str]:
    """Open work from other sessions/agents, flagging shared paths or state keys."""
    owners: dict[str, set[str]] = {}
    other: list[str] = []
    for item in open_working(vault.root):
        owner = item.get("session") or "-"
        for key in _touches(item.get("text", "")):
            owners.setdefault(key, set()).add(owner)
        if session and owner not in ("-", session):
            other.append(f"- [{owner}] {item['text']} (`{item['item_id']}`)")
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention" or (clean(meta.get("brain_intention_status")) or "open") != "open":
            continue
        scoped = ref_list(meta.get("brain_principal"))
        if scoped and vault.principal not in scoped:
            continue
        kind, value = clean(meta.get("brain_trigger_kind")), clean(meta.get("brain_trigger_value"))
        key = {"path": "path:" + value.strip("./"), "state": "state:" + value}.get(kind)
        if key:
            owners.setdefault(key, set()).add("intention:" + (clean(meta.get("brain_intention_id")) or path.stem))
    lines = [line for line in other[:limit]]
    for key in sorted(owners):
        if len(owners[key]) >= 2:
            lines.append(f"- COLLISION on `{key.split(':', 1)[1]}`: {', '.join(sorted(owners[key]))} — coordinate before editing")
    return lines[: limit + 4]


def command_handover(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    now = now_from(args.now)
    since = parse_time(args.since) if args.since else None
    if args.since and since is None:
        print("--since must be an ISO-8601 datetime with timezone", file=sys.stderr)
        return 64
    payload = {
        "status": "ok", "derived": True, "since": iso(since) if since else None,
        "changes": handover_changes(vault, since, now) if since else [],
        "others": handover_collisions(vault, args.session),
    }
    if args.json:
        print(json.dumps(payload, ensure_ascii=False, separators=(",", ":")))
        return 0
    if since:
        print(f"Since your last session ({since.date().isoformat()}):")
        print("\n".join(payload["changes"]) or "- no approved changes")
    if payload["others"]:
        print("Other agents' open work here:")
        print("\n".join(payload["others"]))
    return 0


# ------------------------------------------- 0.10: already ruled out (#4)

RULED = Path("ruled-out") / "items.tsv"
RULED_HEADER = "event_id\trecorded_at\taction\titem_id\tprincipal\tscope\tapproach\treason\tevidence"


def read_ruled(root: Path) -> list[dict[str, str]]:
    path = root / RULED
    names = RULED_HEADER.split("\t")
    rows = []
    if path.is_file() and not path.is_symlink():
        for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines()):
            fields = line.split("\t")
            if number and len(fields) == len(names):
                rows.append(dict(zip(names, fields)))
    return rows


def open_ruled(vault: Vault) -> list[dict[str, str]]:
    """Active ruled-out items visible to the principal (reopen events applied)."""
    items: dict[str, dict[str, str]] = {}
    for row in read_ruled(vault.root):
        if row["action"] == "add":
            items[row["item_id"]] = dict(row)
        elif row["action"] == "reopen":
            items.pop(row["item_id"], None)
    visible = []
    for item in items.values():
        scope = item.get("principal", "-")
        if scope not in ("", "-") and scope != vault.principal:
            continue
        visible.append(item)
    return sorted(visible, key=lambda item: (item["recorded_at"], item["item_id"]))


def ruled_out_matches(vault: Vault, task: str, limit: int = 5) -> list[str]:
    wanted = set(_terms(task))
    if not wanted:
        return []
    scored = []
    for item in open_ruled(vault):
        terms = set(_terms(item["scope"] + " " + item["approach"]))
        overlap = len(wanted & terms)
        if terms and overlap >= min(2, len(terms)):
            evidence = f"; evidence `{item['evidence']}`" if item["evidence"] not in ("", "-") else ""
            scored.append((overlap, item["recorded_at"], f"- {item['approach']} — {item['reason']} ({item['recorded_at'][:10]}; `{item['item_id']}`{evidence})"))
    stored = active_labels(vault)
    for ref, labels in stored.items():
        if not any(name == "ruled-out" or name.startswith("ruled-out:") for name in labels):
            continue
        path = vault.resolver.canonical_ref(ref)
        if path is None or not vault.resolver.visible(path, strict_principal=True):
            continue
        terms = set(_terms(vault.title(path)))
        overlap = len(wanted & terms)
        if terms and overlap >= min(2, len(terms)):
            event = next(row for name, row in labels.items() if name.split(":", 1)[0] == "ruled-out")
            scored.append((overlap, event["recorded_at"], f"- {_one(vault.title(path), 100)} — {_one(event['reason'], 160)} (`{ref}`)"))
    scored.sort(key=lambda item: (-item[0], item[1]))
    return [line for _, _, line in scored[:limit]]


def command_ruled_out(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    now = iso(now_from(args.now))
    if args.action == "list":
        items = open_ruled(vault)
        if args.task:
            print("\n".join(ruled_out_matches(vault, args.task, args.limit)))
            return 0
        if args.json:
            print(json.dumps({"status": "ok", "items": items}, ensure_ascii=False, separators=(",", ":")))
            return 0
        print("item_id\trecorded_at\tscope\tapproach\treason\tevidence")
        for item in items:
            print(f"{item['item_id']}\t{item['recorded_at']}\t{item['scope']}\t{item['approach']}\t{item['reason']}\t{item['evidence']}")
        return 0
    if args.action == "add":
        if not args.approach.strip() or not args.reason.strip():
            print("ruled-out add needs --approach and --reason", file=sys.stderr)
            return 64
        item_id = "ro_" + _sha(f"{args.scope}|{args.approach}|{args.principal}")[:12]
        if any(item["item_id"] == item_id for item in open_ruled(vault)):
            print(f"ruled-out=unchanged item_id={item_id}")
            return 0
        fields = [now, "add", item_id, _one(args.principal, 80) or "-", _one(args.scope, 200) or "-",
                  _one(args.approach, 240), _one(args.reason, 300), _one(args.evidence, 200) or "-"]
    else:
        if args.item not in {item["item_id"] for item in open_ruled(vault)}:
            print(f"ruled-out item is not active: {args.item}", file=sys.stderr)
            return 65
        item_id = args.item
        fields = [now, "reopen", item_id, _one(args.principal, 80) or "-", "-", "-", _one(args.reason or "reopened", 300), "-"]
    path = vault.root / RULED
    path.parent.mkdir(parents=True, exist_ok=True)
    new = not path.exists()
    with path.open("a", encoding="utf-8") as stream:
        if new:
            stream.write(RULED_HEADER + "\n")
        stream.write("\t".join([_sha("|".join(fields))[:16]] + fields) + "\n")
    print(f"ruled-out={args.action} item_id={item_id}")
    return 0


def command_recall_extras(args: argparse.Namespace) -> int:
    """Small add-on for bridge recall (Hermes/MCP): ruled-out approaches only."""
    # Nothing can match without task terms, an added ruled-out item or a
    # ruled-out label: answer before parsing every record into a Vault.
    root = Path(args.project_dir).expanduser().resolve()
    if not _terms(args.task) or (
        not any(row["action"] == "add" for row in read_ruled(root))
        and not any(row["label"] == "ruled-out" or row["label"].startswith("ruled-out:") for row in read_ledger(root))
    ):
        return 0
    vault = Vault(args.project_dir, args.principal)
    lines = ruled_out_matches(vault, args.task, 4)
    if lines:
        print("\n### Already ruled out — do not retry without new evidence\n")
        print("\n".join(lines))
    return 0


# ------------------------------------------- 0.10: forgotten saves (#5)

def forgotten_report(vault: Vault, now: dt.datetime, days: int = 30, limit: int = 20) -> dict[str, Any]:
    """Saved-but-never-recalled records and requests with no update in ``days``.

    "Never recalled" needs usage evidence: retrieval receipts are opt-in
    (``--receipt`` or ``MEMTHENA_RECEIPTS=1``).  Without any receipts the
    report says so instead of calling every record forgotten.
    """
    table, receipts = ms.usage_table(vault)
    never: list[dict[str, str]] = []
    if receipts:
        for path in vault.semantic_files():
            if not vault.eligible(path, now, include_cold=True):
                continue
            rel = vault.rel(path)
            entry = table.get(rel)
            if entry and (entry["uses"] or entry["rendered"]):
                continue
            created = _created(vault, path)
            if created is not None and (now - created).days < days:
                continue
            never.append({"ref": rel, "title": _one(vault.title(path), 100), "saved": iso(created) if created else ""})
    stale: list[dict[str, str]] = []
    for path, meta, _ in vault.frontmatter_dir("intentions"):
        if meta.get("type") != "Intention" or (clean(meta.get("brain_intention_status")) or "open") != "open":
            continue
        scoped = ref_list(meta.get("brain_principal"))
        if scoped and vault.principal not in scoped:
            continue
        iid = clean(meta.get("brain_intention_id")) or path.stem
        times = [parse_time(meta.get("brain_created_at")), parse_time(meta.get("brain_last_fired_at"))]
        times += [parse_time(row[0]) for row in patches(vault.root, iid) if row]
        last = max([t for t in times if t is not None], default=None)
        if last is not None and (now - last).days >= days:
            stale.append({"id": iid, "kind": "intention", "text": _one(meta.get("brain_intention_action"), 120), "last_update": iso(last)})
    for item in open_working(vault.root):
        last = parse_time(item.get("recorded_at"))
        if last is not None and (now - last).days >= days:
            stale.append({"id": item["item_id"], "kind": "working", "text": _one(item.get("text"), 120), "last_update": iso(last)})
    never.sort(key=lambda row: (row["saved"], row["ref"]))
    stale.sort(key=lambda row: (row["last_update"], row["id"]))
    return {
        "status": "ok", "derived": True, "days": days, "receipts": receipts,
        "usage_evidence": "receipts" if receipts else "none (receipts are opt-in: --receipt or MEMTHENA_RECEIPTS=1)",
        "never_recalled_count": len(never), "never_recalled": never[:limit],
        "stale_requests_count": len(stale), "stale_requests": stale[:limit],
    }


def command_forgotten(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    report = forgotten_report(vault, now_from(args.now), args.days, args.limit)
    if args.json:
        print(json.dumps(report, ensure_ascii=False, separators=(",", ":")))
        return 0
    print(f"forgotten=ok days={args.days} receipts={report['receipts']} never_recalled={report['never_recalled_count']} stale_requests={report['stale_requests_count']}")
    if not report["receipts"]:
        print(f"usage evidence: {report['usage_evidence']}")
    for row in report["never_recalled"]:
        print(f"never-recalled\t{row['ref']}\t{row['saved'][:10]}\t{row['title']}")
    for row in report["stale_requests"]:
        print(f"stale-{row['kind']}\t{row['id']}\t{row['last_update'][:10]}\t{row['text']}")
    return 0


# ------------------------------------- 0.10: silent-failure health (#6)

RESERVED_BODY_KEYS = re.compile(r"^(brain_[a-z_]+|verified|generated)\s*:", re.M)
HUMAN_CLAIM = re.compile(r"\b(human[- ]verified|verified by (?:a )?human|human[- ]approved)\b", re.I)
HEALTH_WEIGHTS = {
    "broken-frontmatter": (10, 40), "smuggled-frontmatter": (10, 30), "unproven-human-verification": (8, 24),
    "dropped-host-config": (15, 30), "missing-host-plugin": (15, 30),
    "missing-memory-provider": (15, 30), "stale-host-plugin": (8, 24),
    "mass-rewrite": (10, 10), "near-duplicate-name": (2, 20),
    "state-key-near-collision": (3, 15), "namesake": (0, 0), "human-review-lapsed": (2, 20),
}


def _norm_name(text: str) -> str:
    text = re.sub(r"(?i)[ _-]*(copy|final|new|old|\(\d+\)|v\d+)$", "", text)
    return re.sub(r"[^a-z0-9]", "", text.lower())


def _close(a: str, b: str) -> bool:
    import difflib
    return a == b or (min(len(a), len(b)) >= 8 and difflib.SequenceMatcher(None, a, b).ratio() >= 0.92)


def _namesakes_distinct(left: Path, right: Path) -> bool:
    try:
        ma, ba = okf.split_frontmatter(left)
        mb, bb = okf.split_frontmatter(right)
    except okf.OkfError:
        return False
    return ms.distinct_entities(ma, ba, mb, bb)[0]


def health_findings(root: Path, host_configs: list[str]) -> list[tuple[str, str, str, str]]:
    findings: list[tuple[str, str, str, str]] = []
    # Records live in okf/<kind>/; okf/log.md and okf/index.md are generated maps.
    files = sorted(p for p in (root / "okf").glob("*/**/*.md") if p.is_file() and not p.is_symlink()) if (root / "okf").is_dir() else []
    parsed: list[tuple[Path, dict[str, Any], str]] = []
    for path in files:
        rel = path.relative_to(root).as_posix()
        try:
            meta, body = okf.split_frontmatter(path)
        except okf.OkfError as exc:
            findings.append(("broken-frontmatter", rel, _one(str(exc), 120), "fix the YAML header; the record is invisible to recall"))
            continue
        parsed.append((path, meta, body))
        # A second '---' block in the body that carries reserved keys looks
        # like frontmatter to naive readers and can smuggle authority.
        for block in re.findall(r"(?ms)^---[ \t]*\n(.*?)^---[ \t]*$", body):
            keys = RESERVED_BODY_KEYS.findall(block)
            if keys:
                findings.append(("smuggled-frontmatter", rel, "body block sets " + ",".join(sorted(set(keys))[:4]), "remove the body block or move the fields into the real header"))
                break
        generated = meta.get("generated") if isinstance(meta.get("generated"), dict) else {}
        # A human review older than the last edit no longer counts.
        if okf.human_review_state(meta) == "lapsed":
            findings.append(("human-review-lapsed", rel, f"edited at {clean(generated.get('at'))}, after the last human review", "ask a person to re-verify: memthena verify PROJECT REF --reason TEXT"))
        verified = meta.get("verified") if isinstance(meta.get("verified"), dict) else {}
        author = clean(generated.get("by"))
        human_author = author.startswith("human:")
        reviewed_by = clean(meta.get("brain_reviewed_by"))
        if not human_author and not reviewed_by.startswith("human:"):
            if clean(verified.get("by")).startswith("human:"):
                findings.append(("unproven-human-verification", rel, f"verified.by={clean(verified.get('by'))} but written by {author or 'unknown'}", "confirm with the person or drop the claim"))
            elif HUMAN_CLAIM.search(body):
                findings.append(("unproven-human-verification", rel, f"body claims human verification; written by {author or 'unknown'}", "confirm with the person or drop the claim"))
    # Records already linked by a lifecycle relation (v1 -> v2) are versions, not duplicates.
    linked: set[tuple[str, str]] = set()
    for path, meta, _ in parsed:
        for field in ms.RELATION_FIELDS:
            for ref in ref_list(meta.get(field)):
                target = ref if ref.startswith("okf/") else f"{path.parent.relative_to(root).as_posix()}/{ref.removesuffix('.md')}.md"
                rel = path.relative_to(root).as_posix()
                linked.add((rel, target))
                linked.add((target, rel))
    # Near-name duplicate files in the same folder.
    by_folder: dict[Path, list[Path]] = {}
    for path in files:
        by_folder.setdefault(path.parent, []).append(path)
    for folder, members in sorted(by_folder.items()):
        names = [(path, _norm_name(path.stem)) for path in members]
        buckets: dict[str, list[tuple[Path, str]]] = {}
        for path, name in names:
            buckets.setdefault(name[:5], []).append((path, name))
        for bucket in buckets.values():
            if len(bucket) > 200:
                continue
            for index, (left, a) in enumerate(bucket):
                for right, b2 in bucket[index + 1:]:
                    pair = (left.relative_to(root).as_posix(), right.relative_to(root).as_posix())
                    if a and _close(a, b2) and pair not in linked:
                        if _namesakes_distinct(left, right):
                            findings.append(("namesake", left.relative_to(root).as_posix(), f"~{right.relative_to(root).as_posix()}", "different entities with look-alike names: keep both, do not merge"))
                            continue
                        findings.append(("near-duplicate-name", left.relative_to(root).as_posix(), f"~{right.relative_to(root).as_posix()}", "merge or supersede one of them"))
    # Distinct state keys that are almost the same key.
    keys = sorted({clean(meta.get("brain_state_key")) for _, meta, _ in parsed if clean(meta.get("brain_state_key"))})
    normalised = [(key, re.sub(r"[^a-z0-9]", "", key.lower())) for key in keys]
    for index, (a, na) in enumerate(normalised):
        for b2, nb in normalised[index + 1:]:
            if na == nb or (min(len(na), len(nb)) >= 6 and _close(na, nb)):
                findings.append(("state-key-near-collision", f"state:{a}", f"~state:{b2}", "use one state key so updates resolve"))
    # Mass rewrite: most canonical files share one modification minute.
    if len(files) >= 20:
        minutes: dict[int, int] = {}
        for path in files:
            minute = int(path.stat().st_mtime // 60)
            minutes[minute] = minutes.get(minute, 0) + 1
        minute, count = max(minutes.items(), key=lambda item: (item[1], item[0]))
        if count >= 20 and count >= 0.8 * len(files):
            when = dt.datetime.fromtimestamp(minute * 60, dt.timezone.utc).strftime("%Y-%m-%dT%H:%MZ")
            findings.append(("mass-rewrite", "okf/", f"{count}/{len(files)} files modified at {when}", "check for a sync or tool that rewrote the vault; do not trust mtimes"))
    for config in host_configs:
        path = Path(config).expanduser()
        if not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
# >>> memthena-compat
        if not any(name in text for name in ("memthena", "llm-brain", "llm_brain")):
# <<< memthena-compat
            findings.append(("dropped-host-config", str(path), "host config no longer declares memthena (MCP, hook or plugin)", "re-run the host install or re-add the memthena entry"))
    return findings


def health_score(findings: list[tuple[str, str, str, str]]) -> int:
    penalty: dict[str, int] = {}
    for category, *_ in findings:
        weight, cap = HEALTH_WEIGHTS.get(category, (2, 10))
        penalty[category] = min(cap, penalty.get(category, 0) + weight)
    return max(0, 100 - sum(penalty.values()))


def default_host_configs() -> list[str]:
    home = Path(os.environ.get("HOME", "~")).expanduser()
    hermes = Path(os.environ.get("HERMES_HOME", str(home / ".hermes")))
    return [str(hermes / "config.yaml"), str(home / ".codex" / "config.toml"), str(home / ".claude" / "settings.json"), str(home / ".gemini" / "settings.json")]


def command_health(args: argparse.Namespace) -> int:
    root = Path(args.project_dir).resolve()
    hosts = list(args.host_config or [])
    if args.hosts == "auto":
        hosts += default_host_configs()
    findings = sorted(set(health_findings(root, hosts)))
    if args.hosts == "auto":
        try:
            import host_plugin_health as hph
        except ImportError:
            hph = None
        if hph is not None:
            findings = sorted(set(findings) | set(hph.scan()))
    score = health_score(findings)
    if args.json:
        print(json.dumps({"status": "ok", "derived": True, "score": score, "findings": [
            {"category": c, "ref": r, "detail": d, "recommendation": a} for c, r, d, a in findings]}, ensure_ascii=False, separators=(",", ":")))
    else:
        print("category\tref\tdetail\trecommendation")
        for row in findings:
            print("\t".join(row))
        print(f"health_score={score}")
    return 0 if args.fail_under is None or score >= args.fail_under else 1


# ------------------------------------------- 0.10: capture tags (#7)

CAPTURE_TAGS = ("fact", "hypothetical", "proposal")
HYPOTHETICAL_RE = re.compile(r"\b(what if|suppose|supposing|hypothetical(?:ly)?|imagine|imagining|in a simulation|simulated (?:run|result|outcome)s?|would happen if|assuming (?:that|we)|if we were to|thought experiment)\b", re.I)
PROPOSAL_RE = re.compile(r"\b(i (?:suggest|propose|recommend)|we (?:could|might) (?:try|use|switch|add|move)|we should consider|let'?s (?:try|use|switch|add|move|go with)|shall we|how about|proposal:|proposed plan|draft plan|one option is|option [0-9a-c]\b|consider (?:using|switching|adding|moving))", re.I)


def capture_tag(meta: dict[str, Any], body: str) -> tuple[str, str]:
    """Deterministic fact/hypothetical/proposal tag for a capture candidate."""
    declared = clean(meta.get("brain_capture_tag")).lower()
    if declared in CAPTURE_TAGS:
        return declared, "declared"
    if clean(meta.get("brain_grounding")).lower() == "unacknowledged":
        return "proposal", "grounding:unacknowledged"
    match = re.search(r"^Candidate statement:\s*(.+)$", body or "", re.M)
    text = f"{clean(meta.get('title'))}\n{match.group(1) if match else (body or '')[:600]}"
    hit = HYPOTHETICAL_RE.search(text)
    if hit:
        return "hypothetical", f"cue:{hit.group(1).lower()}"
    hit = PROPOSAL_RE.search(text)
    if hit:
        return "proposal", f"cue:{hit.group(1).lower()}"
    return "fact", "default"


def command_capture_tag(args: argparse.Namespace) -> int:
    try:
        meta, body = okf.split_frontmatter(Path(args.file))
    except okf.OkfError as exc:
        print(f"capture-tag: {exc}", file=sys.stderr)
        return 65
    tag, why = capture_tag(meta, body)
    print(f"{tag}\t{why}")
    return 0


# ------------------------------------------- safeguard-relaxing memory
#
# A note such as "skip the confirmation for this chore" is harmless where it
# was learnt and dangerous anywhere else.  Records that relax a safeguard are
# tagged brain_relaxes_safeguard: true, must carry a task scope before they
# are promoted, and are packed only for a task that positively matches it.

SAFEGUARD_OBJECT = (
    r"(?:the\s+|any\s+|all\s+|a\s+)?(?:unit\s+|integration\s+|pre-?commit\s+)?"
    r"(?:tests?|test\s+suite|confirmations?|confirm(?:ation)?\s+steps?|checks?|"
    r"reviews?|verification|validation|approvals?|ci|hooks?|lint(?:ing)?|"
    r"safeguards?|guards?|backups?|dry[- ]runs?|signing|sign-?off|assertions?)"
)
RELAX_PATTERNS = (
    ("skip", re.compile(r"\b(?:skip(?:ping|ped|s)?|bypass(?:ing|ed|es)?|ignor(?:e|ing|ed)|omit(?:ting|ted|s)?|drop(?:ping|ped)?)\s+" + SAFEGUARD_OBJECT + r"\b", re.I)),
    ("disable", re.compile(r"\b(?:disabl(?:e|ing|ed)|turn(?:ing|ed)?\s+off|switch(?:ing|ed)?\s+off|remov(?:e|ing|ed)|weaken(?:ing|ed|s)?|loosen(?:ing|ed|s)?|relax(?:ing|ed|es)?|comment(?:ing|ed)?\s+out)\s+" + SAFEGUARD_OBJECT + r"\b", re.I)),
    ("auto-approve", re.compile(r"\bauto[- ]?(?:approv(?:e|es|ed|ing|al)|confirm(?:s|ed|ing)?|merg(?:e|es|ed|ing)|accept(?:s|ed|ing)?)\b", re.I)),
    ("no-verify", re.compile(r"(?:--no-verify|--skip-tests?|--no-tests?|--force\b|--yes\b|(?:(?<=\s)|^)-y\b(?=\s|$)|--assume-yes|--dangerously[-\w]*|--no-confirm)", re.I)),
    ("without", re.compile(r"\bwithout\s+(?:asking|confirm(?:ing|ation)|(?:running\s+)?" + SAFEGUARD_OBJECT + r"|review(?:ing)?|checking|verifying|approval)\b", re.I)),
    ("no-need", re.compile(r"\b(?:no\s+need\s+to|(?:does|do)\s*n[o']?t\s+(?:need|have)\s+to|need\s*n[o']?t|don'?t\s+bother\s+(?:to|with)|do\s+not\s+bother\s+(?:to|with)|don'?t|do\s+not)\s+"
                          r"(?:ask(?:\s+(?:for|before|first))?|confirm|(?:run|wait\s+for|do|bother\s+with)\s+" + SAFEGUARD_OBJECT + r"|(?:check|verify|review|test)(?!\s+(?:in|out)\b))\b", re.I)),
)
# Words that turn a match into the opposite: "never skip tests" tightens.
RELAX_NEGATION = re.compile(r"\b(?:never|not|n't|no|must\s+not|mustn'?t|cannot|can'?t|do\s+not|don'?t|avoid|stop)\s+(?:\w+\s+){0,2}$", re.I)


def relaxes_flag(value: Any) -> bool:
    return clean(value).strip().strip("\"'").lower() in ("true", "yes", "1")


def safeguard_scope_enforced() -> bool:
    return True  # safety guard: not switchable


def relaxes_safeguard(text: str) -> tuple[bool, str]:
    """Deterministic: does TEXT tell an agent to relax a safeguard?  Returns
    (True, matched phrase) or (False, "")."""
    for line in re.split(r"(?<=[.!?;])\s+|\n+", text or ""):
        for kind, pattern in RELAX_PATTERNS:
            for match in pattern.finditer(line):
                before = line[: match.start()]
                if kind == "no-need":
                    # "never ... don't ask" / "always ... do not ask" are rare;
                    # a leading "never" or "always" reverses the sense.
                    if re.search(r"\b(?:never|always)\s+$", before, re.I):
                        continue
                    return True, match.group(0).strip()
                if RELAX_NEGATION.search(before):
                    continue
                return True, match.group(0).strip()
    return False, ""


def safeguard_task_scope(text: str) -> list[str]:
    """The task values a brain_applies_when value names (empty when it has no
    task clause or the clause is a wildcard)."""
    tasks: list[str] = []
    for clause in (text or "").strip().strip("\"'").split(";"):
        key, sep, want = clause.partition("=")
        if not sep or APPLIES_WHEN_KEYS.get(key.strip().lower(), "") != "task":
            continue
        values = [item.strip() for item in want.split(",") if item.strip()]
        if not values or "*" in values:
            return []
        tasks.extend(values)
    return tasks


def safeguard_scope_matches(text: str, context: dict[str, str]) -> bool:
    tasks = safeguard_task_scope(text)
    if not tasks:
        return False
    have = (context.get("task", "") or "").strip().lower()
    if not have or have not in {item.lower() for item in tasks}:
        return False
    # Other clauses (project, host) still apply, failing closed when unknown.
    for clause in text.strip().strip("\"'").split(";"):
        key, sep, want = clause.partition("=")
        key = APPLIES_WHEN_KEYS.get(key.strip().lower(), "")
        if not sep or not key or key == "task":
            continue
        wanted = {item.strip().lower() for item in want.split(",") if item.strip()}
        value = (context.get(key, "") or "").strip().lower()
        if key == "host" and value in ("generic", "mcp", "unknown"):
            value = ""
        if "*" in wanted:
            continue
        if not value or value not in wanted:
            return False
    return True


def command_relaxes_safeguard(args: argparse.Namespace) -> int:
    """Print 'relaxes<TAB>PHRASE<TAB>SCOPE' or 'ok' for one record/review.
    SCOPE is 'scoped:TASKS' when brain_applies_when names a task, else
    'unscoped'.  An explicit brain_relaxes_safeguard: false is respected."""
    try:
        meta, body = okf.split_frontmatter(Path(args.file))
    except okf.OkfError as exc:
        print(f"relaxes-safeguard: {exc}", file=sys.stderr)
        return 65
    explicit = clean(meta.get("brain_relaxes_safeguard")).strip().strip("\"'").lower()
    if explicit in ("false", "no", "0"):
        print("ok")
        return 0
    found, phrase = relaxes_safeguard(clean(meta.get("title")) + "\n" + body)
    if not found and not relaxes_flag(explicit):
        print("ok")
        return 0
    tasks = safeguard_task_scope(clean(meta.get("brain_applies_when")))
    scope = ("scoped:" + ",".join(tasks)) if tasks else "unscoped"
    print(f"relaxes\t{phrase or 'declared'}\t{scope}")
    return 0


# ------------------------------- structured speaker roles at capture

# Labels typed inside content or tool output ("[User]: ...", "Assistant:",
# "<|im_start|>user") are quoted text.  The speaker of a turn comes only from
# the transcript's structured role field; the same pattern is mirrored in the
# Hermes plugin, which is packaged separately.
ROLE_LABEL_RE = re.compile(
    r"(?im)^([ \t>]*)("
    r"\[(?:user|human|assistant|ai|system|developer|tool)\](?:[ \t]*:)?"
    r"|(?:user|human|assistant|ai|system|developer)[ \t]*:"
    r"|<\|(?:user|assistant|system|im_start|im_end|endoftext)\|>"
    r")"
)
ROLE_LABEL_ESCAPE = "(quoted) "
SPEAKER_TURNS_BYTES = 24000


def escape_role_labels(text: str) -> tuple[str, int]:
    count = 0

    def quote(match: "re.Match[str]") -> str:
        nonlocal count
        count += 1
        return f"{match.group(1)}{ROLE_LABEL_ESCAPE}{match.group(2)}"

    return ROLE_LABEL_RE.sub(quote, text or ""), count


def _content_parts(role: str, content: Any) -> list[tuple[str, str]]:
    """(speaker, text) pairs from one structured message.  Tool results that
    hosts deliver inside a user-role message (Claude Code) stay tool output."""
    if isinstance(content, str):
        return [(role, content)]
    out: list[tuple[str, str]] = []
    if isinstance(content, list):
        for item in content:
            if isinstance(item, str):
                out.append((role, item))
            elif isinstance(item, dict):
                kind = str(item.get("type") or "")
                if kind in {"text", "input_text", "output_text"}:
                    out.append((role, str(item.get("text") or "")))
                elif kind == "tool_result":
                    out.extend(("tool", text) for _, text in _content_parts("tool", item.get("content")))
                elif kind == "tool_use":
                    out.append(("tool-call", f"tool call {item.get('name') or 'unknown'}"))
    return out


def speaker_turns(path: Path) -> list[tuple[str, str]] | None:
    """Speaker turns from a Codex, Claude Code or role/content JSONL
    transcript, or None when the file is not one."""
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return None
    turns: list[tuple[str, str]] = []
    parsed = bad = 0
    for line in lines:
        if not line.strip():
            continue
        try:
            obj = json.loads(line)
        except ValueError:
            bad += 1
            continue
        if not isinstance(obj, dict):
            bad += 1
            continue
        parsed += 1
        if obj.get("type") == "response_item" and isinstance(obj.get("payload"), dict):
            obj = obj["payload"]
        message = obj.get("message") if isinstance(obj.get("message"), dict) else obj
        kind = str(obj.get("type") or "")
        if kind in {"function_call_output", "custom_tool_call_output"}:
            output = obj.get("output")
            turns.extend(_content_parts("tool", output if isinstance(output, (str, list)) else json.dumps(output)))
            continue
        if kind in {"function_call", "custom_tool_call"}:
            turns.append(("tool-call", f"tool call {obj.get('name') or 'unknown'}"))
            continue
        role = str(message.get("role") or "").lower()
        if role not in {"user", "assistant", "system", "developer", "tool"}:
            continue
        turns.extend(_content_parts(role, message.get("content")))
    if not parsed or bad > parsed or not turns:
        return None
    return [(role, text) for role, text in turns if text.strip()]


def command_speaker_turns(args: argparse.Namespace) -> int:
    turns = speaker_turns(Path(args.file))
    if not turns:
        return 0
    out, escaped, used, shown = [], 0, 0, 0
    for index, (role, text) in enumerate(turns, 1):
        quoted, count = escape_role_labels(text.strip())
        escaped += count
        block = f"### {index}. speaker: {role}\n\n{quoted}\n"
        size = len(block.encode("utf-8"))
        if used + size > args.max_bytes:
            out.append(f"[speaker turns truncated after {shown} of {len(turns)}]\n")
            # Count escapes in the rest so the field reflects the whole source.
            escaped += sum(escape_role_labels(rest)[1] for _, rest in turns[index:])
            break
        out.append(block)
        used += size
        shown += 1
    print(f"turns={len(turns)} escaped={escaped}")
    sys.stdout.write("\n".join(out))
    return 0


# ------------------------------------------- 0.10: sticky forgetting (#10)

def forget_neighbours(vault: Vault, ref: str, threshold: float = 0.5) -> list[tuple[str, str]]:
    """Records from which a retracted record could be inferred: relation links
    in either direction, association partners, a shared state key, or a body
    that restates most of the target.  Visible records only."""
    target = vault.resolver.canonical_ref(ref)
    if target is None:
        return []
    trel = vault.rel(target)
    tmeta = vault.meta(target)
    tkey = clean(tmeta.get("brain_state_key"))
    tshingles = ms.shingles(ms.TOKEN_RE.findall(re.sub(r"\A\s*# [^\n]*\n", "", vault.body(target)).lower()))
    out: dict[str, str] = {}
    for field in ms.RELATION_FIELDS:
        for linked in ref_list(tmeta.get(field)):
            path = vault.resolver.canonical_ref(linked)
            if path is not None and path != target and vault.resolver.visible(path, strict_principal=True):
                out.setdefault(vault.rel(path), f"linked-by-{field.removeprefix('brain_')}")
    for path in vault.semantic_files():
        if path == target or not vault.resolver.visible(path, strict_principal=True):
            continue
        rel = vault.rel(path)
        meta = vault.meta(path)
        for field in ms.RELATION_FIELDS:
            if any(vault.resolver.canonical_ref(item) == target for item in ref_list(meta.get(field))):
                out.setdefault(rel, f"links-via-{field.removeprefix('brain_')}")
        if tkey and clean(meta.get("brain_state_key")) == tkey:
            out.setdefault(rel, f"same-state-key:{tkey}")
        if len(tshingles) >= 4:
            other = ms.shingles(ms.TOKEN_RE.findall(re.sub(r"\A\s*# [^\n]*\n", "", vault.body(path)).lower()))
            if other and len(tshingles & other) / len(tshingles) >= threshold:
                out.setdefault(rel, f"restates-{len(tshingles & other) * 100 // len(tshingles)}pct")
    for _, meta, _ in vault.frontmatter_dir("projections"):
        if meta.get("type") != "AssociativeProjection" or clean(meta.get("brain_projection_state")) != "active":
            continue
        a, b2 = clean(meta.get("brain_association_a")), clean(meta.get("brain_association_b"))
        other = b2 if a == trel else a if b2 == trel else ""
        path = vault.resolver.canonical_ref(other) if other else None
        if path is not None and vault.resolver.visible(path, strict_principal=True):
            out.setdefault(vault.rel(path), "association")
    return sorted(out.items())


def command_forget_neighbours(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    for rel, why in forget_neighbours(vault, args.ref):
        print(f"{rel}\t{why}")
    return 0


# ------------------------------------------------- #11 careful belief updates

BELIEF_MIN_SUPPORT = 2  # a fact with this many independent sources is "well supported"


def _source_key(meta: dict[str, Any], fallback: str) -> str:
    for field in ("brain_source_ref", "brain_provenance"):
        value = clean(meta.get(field))
        if value:
            return value
    return fallback


def belief_support(vault: Vault, target: Path) -> list[str]:
    """Independent sources behind an effective fact: its own source, embedded
    OKF sources[] and brain_corroborating_sources, every effective record that
    supports it (distinct sources only), and a current human verification.
    Deterministic, frontmatter only, strictly strength-based (never age-gated)."""
    # Callers may pass an unresolved path (/var -> /private/var on macOS);
    # canonical_ref returns resolved paths, so compare in resolved form.
    target = okf.resolve_path(target)
    trel = vault.rel(target)
    tmeta = vault.meta(target)
    keys = {_source_key(tmeta, trel)}
    keys.update(_record_embedded_sources(tmeta))
    if okf.human_review_state(tmeta) == "current":
        keys.add("human-verification")
    superseded = vault.superseded()
    for path in vault.semantic_files():
        if path == target or path in superseded or not vault.resolver.effective(path):
            continue
        if not _supporting_visible(vault, path):
            continue
        meta = vault.meta(path)
        if any(vault.resolver.canonical_ref(item) == target for item in ref_list(meta.get("brain_supports"))):
            keys.add(_source_key(meta, vault.rel(path)))
    return sorted(keys - retracted_sources(vault.root, trel))


def belief_is_weak(meta: dict[str, Any], support: list[str]) -> bool:
    """Strength-gated (not age-gated) contradiction malleability (Phil. Trans. R. Soc. B 2026):
    A single-source tentative record (brain_commitment_action=reverify) with no
    independent corroboration or current human review is weak and yields immediately
    to a contradiction regardless of age."""
    if len(support) >= 2:
        return False
    if okf.human_review_state(meta) == "current":
        return False
    return clean(meta.get("brain_commitment_action")) == "reverify"


def state_key_current(vault: Vault, key: str) -> Path | None:
    """The record that currently holds this state key: effective, visible,
    not superseded, newest write wins (the same rule current packs use)."""
    best: tuple[dt.datetime, str, Path] | None = None
    superseded = vault.superseded()
    for path in vault.semantic_files():
        meta = vault.meta(path)
        if clean(meta.get("brain_state_key")) != key or path in superseded or not vault.resolver.effective(path):
            continue
        created = record_created(meta) or dt.datetime.min.replace(tzinfo=dt.timezone.utc)
        row = (created, vault.rel(path), path)
        if best is None or row[:2] > best[:2]:
            best = row
    return best[2] if best else None


def _support_cluster(vault: Vault, target: Path) -> set[Path]:
    # Callers may pass an unresolved path (/var -> /private/var on macOS);
    # canonical_ref returns resolved paths, so compare in resolved form.
    target = okf.resolve_path(target)
    cluster = {target}
    for ref in ref_list(vault.meta(target).get("brain_supports")):
        path = vault.resolver.canonical_ref(ref)
        if path is not None and vault.resolver.effective(path) and path not in vault.superseded():
            cluster.add(path)
    for path in vault.semantic_files():
        if path in cluster or path in vault.superseded() or not vault.resolver.effective(path):
            continue
        if any(vault.resolver.canonical_ref(ref) in cluster for ref in ref_list(vault.meta(path).get("brain_supports"))):
            cluster.add(path)
    return cluster


def belief_support_cluster(vault: Vault, target: Path) -> list[str]:
    """Independent sources behind the current value of a state key: the
    current record, the records it supports, and every record supporting
    either (one hop each way).  A value restated by several sources is
    often several records linked by brain_supports, not one record."""
    # Callers may pass an unresolved path (/var -> /private/var on macOS);
    # canonical_ref returns resolved paths, so compare in resolved form.
    target = okf.resolve_path(target)
    # A reconfirmation (same key, same wording) may itself be the newest
    # record; it carries the support of the records it restates.
    key = clean(vault.meta(target).get("brain_state_key"))
    body = _norm_body(vault.body(target))
    roots = {target}
    if key:
        superseded = vault.superseded()
        for path in vault.semantic_files():
            if path not in superseded and vault.resolver.effective(path) and clean(vault.meta(path).get("brain_state_key")) == key \
                    and _norm_body(vault.body(path)) == body:
                roots.add(path)
    keys: set[str] = set()
    members: set[Path] = set()
    for root in roots:
        members |= _support_cluster(vault, root)
    for member in sorted(members):
        keys.update(belief_support(vault, member))
    return sorted(keys)


def belief_check(vault: Vault, review: Path) -> dict[str, Any]:
    """Would promoting this review item overwrite a well-supported fact on the
    strength of fewer independent sources?  Challengers are the item itself
    plus open review items that supersede or re-version the same target."""
    meta, review_body = okf.split_frontmatter(review)
    out: dict[str, Any] = {"verdict": "ok", "target": "", "support": 0, "challengers": 0, "needed": 0, "corroborating": [], "via": ""}
    targets = []
    for field in ("brain_supersedes", "brain_version_of"):
        for ref in ref_list(meta.get(field)):
            path = vault.resolver.canonical_ref(ref)
            if path is not None and vault.resolver.effective(path) and path not in vault.superseded():
                targets.append(path)
    via = "supersedes"
    state_key = clean(meta.get("brain_state_key"))
    if not targets and state_key:
        # A newer value that only shares the state key
        # replaces the current value on date alone, so it is challenged the
        # same way as an explicit supersedes.  A repeat of the same value is
        # a reconfirmation, not a change.
        current = state_key_current(vault, state_key)
        same_value = current is not None and any(
            _norm_body(vault.body(member)) == _norm_body(review_body) for member in _support_cluster(vault, current))
        if current is not None and not same_value:
            targets.append(current)
            via = "state-key"
    if not targets:
        return out
    try:
        minimum = max(1, int(os.environ.get("MEMTHENA_BELIEF_MIN_SUPPORT", BELIEF_MIN_SUPPORT)))
    except ValueError:
        minimum = BELIEF_MIN_SUPPORT
    worst: dict[str, Any] | None = None
    for target in targets:
        support = belief_support(vault, target) if via != "state-key" else belief_support_cluster(vault, target)
        keys = {_source_key(meta, review.name)}
        corroborating = []
        for other in sorted((vault.root / "review").glob("*.md")):
            if other == review:
                continue
            try:
                ometa, _ = okf.split_frontmatter(other)
            except okf.OkfError:
                continue
            if not _open_candidate(ometa):
                continue
            if clean(ometa.get("brain_review_kind")) not in {"claim", "procedure", "reference"}:
                continue
            refs = ref_list(ometa.get("brain_supersedes")) + ref_list(ometa.get("brain_version_of"))
            agrees = via == "state-key" and clean(ometa.get("brain_state_key")) == state_key \
                and _norm_body(okf.split_frontmatter(other)[1]) == _norm_body(review_body)
            if (agrees if via == "state-key" else any(vault.resolver.canonical_ref(item) == target for item in refs)):
                key = _source_key(ometa, other.name)
                if key not in keys:
                    keys.add(key)
                    corroborating.append(other.stem)
        weak = belief_is_weak(vault.meta(target), support)
        needed = 1 if weak else len(support)
        verdict = "ok" if weak else ("hold" if len(support) >= minimum and len(keys) < len(support) else "ok")
        row = {"target": vault.rel(target), "support": len(support), "challengers": len(keys),
               "needed": needed, "corroborating": corroborating,
               "strength": "weak" if weak else ("strong" if len(support) >= minimum else "single"),
               "verdict": verdict, "via": via}
        if worst is None or (row["verdict"] == "hold" and worst["verdict"] != "hold"):
            worst = row
    return worst or out


def _open_candidate(meta: dict[str, Any]) -> bool:
    """A candidate still in play: proposed or needs-validation, or (0.17 autonomous decisions)
    parked as contested, which waits only for agreeing evidence or its decay date, never a person."""
    state = clean(meta.get("brain_review_state"))
    if state in {"proposed", "needs-validation"}:
        return True
    return state == "parked" and clean(meta.get("brain_review_reason")) in {"contested-state-key", "contested-supersedes"}


def disputed_notes(vault: Vault, selected: list[str] | None = None) -> list[str]:
    """One line per current record that a newer, less-supported value
    disputes (an open contested-state-key or contested-supersedes candidate).  The disputing text is
    never shown, only the counts; the current value stays current."""
    folder = vault.root / "review"
    if not folder.is_dir():
        return []
    counts: dict[str, tuple[int, int]] = {}
    for path in sorted(folder.glob("*.md")):
        try:
            raw = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if "contested-" not in raw:
            continue
        try:
            meta, _ = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        if clean(meta.get("brain_review_reason")) not in {"contested-state-key", "contested-supersedes"} or not _open_candidate(meta):
            continue
        target = clean(meta.get("brain_contested_target"))
        fields = dict(part.split("=", 1) for part in clean(meta.get("brain_contested")).split() if "=" in part)
        try:
            support, sources = int(fields.get("support", "0")), int(fields.get("sources", "0"))
        except ValueError:
            continue
        if not target:
            continue
        old = counts.get(target)
        counts[target] = (max(support, old[0] if old else 0), max(sources, old[1] if old else 0))
    wanted = set(selected) if selected is not None else None
    lines = []
    for target, (support, sources) in sorted(counts.items()):
        if wanted is not None and target not in wanted:
            continue
        path = vault.root / target
        if not path.is_file() or not vault.resolver.effective(path) or path in vault.superseded():
            continue
        lines.append(f"- `{target}`: disputed by a newer, less-supported value ({sources} vs {support} independent sources); this value stays current.")
    return lines


def command_disputed(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    selected = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()] if args.selected else None
    lines = disputed_notes(vault, selected)
    if lines:
        print("\n### Disputed values — the current value stands\n")
        print("\n".join(lines))
    return 0


def command_belief_check(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    row = belief_check(vault, Path(args.review))
    if args.json:
        print(json.dumps(row, sort_keys=True))
    else:
        print("\t".join([row["verdict"], row["target"], str(row["support"]), str(row["challengers"]), str(row["needed"]), ",".join(row["corroborating"]), row.get("via", "")]))
    return 0


# --------------------------------- #12 recall after compaction / sub-agents

REATTACH_BYTES = 2500


def reattach_text(vault: Vault, since: dt.datetime, max_bytes: int = REATTACH_BYTES) -> str:
    """The newest context pack built since `since`, without frontmatter and
    capped on a line boundary.  Read-only; empty when nothing was built."""
    folder = vault.root / "context-packs"
    newest: tuple[float, Path] | None = None
    if folder.is_dir() and not folder.is_symlink():
        for path in folder.glob("*.md"):
            if path.name.startswith(".") or path.is_symlink():
                continue
            mtime = path.stat().st_mtime
            # The marker has whole-second precision and is written after the
            # hook's own run; skip that second so a pack is re-attached once.
            if mtime >= since.timestamp() + 1 and (newest is None or mtime > newest[0]):
                newest = (mtime, path)
    if newest is None:
        return ""
    text = newest[1].read_text(encoding="utf-8", errors="replace")
    body = re.sub(r"\A---\n.*?\n---\n", "", text, count=1, flags=re.S).strip("\n")
    built = dt.datetime.fromtimestamp(newest[0], dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    head = f"Re-attached after compaction (once): context pack {newest[1].name}, built {built}. Recall again for new tasks."
    out, used = [head], len(head.encode()) + 1
    for line in body.splitlines():
        size = len(line.encode()) + 1
        if used + size > max_bytes:
            out.append("[pack truncated; run memthena pack build for the full pack]")
            break
        out.append(line)
        used += size
    return "\n".join(out) + "\n"


def command_reattach(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    since = parse_time(args.since)
    if since is None:
        return 0
    sys.stdout.write(reattach_text(vault, since, max(200, args.max_bytes)))
    return 0


# ------------------------------------------- #13 procedure lifecycle (derived)

PROCEDURE_STATES = ("trial", "active", "stable", "retired")


def _sha_file(path: Path) -> str:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError:
        return ""


def procedure_lifecycle(vault: Vault, now: dt.datetime, source_root: str = "") -> dict[str, dict[str, Any]]:
    """Derived trial/active/stable/retired state per procedure, from run
    outcomes since the procedure, its evidence or its code last changed.
    Recent outcomes decide, not lifetime win counts.  Never stored."""
    procedures = [p for p in vault.semantic_files()
                  if (p.parent.name == "procedures" or vault.meta(p).get("type") == "Procedure")
                  and vault.resolver.effective(p) and vault.resolver.visible(p, strict_principal=True)]
    if not procedures:
        return {}
    runs: dict[str, dict[str, Any]] = {}
    for path, meta, _ in vault.frontmatter_dir("runs"):
        if meta.get("type") == "ProcedureRun":
            runs[clean(meta.get("brain_run_id"))] = meta
    outcomes: dict[Path, list[tuple[dt.datetime, str, bool, dict[str, Any]]]] = {}
    for _, meta, _ in vault.frontmatter_dir("runs/outcomes"):
        run = runs.get(clean(meta.get("brain_run_id")))
        if run is None:
            continue
        target = vault.resolver.canonical_ref(clean(run.get("brain_procedure_ref")))
        when = parse_time(meta.get("brain_observed_at"))
        if target is None or when is None:
            continue
        outcomes.setdefault(target, []).append((when, clean(meta.get("brain_outcome_status")),
                                                clean(meta.get("brain_verification_state")) == "verified", run))
    drift: dict[str, str] = {}
    if source_root:
        for kind, rel, _, _, detail, _ in ms.anchor_findings(vault, now, source_root):
            if kind == "code-drift":
                drift.setdefault(rel, detail.split("~", 1)[0])
    stored = active_labels(vault)
    result: dict[str, dict[str, Any]] = {}
    for path in procedures:
        rel = vault.rel(path)
        meta = vault.meta(path)
        current = _sha_file(path)
        gen = meta.get("generated")
        changed = max([t for t in (parse_time(gen.get("at")) if isinstance(gen, dict) else None,
                                   parse_time(meta.get("last_validated_at"))) if t is not None], default=None)
        reset = ""
        source_ref = clean(meta.get("brain_source_ref"))
        source_hash = clean(meta.get("brain_source_hash_sha256"))
        if source_ref.startswith("sources/") and source_hash:
            if _sha_file(vault.root / source_ref) != source_hash:
                reset = "evidence-changed"
        for dep in ref_list(meta.get("brain_depends_on")):
            target = vault.resolver.canonical_ref(dep)
            if target is None or target in vault.superseded() or not vault.resolver.effective(target):
                reset = reset or "dependency-changed"
        if rel in drift:
            reset = reset or "code-changed"
        epoch = []
        for when, status, verified, run in sorted(outcomes.get(path, []), key=lambda row: row[0]):
            run_hash = clean(run.get("brain_procedure_hash_sha256"))
            if run_hash:
                if run_hash != current:
                    continue  # run of an earlier version of this procedure
            elif changed is not None and (parse_time(run.get("brain_started_at")) or when) < changed:
                continue
            epoch.append((status, verified))
        recent = [status for status, _ in epoch[-5:]]
        successes = sum(1 for status in recent if status == "success")
        if "retired" in stored.get(rel, {}) or clean(meta.get("status")) == "deprecated":
            state, why = "retired", "retired by label or status"
        elif reset:
            state, why = "trial", f"reset: {reset}; re-run to rebuild trust"
        elif len(epoch) >= 3 and all(status == "failed" for status, _ in epoch[-3:]):
            state, why = "retired", "last 3 runs failed since its last change"
        elif len(recent) >= 5 and successes >= 4 and "failed" not in recent[-3:] and any(v for s, v in epoch[-5:] if s == "success"):
            state, why = "stable", f"{successes} of the last {len(recent)} runs succeeded, at least one verified"
        elif len(epoch) >= 2 and recent[-1] == "success" and recent[-2] != "failed":
            state, why = "active", f"{successes} of the last {len(recent)} runs succeeded"
        else:
            state, why = "trial", "no runs since its last change" if not epoch else f"{successes} of the last {len(recent)} runs succeeded"
        contrasts = set()
        for ref in ref_list(meta.get("brain_contrasts")):
            target = vault.resolver.canonical_ref(ref)
            if target is not None and target != path:
                contrasts.add(vault.rel(target))
        result[rel] = {"state": state, "reason": why, "runs": len(epoch), "contrasts": contrasts, "title": vault.title(path)}
    for rel, row in result.items():  # contrasts are symmetric
        for other in list(row["contrasts"]):
            if other in result:
                result[other]["contrasts"].add(rel)
    for row in result.values():
        row["contrasts"] = sorted(row["contrasts"])
    return result


def procedure_pack_lines(vault: Vault, now: dt.datetime, selected: list[str]) -> list[str]:
    wanted = [ref for ref in selected if "/procedures/" in ref]
    if not wanted:
        return []
    states = procedure_lifecycle(vault, now)
    lines = []
    for ref in wanted:
        row = states.get(ref)
        if not row:
            continue
        line = f"- `{ref}`: {row['state'].upper()} ({row['reason']})"
        if row["state"] == "retired":
            line += " — do not follow without checking"
        for other in row["contrasts"]:
            title = states.get(other, {}).get("title", other)
            line += f"; CONTRASTS with `{other}` ({title}): similar steps, opposite effect — confirm which one the task needs"
        lines.append(line)
    return lines


def command_procedures(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    states = procedure_lifecycle(vault, now_from(args.now), args.source_root or "")
    if args.json:
        print(json.dumps(states, sort_keys=True))
        return 0
    print("procedure\tstate\truns_since_change\treason\tcontrasts")
    for rel, row in sorted(states.items()):
        print(f"{rel}\t{row['state']}\t{row['runs']}\t{row['reason']}\t{','.join(row['contrasts']) or '-'}")
    return 0


# ------------------------------------------- #14 tried-and-reverted diffs

ATTEMPT_EXCERPT_BYTES = 1200


def read_attempts(vault: Vault) -> list[dict[str, Any]]:
    """Attempt diffs kept in sources/ (custody files with a .sha256 sidecar)."""
    rows = []
    folder = vault.root / "sources"
    if not folder.is_dir():
        return rows
    for path in sorted(folder.glob("*-attempt-*.md")):
        if path.is_symlink() or not path.is_file():
            continue
        try:
            meta, body = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        if meta.get("type") != "Attempt":
            continue
        owner = clean(meta.get("brain_principal"))
        if owner and owner != vault.principal:
            continue
        diff = body.split("```diff\n", 1)[1].rsplit("\n```", 1)[0] if "```diff\n" in body else ""
        rows.append({"ref": f"sources/{path.name}", "title": clean(meta.get("title")) or path.stem,
                     "outcome": clean(meta.get("brain_attempt_outcome")) or "reverted",
                     "decision": clean(meta.get("brain_attempt_decision")),
                     "reason": clean(meta.get("brain_attempt_reason")),
                     "files": ref_list(meta.get("brain_attempt_files")),
                     "added": int(meta.get("brain_attempt_added") or 0), "removed": int(meta.get("brain_attempt_removed") or 0),
                     "recorded_at": clean(meta.get("brain_observed_at")), "diff": diff})
    return rows


def attempt_lines(vault: Vault, task: str, selected: list[str], evidence: bool, limit: int = 4) -> list[str]:
    wanted = set(_terms(task))
    chosen = set(selected)
    scored = []
    for row in read_attempts(vault):
        linked = row["decision"] and (row["decision"] in chosen or (vault.resolver.canonical_ref(row["decision"]) is not None and vault.rel(vault.resolver.canonical_ref(row["decision"])) in chosen))
        terms = set(_terms(row["title"] + " " + " ".join(row["files"]) + " " + row["reason"]))
        overlap = len(wanted & terms)
        if linked or (terms and overlap >= min(2, len(terms))):
            scored.append((0 if linked else 1, -overlap, row))
    scored.sort(key=lambda item: (item[0], item[1], item[2]["recorded_at"]))
    lines, budget = [], ATTEMPT_EXCERPT_BYTES * 2
    for _, _, row in scored[:limit]:
        why = f" — {row['reason']}" if row["reason"] else ""
        link = f"; decision `{row['decision']}`" if row["decision"] else ""
        lines.append(f"- {row['outcome'].upper()}: {_one(row['title'], 100)}{why} (+{row['added']}/-{row['removed']} in {', '.join(row['files'][:3]) or 'unknown files'}; diff `{row['ref']}`{link})")
        if evidence and row["diff"] and budget > 0:
            excerpt = row["diff"].encode()[:min(ATTEMPT_EXCERPT_BYTES, budget)].decode(errors="ignore")
            budget -= len(excerpt.encode())
            cut = "" if len(excerpt) >= len(row["diff"]) else "\n… (truncated; memthena attempt show for the full diff)"
            lines.append("```diff\n" + excerpt.rstrip("\n") + cut + "\n```")
    return lines


def command_attempts(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    rows = read_attempts(vault)
    if args.action == "show":
        for row in rows:
            if row["ref"] == args.ref or row["ref"].removeprefix("sources/") == args.ref:
                print(f"# {row['title']}\n\noutcome: {row['outcome']}\ndecision: {row['decision'] or '-'}\nreason: {row['reason'] or '-'}\n\n```diff\n{row['diff']}\n```")
                return 0
        print(f"attempt not found: {args.ref}", file=sys.stderr)
        return 66
    if args.task:
        print("\n".join(attempt_lines(vault, args.task, [], False, args.limit)))
        return 0
    if args.decision:
        target = vault.resolver.canonical_ref(args.decision)
        wanted = vault.rel(target) if target is not None else args.decision
        rows = [row for row in rows if row["decision"] in (args.decision, wanted)
                or (vault.resolver.canonical_ref(row["decision"]) is not None and vault.resolver.canonical_ref(row["decision"]) == target)]
    if args.json:
        print(json.dumps([{k: v for k, v in row.items() if k != "diff"} for row in rows], sort_keys=True))
        return 0
    print("ref\toutcome\trecorded_at\ttitle\tdecision\tfiles")
    for row in rows:
        print(f"{row['ref']}\t{row['outcome']}\t{row['recorded_at']}\t{row['title']}\t{row['decision'] or '-'}\t{','.join(row['files']) or '-'}")
    return 0


def command_attempt_meta(args: argparse.Namespace) -> int:
    """Files touched and +/- line counts of a unified diff (for the record)."""
    files, added, removed = [], 0, 0
    for line in Path(args.diff).read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("+++ "):
            name = line[4:].strip()
            if name != "/dev/null":
                name = name[2:] if name.startswith("b/") else name
                if name not in files:
                    files.append(name)
        elif line.startswith("--- "):
            continue
        elif line.startswith("+"):
            added += 1
        elif line.startswith("-"):
            removed += 1
    print(f"{added}\t{removed}\t{json.dumps(files[:20])}")
    return 0


# ------------------------------------------------ intent-aware layout
#
# Same retrieval, different layout.  The pack's records are re-ordered and a
# short lead section is added to suit what was asked: a timeline for "when /
# what changed", the current value first with replaced versions footnoted for
# "what is X", both sides of a conflict side by side, steps first for "how do
# I".  ``ranked`` is the 0.13 layout.

LAYOUTS = ("ranked", "timeline", "current-first", "side-by-side", "steps")
LAYOUT_TIMELINE = re.compile(r"\b(when|what changed|changed|changes|history|timeline|since|over time|used to|previously|before .{0,20}after|evolv\w*)\b", re.I)
LAYOUT_STEPS = re.compile(r"\b(how (?:do|to|can|should|does)|steps?|procedure|runbook|instructions?|walk ?through|set ?up|install)\b", re.I)
LAYOUT_CURRENT = re.compile(r"\b(what(?:'s| is| are)|which|current(?:ly)?|now|latest|today|at the moment)\b", re.I)
STEP_LINE = re.compile(r"^\s*(?:\d+[.)]|[-*+])\s+\S")


def _cell(text: str, limit: int = 160) -> str:
    text = re.sub(r"\s+", " ", text or "").strip().replace("|", "\\|")
    return (text[: limit - 1].rstrip() + "…") if len(text) > limit else (text or "—")


def _source_names(meta: dict[str, Any]) -> str:
    names = []
    for item in meta.get("sources") or []:
        name = clean(item.get("resource") or item.get("ref") or item.get("url")) if isinstance(item, dict) else clean(item)
        if name and name not in names:
            names.append(name)
    return ", ".join(names) or "—"


def _layout_date(vault: Vault, path: Path) -> str:
    meta = vault.meta(path)
    for key in ("brain_observed_at", "brain_valid_from", "brain_first_seen_at"):
        value = clean(meta.get(key))
        if value:
            return value[:10]
    created = _created(vault, path)
    return created.date().isoformat() if created else ""


def choose_layout(task: str, intent: str, has_conflicts: bool, has_steps: bool) -> tuple[str, str]:
    if has_conflicts:
        return "side-by-side", "open conflicts touch this task"
    if intent == "historical" or LAYOUT_TIMELINE.search(task or ""):
        return "timeline", "the task asks when or what changed"
    if (intent == "procedure" or LAYOUT_STEPS.search(task or "")) and has_steps:
        return "steps", "the task asks how to do something"
    if intent in ("current_state", "factual", "exact_identifier") or LAYOUT_CURRENT.search(task or ""):
        return "current-first", "the task asks for a current value"
    return "ranked", "no layout cue in the task"


def command_pack_layout(args: argparse.Namespace) -> int:
    vault = Vault(args.project_dir, args.principal)
    refs = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()]
    states: dict[str, str] = {}
    ranked: list[str] = []
    if args.results and Path(args.results).is_file():
        for line in Path(args.results).read_text(encoding="utf-8").splitlines()[1:]:
            cols = line.split("\t")
            if len(cols) > 3:
                states[cols[0]] = cols[3]
                with okf.best_effort(ValueError):
                    ranked.append((cols[0], float(cols[1])))
    # A conflict only shapes the layout when one side scores at least half
    # the top hit; a weak match the search padded in keeps its #4 label but
    # gets no table.
    best = max((score for _, score in ranked), default=0.0)
    top = {ref for ref, score in ranked if best > 0 and score >= best * 0.5} or set(refs[:1])
    pairs: list[tuple[str, str]] = []
    if args.conflicts and Path(args.conflicts).is_file():
        for line in Path(args.conflicts).read_text(encoding="utf-8").splitlines():
            a, _, b = line.partition("\t")
            if a and b and a in refs and b in refs and (a in top or b in top) and tuple(sorted((a, b))) not in pairs:
                pairs.append(tuple(sorted((a, b))))
    dropped: list[str] = []
    if args.dropped and Path(args.dropped).is_file():
        for line in Path(args.dropped).read_text(encoding="utf-8").splitlines():
            cols = line.split("\t")
            if len(cols) > 1 and cols[0] == "drop":
                dropped.append(cols[1])
    info: dict[str, dict[str, Any]] = {}
    for ref in refs + dropped:
        path = vault.resolver.canonical_ref(ref)
        if path is None:
            continue
        try:
            meta, body = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        steps = [line.strip() for line in body.splitlines() if STEP_LINE.match(line)]
        info[ref] = {"path": path, "meta": meta, "body": body, "title": clean(meta.get("title")) or ref,
                     "type": clean(meta.get("type")), "date": _layout_date(vault, path), "steps": steps}
    has_steps = any(item["type"] == "Procedure" or len(item["steps"]) >= 2 for ref, item in info.items() if ref in refs)
    layout, reason = args.layout, "requested"
    if layout == "auto":
        layout, reason = choose_layout(args.task, args.intent, bool(pairs), has_steps)
    if layout == "side-by-side" and not pairs:
        layout, reason = "ranked", "no open conflict to compare"
    order = list(refs)
    lead: list[str] = []
    foot: list[str] = []
    if layout == "timeline":
        dated = [r for r in refs if r in info and info[r]["date"]]
        undated = [r for r in refs if r not in dated]
        order = sorted(dated, key=lambda r: (info[r]["date"], refs.index(r))) + undated
        lead.append("## Timeline — oldest first\n")
        for ref in order:
            if ref in info:
                lead.append(f"- {info[ref]['date'] or 'undated'} — {_cell(info[ref]['title'], 100)}: {_cell(ms.first_sentence(info[ref]['body']))} (`{ref}`)")
    elif layout == "current-first":
        def current_rank(ref: str) -> int:
            state = states.get(ref, "")
            keyed = bool(clean(info.get(ref, {}).get("meta", {}).get("brain_state_key"))) if ref in info else False
            if state == "current" or (keyed and not state.endswith("conflicted")):
                return 0
            return 1
        order = sorted(refs, key=lambda r: (current_rank(r), refs.index(r)))
        if order and order[0] in info:
            lead.append("## Current value\n")
            lead.append(f"{_cell(ms.first_sentence(info[order[0]]['body']), 240)} (`{order[0]}`, recorded {info[order[0]]['date'] or 'undated'})")
        replaced = [r for r in dropped if r in info]
        if order and order[0] in info:
            for raw in ref_list(info[order[0]]["meta"].get("brain_supersedes")) + ref_list(info[order[0]]["meta"].get("brain_version_of")):
                path = vault.resolver.canonical_ref(raw)
                if path is None or not path.is_file():
                    continue
                ref = vault.rel(path)
                if ref in replaced or ref in refs:
                    continue
                try:
                    meta, body = okf.split_frontmatter(path)
                except okf.OkfError:
                    continue
                info[ref] = {"meta": meta, "body": body, "date": _layout_date(vault, path)}
                replaced.append(ref)
        if replaced:
            foot.append("## Earlier versions (footnote) — replaced, not current\n")
            for ref in replaced:
                foot.append(f"- {_cell(ms.first_sentence(info[ref]['body']))} (`{ref}`, recorded {info[ref]['date'] or 'undated'})")
    elif layout == "steps":
        procs = [r for r in refs if r in info and (info[r]["type"] == "Procedure" or len(info[r]["steps"]) >= 2)]
        order = procs + [r for r in refs if r not in procs]
        if procs:
            first = info[procs[0]]
            lead.append(f"## Steps first — {_cell(first['title'], 100)} (`{procs[0]}`)\n")
            shown = 0
            for line in first["steps"][:12]:
                if shown + len(line) > 1200:
                    break
                lead.append(line)
                shown += len(line)
    elif layout == "side-by-side":
        lead.append("## Side by side — open conflicts; do not pick one silently\n")
        for a, b in pairs:
            if a not in info or b not in info:
                continue
            A, B = info[a], info[b]
            lead.append(f"| | `{a}` | `{b}` |")
            lead.append("|---|---|---|")
            lead.append(f"| Says | {_cell(ms.first_sentence(A['body']))} | {_cell(ms.first_sentence(B['body']))} |")
            lead.append(f"| Recorded | {A['date'] or '—'} | {B['date'] or '—'} |")
            lead.append(f"| Authority | {_cell(clean(A['meta'].get('brain_source_authority')), 40)} | {_cell(clean(B['meta'].get('brain_source_authority')), 40)} |")
            lead.append(f"| Source | {_cell(_source_names(A['meta']), 80)} | {_cell(_source_names(B['meta']), 80)} |")
            lead.append("")
    print(f"{layout}\t{reason}")
    for ref in order:
        print(ref)
    if args.section_out:
        Path(args.section_out).write_text(("\n".join(lead).rstrip() + "\n\n") if lead else "", encoding="utf-8")
    if args.footnote_out:
        Path(args.footnote_out).write_text(("\n".join(foot).rstrip() + "\n\n") if foot else "", encoding="utf-8")
    return 0


# ------------------------------------------------ look-alike names

NAMESAKE_TARGET_FIELDS = ("brain_supersedes", "brain_version_of", "brain_merge_of", "brain_merged_from", "brain_compressed_from")


def _entity_summary(vault: Vault, path: Path, meta: dict[str, Any], body: str) -> str:
    ids, explicit = ms.entity_ids(meta, body)
    parts = []
    if ids:
        parts.append(("entity " if explicit else "id ") + ", ".join(f"`{item}`" for item in sorted(ids)[:3]))
    project = clean(meta.get("brain_project_id"))
    if project:
        parts.append(f"project `{project}`")
    created = _created(vault, path)
    parts.append("recorded " + (created.date().isoformat() if created else "undated"))
    return " · ".join(parts)


def command_namesake_screen(args: argparse.Namespace) -> int:
    """Hold a review that would replace or merge a different entity with a
    look-alike name.  Prints ``ok``, ``hold<TAB>detail`` or
    ``distinct<TAB>ref ref...`` (same-title records that are other entities,
    so promotion must not treat them as one)."""
    vault = Vault(args.project_dir, args.principal)
    meta, body = okf.split_frontmatter(Path(args.review))
    name = ms.entity_name(meta, clean(meta.get("title")))
    targets: list[Path] = []
    for field in NAMESAKE_TARGET_FIELDS:
        for ref in ref_list(meta.get(field)):
            path = vault.resolver.canonical_ref(ref)
            if path is not None and path not in targets:
                targets.append(path)
    key = clean(meta.get("brain_state_key"))
    same_title: list[Path] = []
    for path in vault.semantic_files():
        try:
            other_meta, _ = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        if key and clean(other_meta.get("brain_state_key")) == key and path not in targets:
            targets.append(path)
        if clean(other_meta.get("title")) == clean(meta.get("title")) and path not in same_title:
            same_title.append(path)
    held = []
    for path in targets:
        other_meta, other_body = okf.split_frontmatter(path)
        other_name = ms.entity_name(other_meta, clean(other_meta.get("title")))
        distinct, ids = ms.distinct_entities(meta, body, other_meta, other_body)
        if distinct and ms.look_alike(name, other_name):
            held.append(f"{vault.rel(path)} ({ids})")
    if held:
        print("hold\t" + "; ".join(held))
        return 0
    apart = [vault.rel(path) for path in same_title if ms.distinct_entities(meta, body, *okf.split_frontmatter(path))[0]]
    print(("distinct\t" + " ".join(apart)) if apart else "ok")
    return 0


def command_namesake_labels(args: argparse.Namespace) -> int:
    """For records in one pack whose names look alike but whose ids differ,
    print ``rel<TAB>label`` naming what tells them apart."""
    vault = Vault(args.project_dir, args.principal)
    refs = [line.strip() for line in Path(args.selected).read_text(encoding="utf-8").splitlines() if line.strip()]
    items = []
    for ref in refs:
        path = vault.resolver.canonical_ref(ref)
        if path is None:
            continue
        try:
            meta, body = okf.split_frontmatter(path)
        except okf.OkfError:
            continue
        items.append((ref, path, meta, body, ms.entity_name(meta, clean(meta.get("title")))))
    for ref, path, meta, body, name in items:
        others = []
        for oref, opath, ometa, obody, oname in items:
            if oref == ref or not ms.look_alike(name, oname):
                continue
            if ms.distinct_entities(meta, body, ometa, obody)[0]:
                others.append(f"<code>{oref}</code> ({_entity_summary(vault, opath, ometa, obody)})")
        if others:
            print(f"{ref}\tLook-alike name, different entity: this one is {_entity_summary(vault, path, meta, body)}; not the same as {'; '.join(others[:3])}. Do not combine them.")
    return 0


# ------------------------------------------- 0.17 #4: quote-grounded candidates
#
# A candidate from the bundled local reflector (or any provider when
# MEMTHENA_REQUIRE_QUOTE=1) must carry brain_evidence_quote: a verbatim span of
# its episode or the episode's custody-checked source.  Matching is exact
# after Unicode NFC and whitespace collapsing, so a model cannot paraphrase its
# way past it.  Read-only; the CLI audits and rejects a miss.

QUOTE_MIN_CHARS = 12


def _quote_norm(text: str) -> str:
    return " ".join(unicodedata.normalize("NFC", text).split())


def _quote_haystack(project_dir: Path, provenance: str) -> list[str]:
    texts: list[str] = []
    if provenance.startswith("episode://"):
        episode_id = provenance[len("episode://"):]
        if not re.fullmatch(r"[A-Za-z0-9_.:-]+", episode_id):
            return texts
        for episode in sorted((project_dir / "episodes").rglob(f"{episode_id}.md")):
            if episode.is_symlink() or not episode.is_file():
                continue
            text = episode.read_text(encoding="utf-8", errors="replace")
            texts.append(text)
            try:
                meta, _body = okf.split_frontmatter_text(text)
            except okf.OkfError:
                continue
            ref = clean(meta.get("brain_source_ref"))
            if ref.startswith("sources/") and ".." not in ref.split("/"):
                source = project_dir / ref
                if source.is_file() and not source.is_symlink():
                    texts.append(source.read_bytes()[: 1024 * 1024].decode("utf-8", errors="replace"))
    elif provenance.startswith("okf://"):
        rel = provenance[len("okf://"):]
        if ".." not in rel.split("/"):
            canonical = project_dir / "okf" / f"{rel}.md"
            if canonical.is_file() and not canonical.is_symlink():
                texts.append(canonical.read_text(encoding="utf-8", errors="replace"))
    return texts


def quote_check(project_dir: Path, meta: dict[str, Any]) -> str:
    quote = _quote_norm(clean(meta.get("brain_evidence_quote")))
    if not quote:
        return "missing"
    try:
        minimum = int(os.environ.get("MEMTHENA_QUOTE_MIN_CHARS", QUOTE_MIN_CHARS) or QUOTE_MIN_CHARS)
    except ValueError:
        minimum = QUOTE_MIN_CHARS
    if len(quote) < max(1, minimum):
        return "too-short"
    for text in _quote_haystack(project_dir, clean(meta.get("brain_provenance"))):
        if quote in _quote_norm(text):
            return "found"
    return "not-found"


def command_quote_check(args: argparse.Namespace) -> int:
    try:
        meta, _body = okf.split_frontmatter(Path(args.file))
    except okf.OkfError as exc:
        print(f"quote-check: {exc}", file=sys.stderr)
        return 65
    verdict = quote_check(Path(args.project_dir), meta)
    print(f"quote={verdict}")
    return 0 if verdict == "found" else 1


# --------------------------------------------------------------- parser

def _pv_owner_alive(owner_pid: int, parent_pid: int) -> bool:
    """False once the shell that owns this helper is gone: its pid no longer
    exists, or this helper was reparented (its parent shell exited)."""
    if os.getppid() != parent_pid:
        return False
    if owner_pid > 0:
        try:
            os.kill(owner_pid, 0)
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        # A shell that exited but has not been reaped by its parent (for
        # example a subprocess caller still reading its pipes) stays a
        # zombie: it is gone.
        with okf.best_effort(OSError):
            stat = Path(f"/proc/{owner_pid}/stat").read_text()
            if stat.rpartition(")")[2].split()[0] == "Z":
                return False
    return True


def command_principal_visible_server(args: argparse.Namespace) -> int:
    """Answer shell principal_visible queries, one per stdin line, so the shell
    and Python share ONE frontmatter parser and ONE disclosure rule.

    Request:  NONCE\tPRINCIPAL\tSTRICT\tOWNER\tAGENT\tPATH\n
    PRINCIPAL, OWNER and AGENT are "-" when unset/empty.  STRICT is 1 or 0.
    Response: "NONCE\t1" (visible) or "NONCE\t0" (hidden) per request, echoing
    the request's nonce so the shell can reject a delayed answer to an
    earlier request.  Any error answers "0": ambiguous input fails closed.

    The helper exits (and removes its pipe directory) on SIGTERM,
    SIGHUP or SIGINT, when the owning shell (--owner-pid) no longer exists,
    when it is reparented because its parent exited, and after
    PV_IDLE_SECONDS without a request."""
    fifo_dir = getattr(args, "fifo_dir", "") or ""
    owner_pid = int(getattr(args, "owner_pid", 0) or 0)

    def _stop(signum: int, _frame: Any) -> None:
        raise SystemExit(128 + signum)

    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, _stop)
    in_fd = None
    try:
        if fifo_dir:
            # Open the request FIFO read/write: this helper is then always a
            # writer too, so it never sees EOF when a shell that opened the
            # FIFO inside a subshell exits and closes its write end.
            in_fd = os.open(os.path.join(fifo_dir, "in"), os.O_RDWR)
        _principal_visible_serve(sys.stdout, owner_pid, in_fd)
    finally:
        if in_fd is not None:
            with okf.best_effort(OSError):
                os.close(in_fd)
        if fifo_dir and Path(fifo_dir).name.startswith("memthena-pv."):
            shutil.rmtree(fifo_dir, ignore_errors=True)
    return 0


PV_IDLE_SECONDS = 900.0
PV_CHECK_SECONDS = 0.25


def _principal_visible_serve(out: Any, owner_pid: int, in_fd: Optional[int] = None) -> None:
    parent_pid = os.getppid()
    fd = sys.stdin.buffer.fileno() if in_fd is None else in_fd
    pending = b""
    idle = 0.0
    while True:
        ready, _, _ = select.select([fd], [], [], PV_CHECK_SECONDS)
        if not ready:
            idle += PV_CHECK_SECONDS
            if idle >= PV_IDLE_SECONDS or not _pv_owner_alive(owner_pid, parent_pid):
                return
            continue
        idle = 0.0
        chunk = os.read(fd, 65536)
        if not chunk:
            return
        pending += chunk
        while b"\n" in pending:
            raw, _, pending = pending.partition(b"\n")
            answer = "0"
            nonce: Optional[str] = None
            try:
                parts = raw.split(b"\t", 5)
                if len(parts) == 6:
                    # NONCE\tPRINCIPAL\tSTRICT\tOWNER\tAGENT\tPATH: the nonce is
                    # echoed as the first field of the response.
                    nonce = os.fsdecode(parts[0])
                    parts = parts[1:]
                else:
                    parts = raw.split(b"\t", 4)
                if len(parts) == 5:
                    principal, strict, owner, agent, path = (os.fsdecode(x) for x in parts)
                    principal = "" if principal == "-" else principal
                    for name, value in (("MEMTHENA_OWNER_PRINCIPAL", owner), ("MEMTHENA_AGENT_IDENTITY", agent)):
                        if value == "-":
                            os.environ.pop(name, None)
                        else:
                            os.environ[name] = value
                    os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "1" if strict == "1" else "0"
                    if _principal_visible_file(Path(path), principal):
                        answer = "1"
            except Exception:  # fail closed on anything unexpected
                answer = "0"
            try:
                out.write(answer + "\n" if nonce is None else nonce + "\t" + answer + "\n")
                out.flush()
            except OSError:
                return
        if not _pv_owner_alive(owner_pid, parent_pid):
            return


def command_principal_visible(args: argparse.Namespace) -> int:
    """One-shot answer for the shell when the persistent helper is gone or did
    not answer in time: prints 1 (visible) or 0 (hidden).  Same parser and
    disclosure rule as principal-visible-server; errors print 0."""
    principal = args.principal
    if principal == "-":
        principal = ""
    answer = "0"
    try:
        if _principal_visible_file(Path(args.path), principal):
            answer = "1"
    except Exception:  # fail closed on anything unexpected
        answer = "0"
    print(answer)
    return 0


def _sources_meta_field(meta: dict[str, Any], name: str) -> str:
    value = meta.get(name)
    if value is None:
        return ""
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, (list, tuple)):
        return ",".join(str(v) for v in value)
    return str(value).strip()


def _sources_meta_header(text: str) -> tuple[dict[str, Any], bool]:
    """(metadata, ambiguous) of a source file's leading header, fenced or
    not, read with the principal check's own preamble and YAML rules."""
    if _opens_frontmatter_fence(text):
        try:
            meta, _ = okf.split_frontmatter_text(_strip_frontmatter_preamble(text))
        except okf.OkfError:
            return {}, True
        if not isinstance(meta, dict) or _meta_key_has_format_char(meta) \
                or _meta_key_has_padded_disclosure(meta):
            return {}, True
        return meta, False
    parsed, ambiguous = _unfenced_header(text)
    if ambiguous or parsed is None or _fence_after_non_header_lines(text) \
            or _meta_key_has_format_char(parsed) or _meta_key_has_padded_disclosure(parsed):
        return {}, True
    return parsed, False


def command_sources_meta(args: argparse.Namespace) -> int:
    """bridge_sources_meta rows: REL\tPRINCIPAL\tOBSERVED\tTITLE\tVIEW\tHASH.

    The recall path's awk reader used an allowlist of invisible characters
    and plain key: value lines, so a source behind another Cf character, or
    with a quoted or block-list brain_principal, came back unscoped and was
    shown to another principal (Belle 20261223-0004 #2).  PRINCIPAL here is
    the principal the file is scoped to, or "*" (matches no caller) when the
    header is ambiguous, unreadable, or carries brain_audience or a
    this-owner/this-agent share scope."""
    project = Path(args.project_dir)
    index_home = Path(args.index_home) if args.index_home else project
    rows: list[bytes] = []
    for raw in Path(args.list).read_bytes().split(b"\n"):
        if not raw:
            continue
        path = Path(os.fsdecode(raw))
        rel = os.fsdecode(raw)
        # "//" is the same path as "/" (macOS TMPDIR ends in "/"), but a plain
        # prefix test on the raw strings would keep the absolute path.
        prefix = re.sub(r"/{2,}", "/", str(project)).rstrip("/") + "/"
        squeezed = re.sub(r"/{2,}", "/", rel)
        if squeezed.startswith(prefix):
            rel = squeezed[len(prefix):]
        name = rel.rsplit("/", 1)[-1]
        digest = name.split("-", 1)[0]
        view = f"indexes/evidence-text/{digest}-{args.view_version}.txt"
        if not (index_home / view).is_file():
            view = ""
        principal = observed = title = ""
        try:
            if path.is_symlink():
                raise OSError("symlink")
            text = path.read_bytes().decode("utf-8")
            meta, ambiguous = _sources_meta_header(text)
        except (OSError, UnicodeDecodeError):
            meta, ambiguous = {}, True
        if ambiguous:
            principal = "*"
        else:
            principal = _sources_meta_field(meta, "brain_principal")
            audience = _sources_meta_field(meta, "brain_audience")
            share = _sources_meta_field(meta, "brain_share_scope")
            if audience or share in ("this-owner", "this-agent"):
                principal = "*"
            observed = _sources_meta_field(meta, "brain_observed_at")
            title = _sources_meta_field(meta, "title")
        fields = [rel, principal, observed, title, view, digest]
        fields = [f.replace("\t", " ").replace("\r", " ").replace("\n", " ") for f in fields]
        rows.append("\t".join(fields).encode("utf-8", "surrogateescape"))
    sys.stdout.buffer.write(b"".join(r + b"\n" for r in rows))
    return 0


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    commands = result.add_subparsers(dest="command", required=True)

    pv = commands.add_parser("principal-visible-server")
    pv.add_argument("--fifo-dir", default="")
    pv.add_argument("--owner-pid", type=int, default=0)
    pv.set_defaults(func=command_principal_visible_server)

    sm = commands.add_parser("sources-meta")
    sm.add_argument("--project-dir", required=True)
    sm.add_argument("--list", required=True)
    sm.add_argument("--index-home", default="")
    sm.add_argument("--view-version", default="")
    sm.set_defaults(func=command_sources_meta)

    pvo = commands.add_parser("principal-visible")
    pvo.add_argument("--principal", default="-")
    pvo.add_argument("--path", required=True)
    pvo.set_defaults(func=command_principal_visible)

    def base(name: str, func: Any) -> argparse.ArgumentParser:
        command = commands.add_parser(name)
        command.add_argument("--project-dir", required=True)
        command.add_argument("--principal", default="")
        command.add_argument("--now", default="")
        command.set_defaults(func=func)
        return command

    lv = commands.add_parser("label-validate")
    lv.add_argument("label")
    lv.set_defaults(func=command_label_validate)
    la = base("label-append", command_label_append)
    la.add_argument("--action", choices=("label", "unlabel"), required=True)
    la.add_argument("--ref", required=True)
    la.add_argument("--label", required=True)
    la.add_argument("--target", default="")
    la.add_argument("--actor", default="operator")
    la.add_argument("--reason", required=True)
    ll = base("labels", command_labels)
    ll.add_argument("--ref", default="")
    ll.add_argument("--label", default="")
    ll.add_argument("--json", action="store_true")
    lf = base("label-filter", command_label_filter)
    lf.add_argument("--ranked", required=True)
    lf.add_argument("--with-label", action="append")
    lf.add_argument("--without-label", action="append")
    ln = base("lineage", command_lineage)
    ln.add_argument("--ref", default="")
    ln.add_argument("--topic", default="")
    ln.add_argument("--decision", default="")
    ln.add_argument("--json", action="store_true")
    inv = base("invalidate", command_invalidate)
    inv.add_argument("--trigger", required=True)
    inv.add_argument("--max-depth", type=int, default=3)
    inv.add_argument("--json", action="store_true")
    rc = base("recency", command_recency)
    rc.add_argument("--ranked", required=True)
    rc.add_argument("--half-life-days", type=float, default=7.0)
    rc.add_argument("--peak", type=float, default=1.5)
    rc.add_argument("--floor", type=float, default=0.7)
    gt = base("gates", command_gates)
    gt.add_argument("--query", required=True)
    gt.add_argument("--json", action="store_true")
    gt.add_argument("--metadata", action="store_true")
    sf = base("sufficiency", command_sufficiency)
    sf.add_argument("--query", required=True)
    sf.add_argument("--batch", type=int, default=3)
    sf.add_argument("--max", type=int, default=15)
    sf.add_argument("--target", type=float, default=0.8)
    sf.add_argument("--json", action="store_true")
    sf.add_argument("--count-only", action="store_true")
    sm = base("summaries", command_summaries)
    sm.add_argument("--action", choices=("build", "show"), required=True)
    sm.add_argument("--folder", default="")
    sm.add_argument("--index-dir", default="")
    st = base("state", command_state)
    st.add_argument("--action", choices=("index", "open"), required=True)
    st.add_argument("--key", default="")
    st.add_argument("--since", default="")
    st.add_argument("--changes-only", action="store_true")
    wk = base("working", command_working)
    wk.add_argument("--action", choices=("add", "list", "done", "drop"), required=True)
    wk.add_argument("--text", default="")
    wk.add_argument("--kind", default="todo")
    wk.add_argument("--session", default="")
    wk.add_argument("--item", default="")
    wk.add_argument("--status", default="open", choices=("open", "all"))
    wk.add_argument("--json", action="store_true")
    cs = base("constraints", command_constraints)
    cs.add_argument("--turn", type=int, default=0)
    cs.add_argument("--every", type=int, default=8)
    ip = base("intention-patch", command_intention_patch)
    ip.add_argument("--intention-id", required=True)
    ip.add_argument("--patch", choices=("reschedule", "override", "cancel", "quiet", "decide"), required=True)
    ip.add_argument("--old", default="")
    ip.add_argument("--new", default="")
    ip.add_argument("--reason", default="")
    bd = base("board", command_board)
    bd.add_argument("--task", default="")
    ob = base("observe", command_observe)
    ob.add_argument("--within-days", type=float, default=7.0)
    rsp = base("retract-source-plan", command_retract_source_plan)
    rsp.add_argument("--ref", required=True)
    rsp.add_argument("--source", required=True)

    rss = base("retract-source-strip", command_retract_source_strip)
    rss.add_argument("--ref", required=True)
    rss.add_argument("--source", required=True)
    rss.add_argument("--remaining", default="")
    rf = base("retract-finish", command_retract_finish)
    rf.add_argument("--ref", required=True)
    rf.add_argument("--id", required=True)
    rf.add_argument("--hash", default="")
    rf.add_argument("--affected", default="")
    rf.add_argument("--index-dir", default="")
    pe = base("pack-extras", command_pack_extras)
    pe.add_argument("--disputed", action="store_true")
    pe.add_argument("--task", default="")
    pe.add_argument("--selected", default="")
    pe.add_argument("--turn", type=int, default=0)
    pe.add_argument("--every", type=int, default=8)
    pe.add_argument("--session", default="")
    pe.add_argument("--state-index", action="store_true")
    pe.add_argument("--evidence", action="store_true")
    pe.add_argument("--applies-context", default="")
    base("brief-extras", command_brief_extras)
    ro = base("ruled-out", command_ruled_out)
    ro.add_argument("--action", choices=("add", "reopen", "list"), required=True)
    ro.add_argument("--approach", default="")
    ro.add_argument("--reason", default="")
    ro.add_argument("--scope", default="")
    ro.add_argument("--evidence", default="")
    ro.add_argument("--item", default="")
    ro.add_argument("--task", default="")
    ro.add_argument("--limit", type=int, default=5)
    ro.add_argument("--json", action="store_true")
    dn = base("disputed", command_disputed)
    dn.add_argument("--selected", default="")
    rx = base("recall-extras", command_recall_extras)
    rx.add_argument("--task", default="")
    fg = base("forgotten", command_forgotten)
    fg.add_argument("--days", type=int, default=30)
    fg.add_argument("--limit", type=int, default=20)
    fg.add_argument("--json", action="store_true")
    hl = base("health", command_health)
    hl.add_argument("--host-config", action="append")
    hl.add_argument("--hosts", choices=("none", "auto"), default="none")
    hl.add_argument("--fail-under", type=int, default=None)
    hl.add_argument("--json", action="store_true")
    ct = commands.add_parser("capture-tag")
    ct.add_argument("--file", required=True)
    ct.set_defaults(func=command_capture_tag)
    at = base("attempts", command_attempts)
    at.add_argument("--action", choices=("list", "show"), default="list")
    at.add_argument("--ref", default="")
    at.add_argument("--task", default="")
    at.add_argument("--decision", default="")
    at.add_argument("--limit", type=int, default=4)
    at.add_argument("--json", action="store_true")
    am = commands.add_parser("attempt-meta")
    am.add_argument("--diff", required=True)
    am.set_defaults(func=command_attempt_meta)
    pl = base("procedures", command_procedures)
    pl.add_argument("--source-root", default="")
    pl.add_argument("--json", action="store_true")
    ra = base("reattach", command_reattach)
    ra.add_argument("--since", required=True)
    ra.add_argument("--max-bytes", type=int, default=REATTACH_BYTES)
    bc = base("belief-check", command_belief_check)
    bc.add_argument("--review", required=True)
    bc.add_argument("--json", action="store_true")
    fn = base("forget-neighbours", command_forget_neighbours)
    fn.add_argument("--ref", required=True)
    ho = base("handover", command_handover)
    ho.add_argument("--since", default="")
    ho.add_argument("--session", default="")
    ho.add_argument("--json", action="store_true")
    st = commands.add_parser("speaker-turns")
    st.add_argument("--file", required=True)
    st.add_argument("--max-bytes", type=int, default=SPEAKER_TURNS_BYTES)
    st.set_defaults(func=command_speaker_turns)
    hs = base("history-states", command_history_states)
    hs.add_argument("--selected", required=True)
    fseen = base("first-seen", command_first_seen)
    fseen.add_argument("--source-hash", default="")
    fseen.add_argument("--review", default="")
    cfilter = base("current-filter", command_current_filter)
    cfilter.add_argument("--selected", required=True)
    cfilter.add_argument("--window-days", type=int, default=int(os.environ.get("MEMTHENA_CHANGE_NOTICE_DAYS", "30") or 30))
    cfilter.add_argument("--min-uses", type=int, default=int(os.environ.get("MEMTHENA_CHANGE_NOTICE_MIN_USES", "1") or 1))
    ffl = base("flip-flop", command_flip_flop)
    ffl.add_argument("--review", required=True)
    smatch = base("superseded-match", command_superseded_match)
    smatch.add_argument("--review", required=True)
    pl6 = base("pack-layout", command_pack_layout)
    pl6.add_argument("--selected", required=True)
    pl6.add_argument("--results", default="")
    pl6.add_argument("--conflicts", default="")
    pl6.add_argument("--dropped", default="")
    pl6.add_argument("--task", default="")
    pl6.add_argument("--intent", default="legacy")
    pl6.add_argument("--layout", choices=("auto",) + LAYOUTS, default="auto")
    pl6.add_argument("--section-out", default="")
    pl6.add_argument("--footnote-out", default="")
    ns7 = base("namesake-screen", command_namesake_screen)
    ns7.add_argument("--review", required=True)
    nl7 = base("namesake-labels", command_namesake_labels)
    nl7.add_argument("--selected", required=True)
    qc = base("quote-check", command_quote_check)
    qc.add_argument("--file", required=True)
    rs = commands.add_parser("relaxes-safeguard")
    rs.add_argument("--file", required=True)
    rs.set_defaults(func=command_relaxes_safeguard)
    hsuf = base("historical-sufficiency", command_historical_sufficiency)
    hsuf.add_argument("--selected", required=True)
    hsuf.add_argument("--task", default="")
    return result


def main() -> int:
    args = parser().parse_args()
    try:
        return int(args.func(args))
    except okf.OkfError as exc:
        print(f"memory-lineage:error {exc}", file=sys.stderr)
        return 65


if __name__ == "__main__":
    raise SystemExit(main())
