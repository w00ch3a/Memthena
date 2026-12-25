#!/usr/bin/env python3
"""Memthena extractor: the default reflection provider (`--provider memthena`, also `local`).

Extractive, not generative. The episode is split into sentences; Memthena's own extractor model
(an int8 ONNX sentence classifier, installed with `memthena models install extractor`) scores each
one memory-worthy or not and labels its kind. A kept candidate's statement and quote are the
verbatim sentence, so quote grounding holds by construction. Memthena System One then checks
duplicates and may lower (never raise) confidence when it is very sure a candidate is not worth
keeping; nothing else is consulted. Each candidate also carries Memthena's own commitment decision
(`brain_commitment_action: persist`, or `reverify` plus `brain_reverify_after` for a tentative
memory); the CLI commits it automatically (MEMTHENA_DECISIONS=autonomous, the default). No network, no outside model.

Provider contract: memthena_extract.py REQUEST_FILE OUT_DIR (writes ReviewItem candidates).
Also: memthena_extract.py segment FILE | score FILE | status.
Exit 69 when the model or its runtime (onnxruntime + tokenizers) is missing: it fails closed and
never falls back to another model.

Settings: MEMTHENA_EXTRACTOR_DIR (model folder), MEMTHENA_EXTRACT_THRESHOLD (default: the model's
tuned threshold), MEMTHENA_EXTRACT_MAX (24 candidates per episode), MEMTHENA_S1_THREADS.
"""
from __future__ import annotations

import hashlib
import json
import math
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import core_yaml

HERE = Path(__file__).resolve().parent

PROVIDER_ID = "memthena-extractor"
PROVIDER_VERSION = "1"
MODEL_NAME = "memthena-extractor-int8"
MODEL_FILE = "memthena-extractor.int8.onnx"
FINE_KINDS = ("fact", "decision", "preference", "constraint", "procedure", "reference")
REVIEW_KIND = {"fact": "claim", "decision": "claim", "preference": "claim", "constraint": "claim",
               "procedure": "procedure", "reference": "reference"}
MAX_SOURCE_BYTES = 1024 * 1024
INSTALL_HINT = "run: memthena models install extractor"

SPEAKER_RE = re.compile(
    r"^\s*(?:[-*]\s+)?(?:\*\*|__)?\[?(?P<who>user|assistant|system|tool|human|ai|model|agent|[A-Z][A-Za-z0-9_.-]{0,30})\]?(?:\*\*|__)?\s*:(?:\*\*|__)?\s+(?P<rest>.*)$")
ROLE = {"user": "user", "human": "user", "assistant": "assistant", "ai": "assistant", "model": "assistant", "agent": "assistant",
        "system": "system", "tool": "tool"}
ABBREV = re.compile(r"(?:\b(?:e\.g|i\.e|etc|vs|approx|incl|no|fig|cf|al|Mr|Mrs|Ms|Dr|St|Jr|Sr)\.)$", re.I)
BOUNDARY = re.compile(r"(?<=[.!?])[\"')\]]*\s+(?=[\"'(\[`*]?[A-Z0-9])")


class ExtractorError(Exception):
    def __init__(self, code: int, message: str):
        super().__init__(message)
        self.code = code


# ---------------------------------------------------------------- segmentation (shared with training)

def _protect(text: str) -> tuple[str, list[str]]:
    """Hide inline code and URLs so their dots never end a sentence."""
    keep: list[str] = []

    def stash(match: re.Match) -> str:
        keep.append(match.group(0))
        return f"\x00{len(keep) - 1}\x00"
    text = re.sub(r"`[^`\n]*`", stash, text)
    text = re.sub(r"\bhttps?://\S+", stash, text)
    text = re.sub(r"\b\d+\.\d+", stash, text)
    return text, keep


def _restore(text: str, keep: list[str]) -> str:
    return re.sub(r"\x00(\d+)\x00", lambda m: keep[int(m.group(1))], text)


def sentences(text: str) -> list[str]:
    hidden, keep = _protect(" ".join(text.split()))
    parts: list[str] = []
    start = 0
    for match in BOUNDARY.finditer(hidden):
        piece = hidden[start:match.start()].strip()
        if ABBREV.search(piece):
            continue
        if piece:
            parts.append(piece)
        start = match.end()
    tail = hidden[start:].strip()
    if tail:
        parts.append(tail)
    return [_restore(p, keep) for p in parts]


def segment(text: str) -> list[dict]:
    """[{speaker, role, text, turn}] for every sentence. Headings, rules, fences and frontmatter are skipped."""
    out: list[dict] = []
    lines = text.splitlines()
    if lines and lines[0].strip() == "---":
        try:
            end = lines.index("---", 1)
            lines = lines[end + 1:]
        except ValueError:
            pass
    turn = -1
    speaker, role = "", "note"
    in_fence = False
    buffer: list[str] = []

    def flush() -> None:
        nonlocal buffer
        if buffer:
            for sentence in sentences(" ".join(buffer)):
                if len(sentence) >= 2:
                    out.append({"speaker": speaker, "role": role, "text": sentence, "turn": turn})
        buffer = []
    for raw in lines:
        line = raw.rstrip()
        if line.strip().startswith("```"):
            flush(); in_fence = not in_fence; continue
        if in_fence:
            continue
        stripped = line.strip()
        if not stripped:
            flush(); continue
        if re.match(r"^#{1,6}\s", stripped) or re.fullmatch(r"[-*_=]{3,}", stripped):
            flush(); continue
        match = SPEAKER_RE.match(line)
        if match and (match.group("who").lower() in ROLE or match.group("who")[0].isupper()):
            flush()
            who = match.group("who")
            speaker, role, turn = who, ROLE.get(who.lower(), "user"), turn + 1
            buffer = [match.group("rest")]
            continue
        bullet = re.match(r"^\s*(?:[-*+]|\d+[.)])\s+(.*)$", line)
        if bullet:
            flush()
            if speaker == "":
                turn += 1
            buffer = [bullet.group(1)]
            flush()
            continue
        if speaker == "" and not buffer:
            turn += 1
        buffer.append(stripped)
    flush()
    return out


def render_pair(segs: list[dict], i: int) -> tuple[str, str]:
    """Model input: the sentence with its role, plus neighbouring context."""
    s = segs[i]
    prev = segs[i - 1]["text"] if i > 0 else ""
    nxt = segs[i + 1]["text"] if i + 1 < len(segs) else ""
    return f"[{s['role'].upper()}] {s['text']}", f"[PREV] {prev[:200]} [NEXT] {nxt[:200]}"


# ---------------------------------------------------------------- model

def models_dirs() -> list[Path]:
    dirs = []
    if os.environ.get("MEMTHENA_EXTRACTOR_DIR"):
        return [Path(os.environ["MEMTHENA_EXTRACTOR_DIR"])]
    base = os.environ.get("MEMTHENA_S1_MODELS_DIR") or os.path.join(
        os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share"), "llm-brain", "models")
    dirs.append(Path(base) / MODEL_NAME)
    dirs.append(HERE.parent / "models" / MODEL_NAME)
    # models-optional/ (the release-asset build input) is never used at run time, as for System One 32m.
    return dirs


def installed() -> str:
    for d in models_dirs():
        if all((d / f).is_file() for f in (MODEL_FILE, "meta.json", "tokenizer/tokenizer.json")):
            return str(d)
    return ""


def _sig(x: float) -> float:
    return 1 / (1 + math.exp(-max(-60.0, min(60.0, x))))


class Extractor:
    def __init__(self, folder: str):
        try:
            import numpy  # noqa: F401
            import onnxruntime as ort
            from tokenizers import Tokenizer
        except Exception as exc:
            raise ExtractorError(69, f"the Memthena extractor needs onnxruntime, tokenizers and numpy in this Python ({exc.__class__.__name__}); install them, then {INSTALL_HINT}") from exc
        options = ort.SessionOptions()
        options.intra_op_num_threads = int(os.environ.get("MEMTHENA_S1_THREADS", "1") or 1)
        options.inter_op_num_threads = 1
        meta = json.loads((Path(folder) / "meta.json").read_text(encoding="utf-8"))
        if meta.get("kinds") != list(FINE_KINDS):
            raise ExtractorError(69, f"extractor model at {folder} has an unexpected kind list; {INSTALL_HINT}")
        self.sess = ort.InferenceSession(str(Path(folder) / MODEL_FILE), options, providers=["CPUExecutionProvider"])
        self.tok = Tokenizer.from_file(str(Path(folder) / "tokenizer" / "tokenizer.json"))
        self.tok.enable_truncation(int(meta.get("maxlen", 128)))
        self.temps = meta.get("temps", {})
        self.threshold = float(os.environ.get("MEMTHENA_EXTRACT_THRESHOLD") or meta.get("threshold", 0.5))
        self.tag = meta.get("tag", MODEL_NAME)

    def score(self, pairs: list[tuple[str, str]]) -> list[tuple[float, dict]]:
        import numpy as np
        out = []
        tw, tk = float(self.temps.get("worthy", 1.0)), float(self.temps.get("kind", 1.0))
        for i in range(0, len(pairs), 32):
            chunk = pairs[i:i + 32]
            encs = [self.tok.encode(a, b) for a, b in chunk]
            width = max(len(e.ids) for e in encs)
            ids = np.zeros((len(encs), width), np.int64)
            mask = np.zeros((len(encs), width), np.int64)
            for j, e in enumerate(encs):
                ids[j, :len(e.ids)] = e.ids
                mask[j, :len(e.ids)] = 1
            worthy, kind = self.sess.run(["worthy", "kind"], {"input_ids": ids, "attention_mask": mask})
            for w, k in zip(worthy.tolist(), kind.tolist()):
                z = [v / tk for v in k]
                m = max(z)
                e = [math.exp(v - m) for v in z]
                s = sum(e)
                out.append((_sig(w[0] / tw), {name: e[n] / s for n, name in enumerate(FINE_KINDS)}))
        return out


def load_extractor() -> Extractor:
    folder = installed()
    if not folder:
        raise ExtractorError(69, f"the Memthena extractor model is not installed; {INSTALL_HINT}")
    return Extractor(folder)


# ---------------------------------------------------------------- System One

_WORD = re.compile(r"[a-z0-9]{3,}")


def _overlap(a: str, b: str) -> float:
    x, y = set(_WORD.findall(a.lower())), set(_WORD.findall(b.lower()))
    if not x or not y:
        return 0.0
    return len(x & y) / min(len(x), len(y))


S1_SURE = 0.90   # System One acts only when this sure (the review-policy rule, memthena_s1.review_hook_decision)


def _promote_floor() -> float:
    """The tiered review policy's auto-promotion confidence (MEMTHENA_REVIEW_MIN_CONFIDENCE, default 0.80)."""
    try:
        v = float(os.environ.get("MEMTHENA_REVIEW_MIN_CONFIDENCE", "0.80"))
    except ValueError:
        v = 0.80
    return min(1.0, max(0.5, v))


def s1_confidence(p_extract: float, s1_keep: float | None) -> tuple[float, bool]:
    """Candidate confidence from the extractor, with System One only ever lowering it.

    System One may lower confidence only when it is very sure the candidate is not worth keeping
    (P(not keep) >= 0.90).  It then caps confidence just below the auto-promotion floor and the
    candidate becomes a tentative memory (committed, ranked lower, confirmed by later independent
    evidence or forgotten when its window ends); it never zeroes or raises it.  Otherwise the extractor's probability stands.  With no
    System One keep opinion (no model, or protected text) the cap is 0.89 as before.
    Returns (confidence, lowered)."""
    p = max(0.0, min(1.0, float(p_extract)))
    if s1_keep is None:
        return round(min(p, 0.89), 2), False
    if 1.0 - float(s1_keep) >= S1_SURE:
        cap = round(_promote_floor() - 0.01, 2)
        return round(min(p, cap), 2), p > cap
    return round(p, 2), False


SECURITY_TOPIC = re.compile(r"security|authenticat|credential|secret|password|private key|\bssh\b", re.I)


def decision(c: dict) -> tuple[str, str]:
    """Memthena's commitment decision for one candidate: (action, reason).
    persist = commit as a confirmed memory; reverify = commit as a tentative memory that is
    auto-confirmed by later independent evidence or forgotten when its window ends."""
    if c.get("s1_lowered") or (c.get("s1_keep") is not None and 1.0 - float(c["s1_keep"]) >= S1_SURE):
        return "reverify", "system-one-not-keep"
    if SECURITY_TOPIC.search(c.get("statement", "")):
        return "reverify", "security-topic"
    return "persist", "extractor-confident"


def system_one():
    """(module, predictor) for Memthena System One, or (module, None) when no model is usable."""
    s1 = _CoreS1()
    if not s1.ready:
        return None, None
    return s1, s1


class _CoreS1:
    def __init__(self):
        self.core = None
        here = Path(__file__).resolve().parent.parent
        for candidate in (here / "bin" / "memthena-core", here / "core" / "target" / "release" / "memthena-core"):
            if candidate.is_file() and os.access(candidate, os.X_OK):
                self.core = candidate
                break
        self.ready = self.core is not None and (here / "models" / "memthena-s1-lin" / "memthena-s1-lin.s1lin").is_file()
        self.tag = "memthena-s1-lin"

    def acting(self, _pred):
        return frozenset({"dup"})

    def protected(self, text: str) -> bool:
        proc = subprocess.run([str(self.core), "s1", "protected"], input=text, text=True, capture_output=True, check=False)
        return proc.returncode == 0

    def _p(self, _pred, head: str, pairs):
        lines = []
        for left, right in pairs:
            lines.append(left.replace("\t", " ").replace("\n", " ") + "\t" + ("" if right is None else right.replace("\t", " ").replace("\n", " ")))
        proc = subprocess.run([str(self.core), "s1", "prob", head], input="\n".join(lines) + "\n", text=True, capture_output=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError("s1 failed")
        return [float(line) for line in proc.stdout.splitlines() if line]


def embedder():
    """The Memthena embedder (lbembed, bundled); None if it cannot load."""
    try:
        here = Path(__file__).resolve().parent.parent
        model = Path(os.environ.get("LBEMBED_MODEL") or str(here / "models" / "lbembed-v2-int4.bin"))
        if not model.is_file():
            return None
        core = None
        for candidate in (
            here / "bin" / "memthena-core",
            here / "core" / "target" / "release" / "memthena-core",
        ):
            if candidate.is_file() and os.access(candidate, os.X_OK):
                core = candidate
                break
        if core is None:
            return None
        return _CoreEmbed(core, model)
    except Exception:
        return None


class _CoreEmbed:
    def __init__(self, core: Path, model: Path):
        self.core = core
        self.model = model

    def embed(self, text: str) -> list[float]:
        env = os.environ.copy()
        env["LBEMBED_MODEL"] = str(self.model)
        proc = subprocess.run(
            [str(self.core), "lbembed", "--stdin"],
            input=text,
            text=True,
            capture_output=True,
            env=env,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError("lbembed failed")
        return [float(part) for part in proc.stdout.split()]


def _cos(a, b) -> float:
    na = math.sqrt(sum(x * x for x in a)); nb = math.sqrt(sum(y * y for y in b))
    return sum(x * y for x, y in zip(a, b)) / (na * nb) if na and nb else 0.0


def judge(cands: list[dict]) -> tuple[list[dict], str, str]:
    """System One keep (confidence) and duplicate checks, then Memthena-embedder near-duplicate
    merging (an assistant restating the user). Protected text never reaches System One."""
    s1, pred = system_one()
    emb = embedder()
    try:
        dup_cos = float(os.environ.get("MEMTHENA_EXTRACT_DUP_COS", "0.75"))
    except ValueError:
        dup_cos = 0.75
    vec = {}
    def v(c):
        if id(c) not in vec:
            vec[id(c)] = emb.embed(c["statement"]) if emb is not None else None
        return vec[id(c)]
    heads = s1.acting(pred) if (s1 and pred is not None) else frozenset()
    kept: list[dict] = []
    for c in cands:
        prot = bool(s1 and s1.protected(c["statement"]))
        c["protected"] = prot
        keep = None
        if "keep" in heads and not prot:
            text = f"[TYPE] ReviewItem [TITLE] {c['title']} [META] review=proposed sens=internal auth=provider [BODY] {c['statement'][:600]}"
            try:
                keep = s1._p(pred, "keep", [(text, None)])[0]
            except Exception:
                keep = None
        c["s1_keep"] = keep
        dup_of = None
        for k in kept:
            if _overlap(c["statement"], k["statement"]) >= 0.6:
                dup_of = k
                break
            if emb is not None and _cos(v(c), v(k)) >= dup_cos:
                dup_of = k
                break
            if "dup" in heads and not prot and not k["protected"]:
                try:
                    p = s1._p(pred, "dup", [(f"[TYPE] ReviewItem [TITLE] {c['title']} [BODY] {c['statement'][:600]}",
                                             f"[TITLE] {k['title']} [BODY] {k['statement'][:400]}")])[0]
                except Exception:
                    p = 0.0
                if p >= 0.9:
                    dup_of = k
                    break
        if dup_of is not None:
            # keep the user's wording over an assistant restatement, else the first
            if dup_of["role"] != "user" and c["role"] == "user":
                kept[kept.index(dup_of)] = c
            continue
        kept.append(c)
    for c in kept:
        conf, lowered = s1_confidence(c["p_extract"], c["s1_keep"])
        c["s1_lowered"] = lowered
        c["confidence"] = round(max(0.0, min(1.0, conf)), 2)
        c["risk"] = "medium" if c["protected"] else "low"
    return kept, (pred.tag if pred is not None else "none"), ("lbembed-v2-int4" if emb is not None else "none")


# ---------------------------------------------------------------- provider

def split_frontmatter(text: str) -> tuple[dict, str]:
    if not text.startswith("---\n"):
        return {}, text
    try:
        meta, body = core_yaml.parse_lines(text)
    except core_yaml.CoreYamlError:
        return {}, text
    return meta, body.lstrip("\n")


def load_episode(request_path: Path) -> tuple[str, str]:
    text = request_path.read_text(encoding="utf-8")
    _meta, body = split_frontmatter(text)
    marker = body.find("\n## Episode\n")
    if marker < 0:
        raise ExtractorError(65, "request has no Episode section")
    episode_text = body[marker + len("\n## Episode\n"):].lstrip("\n")
    meta, episode_body = split_frontmatter(episode_text)
    episode_id = meta.get("brain_episode_id", "")
    if not re.fullmatch(r"[A-Za-z0-9_.:-]+", episode_id or ""):
        raise ExtractorError(65, "request episode has no valid brain_episode_id")
    source_ref = meta.get("brain_source_ref", "")
    project_dir = request_path.resolve().parent.parent
    if source_ref.startswith("sources/") and ".." not in source_ref.split("/"):
        source = project_dir / source_ref
        try:
            if source.is_file() and not source.is_symlink():
                return episode_id, source.read_bytes()[:MAX_SOURCE_BYTES].decode("utf-8", errors="replace")
        except OSError:
            pass
    return episode_id, episode_body


SECRET_HINT = re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----|(?<![A-Za-z0-9_])(?:sk-|AKIA|gh[pousr]_|xox[baprs]-)[A-Za-z0-9_-]{8,}|(?:api[_-]?key|secret|password|passwd|token)\s*[:=]", re.I)


def extract(text: str, ex: Extractor) -> list[dict]:
    segs = segment(text)
    if not segs:
        return []
    scores = ex.score([render_pair(segs, i) for i in range(len(segs))])
    cands = []
    for s, (p, kinds) in zip(segs, scores):
        if p < ex.threshold or SECRET_HINT.search(s["text"]) or len(s["text"]) < 12:
            continue
        fine = max(kinds, key=kinds.get)
        words = s["text"].split()
        title = " ".join(words[:10]).rstrip(".,;:") + ("..." if len(words) > 10 else "")
        cands.append({"text": s["text"], "statement": s["text"], "quote": s["text"], "title": title[:120],
                      "fine": fine, "kind": REVIEW_KIND[fine], "kind_p": round(kinds[fine], 3), "p_extract": p,
                      "role": s["role"], "speaker": s["speaker"]})
    return cands


def q(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)


def render(c: dict, episode_id: str, tag: str, s1_tag: str) -> str:
    lines = [
        "---", "type: ReviewItem", f"title: {q(c['title'])}", f"brain_review_kind: {c['kind']}",
        f"brain_confidence: {c['confidence']:.2f}", f"brain_risk: {c['risk']}", "brain_sensitivity: internal",
        "brain_loading_temperature: warm", "brain_source_authority: provider", "brain_authority_origin: provider",
        f"brain_provider_id: {PROVIDER_ID}", f"brain_provider_version: {q(PROVIDER_VERSION)}",
        f"brain_provenance: {q('episode://' + episode_id)}", f"brain_evidence_quote: {q(c['quote'])}",
        f"brain_writer_model: {q(tag)}", f"brain_extract_kind: {c['fine']}",
        f"brain_extract_score: {c['p_extract']:.3f}",
        f"brain_system_one: {q(s1_tag + (' (no keep opinion)' if c['s1_keep'] is None else ' (lowered: not keep)' if c.get('s1_lowered') else ''))}",
    ]
    # The window end (brain_reverify_after) is set by the CLI when it commits, so the
    # candidate bytes, and its id, stay the same on a re-run.
    action, reason = decision(c)
    lines += [f"brain_commitment_action: {action}", f"brain_commitment_reason: {q(reason)}"]
    lines += [
        "---", f"# {c['title']}", "", c["statement"], "",
    ]
    return "\n".join(lines)


def run(request_path: Path, out_dir: Path) -> int:
    try:
        episode_id, text = load_episode(request_path)
    except (OSError, UnicodeDecodeError) as exc:
        raise ExtractorError(65, f"cannot read request: {exc}") from exc
    ex = load_extractor()
    cands, s1_tag, emb_tag = judge(extract(text, ex))
    limit = int(os.environ.get("MEMTHENA_EXTRACT_MAX", "24") or 24)
    cands = sorted(cands, key=lambda c: -c["confidence"])[:max(1, limit)]
    out_dir.mkdir(parents=True, exist_ok=True)
    for c in cands:
        digest = hashlib.sha256((episode_id + "\0" + c["quote"]).encode("utf-8")).hexdigest()[:12]
        fd, tmp = tempfile.mkstemp(dir=str(out_dir), prefix=".tmp.")
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(render(c, episode_id, ex.tag, s1_tag))
        os.replace(tmp, out_dir / f"extract_{digest}.md")
    print(f"memthena-extractor=ok episode={episode_id} sentences={len(segment(text))} candidates={len(cands)} system_one={s1_tag} embedder={emb_tag}", file=sys.stderr)
    return 0


# ---------------------------------------------------------------- autonomous merge / confirm

def _meta_body(path: Path) -> tuple[dict, str]:
    try:
        meta, body = split_frontmatter(path.read_text(encoding="utf-8", errors="replace"))
    except OSError:
        return {}, ""
    lines = [ln for ln in body.splitlines() if not ln.startswith("# ")]
    return meta, "\n".join(lines).strip()


def _norm(text: str) -> str:
    return " ".join(re.findall(r"[a-z0-9]+", text.lower()))


def _episode_source_hash(project: Path, episode_ref: str) -> str:
    if not episode_ref.startswith("episode://"):
        return ""
    want = episode_ref[len("episode://"):]
    for ep in (project / "episodes").rglob("*.md"):
        meta, _ = split_frontmatter(ep.read_text(encoding="utf-8", errors="replace")[:4000])
        if meta.get("brain_episode_id") == want:
            return meta.get("brain_source_hash_sha256") or meta.get("brain_source_hash") or ""
    return ""


def record_origins(project: Path, meta: dict) -> list[str]:
    """The episodes behind a canonical record: its review's provenance plus its corroborating sources."""
    out = []
    prov = meta.get("brain_provenance", "")
    if prov.startswith("review://"):
        rmeta, _ = _meta_body(project / "review" / (prov[len("review://"):] + ".md"))
        if rmeta.get("brain_provenance"):
            out.append(rmeta["brain_provenance"])
    elif prov:
        out.append(prov)
    for part in (meta.get("brain_corroborating_sources") or "").split(","):
        if part.strip():
            out.append(part.strip())
    return out


# ------------------------------------------------------- contradictions
# Free-text facts carry no state key, so a changed value would otherwise sit next to the old one.
# Candidates come from the Memthena embedder (cosine >= MEMTHENA_CONTRADICT_COS, default 0.70);
# whether two facts really disagree is a deterministic check, tuned to keep false positives low:
#   negation   one says "not/never/no" and the rest is the same words;
#   stopped    the newer one says "no longer / any more / instead of / stopped / replaced" about
#              mostly the same words;
#   value      the same sentence with only a small "value" changed: a number or version, a weekday
#              or month, a Name, an identifier (stg-main), or any word when the newer fact says
#              "now / moved / switched / changed / migrated".
# Three structural checks need no cosine (a changed holder or team reads differently enough
# that the embedder can score it low), so they run against every current record:
#   holder     a single-holder role changed hands: the same role (owns, leads, manages,
#              maintains, is responsible / on call for, is in charge of) of the same object with
#              a different person ("Jules owns the docs portal" -> "Tom owns the docs portal").
#              Co-holders ("Jules and Tom own X") and one person holding two things stay compatible.
#   moved      a person moved: "Tom moved to / joined / switched to the mobile team" replaces an
#              earlier "Tom works on / is on / is in / joined <another team>".
#   days       the same subject and attribute with a changed set of days or months
#              ("Tuesdays and Thursdays" -> "Tuesdays", or -> "Mondays and Wednesdays").
# "also / too / as well / additionally / both" means compatible: never a contradiction.
CONTRADICT_COS = 0.70
_NEG = {"not", "no", "never", "none", "nobody", "nothing", "neither", "nor", "without"}
_STOP_CUES = re.compile(r"\bno longer\b|\bany ?more\b|\binstead of\b|\bstopped\b|\breplaced\b|\bdropped\b", re.I)
_CHANGE_CUES = re.compile(r"\bnow\b|\bmoved\b|\bswitched\b|\bchanged\b|\bmigrated\b|\bno longer\b|\bany ?more\b|\binstead\b", re.I)
_NOT_CHANGE = re.compile(r"\bfrom now on\b|\bfor now\b|\bright now\b|\bjust now\b|\bby now\b|\bnow and then\b", re.I)
_COMPAT_CUES = re.compile(r"\balso\b|\btoo\b|\bas well\b|\badditionally\b|\bboth\b|\bin addition\b", re.I)
_STOPWORDS = {"the", "a", "an", "to", "of", "on", "in", "for", "and", "or", "is", "are", "was", "were", "be", "been",
              "it", "its", "we", "our", "us", "with", "at", "by", "as", "that", "this", "these", "those", "just",
              "only", "will", "still", "has", "have", "had", "do", "does", "did", "there", "their", "they",
              "now", "longer", "any", "more", "anymore", "instead", "so", "then", "from", "into", "after", "before"}
_DAYS = {"monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "january", "february",
         "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
         "weekday", "weekend", "daily", "weekly", "monthly", "nightly", "am", "pm"}
_TOKEN = re.compile(r"[A-Za-z0-9][A-Za-z0-9._/-]*[A-Za-z0-9]|[A-Za-z0-9]")


def _tokens(text: str) -> tuple[list[str], set[str], int]:
    """(content tokens lower-case, value-like tokens lower-case, negation count)."""
    text = re.sub(r"n't\b", " not", text)
    content, values, neg = [], set(), 0
    first = True
    for raw in _TOKEN.findall(text):
        low = raw.lower()
        if low in _NEG:
            neg += 1
            first = False
            continue
        if low in _STOPWORDS:
            first = False
            continue
        content.append(low)
        stem = low[:-1] if low.endswith("s") else low
        if (any(ch.isdigit() for ch in raw) or stem in _DAYS or low in _DAYS
                or any(ch in raw for ch in "-_./") or (raw[0].isupper() and not first)):
            values.add(low)
        first = False
    return content, values, neg


_NAME = r"[A-Z][a-z]+(?:['-][A-Za-z]+)?(?:\s+[A-Z][a-z]+)?"
_NOT_PEOPLE = {"the", "we", "i", "you", "they", "it", "this", "that", "our", "my", "your", "their", "its", "every",
               "each", "all", "any", "nobody", "someone", "everyone", "he", "she", "there", "here", "who", "which"}
_DISCOURSE = re.compile(r"^(?:(?:also|so|and|but|ok|okay|noted|understood|got it|right|fyi|btw|heads up|update|note|"
                        r"reminder|quick note|for the record|just so you know|as of today|today)\b[\s,:.!-]*)+", re.I)
_ROLE = [("own", r"owns|own|is the owner of|are the owners of"), ("lead", r"leads|lead|is the lead (?:on|for|of)|heads"),
         ("manage", r"manages|manage"), ("maintain", r"maintains|maintain"),
         ("responsible", r"is responsible for|are responsible for|is accountable for|is in charge of|are in charge of"),
         ("oncall", r"is on[- ]call for|are on[- ]call for|is on[- ]call")]
_ROLE_RE = re.compile(r"^(?P<who>" + _NAME + r"(?:\s*(?:,|\band\b|&)\s*" + _NAME + r")*)\s+(?:now\s+|still\s+|currently\s+|officially\s+)?"
                      r"(?P<verb>" + "|".join(f"(?:{v})" for _, v in _ROLE) + r")\b\s*(?P<obj>[^.;!?]*)")
_MOVE_RE = re.compile(r"^(?P<who>" + _NAME + r")\s+(?:has\s+|have\s+|just\s+|recently\s+|now\s+|officially\s+)*"
                      r"(?P<verb>moved|switched|transferred|rotated|went|is moving|was moved|is joining|joined|has joined)"
                      r"(?:\s+over)?(?:\s+(?:to|into|onto|across to))?\s+(?P<team>[^.;!?]*)")
_SEAT_RE = re.compile(r"^(?P<who>" + _NAME + r")\s+(?:now\s+|still\s+|currently\s+)*"
                      r"(?:(?:works|worked|sits|sat|belongs)\s+(?:on|in|with|for|to)|(?:is|was)\s+(?:on|in|with|part of|a member of)"
                      r"|joined|moved\s+(?:to|into))\s+(?P<team>[^.;!?]*)")
_TEAM_FILLER = {"team", "squad", "group", "crew", "org", "department", "dept", "now", "today", "these", "days", "again"}
_OBJ_TAIL = re.compile(r"\b(?:now|too|also|as well|these days|going forward|from now on|again|for now|for the moment)\b.*$", re.I)
_DAY_NAMES = {"monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "weekday", "weekend",
              "january", "february", "march", "april", "may", "june", "july", "august", "september", "october",
              "november", "december"}


def _clauses(text: str) -> list[str]:
    out = []
    for part in re.split(r"[.;:!?]\s+|\s+-\s+|^\s*|\s*\n\s*", text):
        part = _DISCOURSE.sub("", part.strip()).strip(" ,")
        if part:
            out.append(part)
    return out


def _words(text: str, drop: set[str] | None = None) -> frozenset[str]:
    drop = drop or set()
    return frozenset(w for w in (t.lower() for t in _TOKEN.findall(text)) if w not in _STOPWORDS and w not in drop and w not in _NEG)


def _people(who: str) -> list[str] | None:
    names = [n.strip().lower() for n in re.split(r"\s*(?:,|\band\b|&)\s*", who) if n.strip()]
    if not names or any(n.split()[0] in _NOT_PEOPLE for n in names):
        return None
    return names


def _roles(text: str) -> list[tuple[tuple[str, ...], str, frozenset[str]]]:
    """(holders, role class, object words) for each "Name owns X" style clause."""
    out = []
    for clause in _clauses(text):
        m = _ROLE_RE.match(clause)
        if not m:
            continue
        who = _people(m.group("who"))
        if who is None:
            continue
        verb = m.group("verb").lower()
        role = next(name for name, pat in _ROLE if re.fullmatch(pat, verb))
        obj = _words(_OBJ_TAIL.sub("", m.group("obj")))
        if obj:
            out.append((tuple(who), role, obj))
    return out


def _seat(text: str, moving: bool) -> list[tuple[str, frozenset[str]]]:
    """(person, team words) for "Tom moved to the mobile team" (moving) or "Tom works on payments"."""
    out = []
    for clause in _clauses(text):
        m = (_MOVE_RE if moving else _SEAT_RE).match(clause)
        if not m:
            continue
        who = _people(m.group("who"))
        team = _words(_OBJ_TAIL.sub("", m.group("team")), _TEAM_FILLER)
        if who and len(who) == 1 and team:
            out.append((who[0], team))
    return out


def _day_set(text: str) -> tuple[frozenset[str], frozenset[str]]:
    """(days or months named, the remaining content words)."""
    days, rest = set(), set()
    for w in _tokens(" ".join(_clauses(text)))[0]:
        stem = w[:-1] if w.endswith("s") else w
        (days if stem in _DAY_NAMES else rest).add(stem if stem in _DAY_NAMES else w)
    return frozenset(days), frozenset(rest)


def structural_contradiction(new: str, old: str) -> str:
    """holder / moved / days (see above); "" when none applies. Needs no embedder."""
    if _COMPAT_CUES.search(new):
        return ""
    for holders_n, role_n, obj_n in _roles(new):
        for holders_o, role_o, obj_o in _roles(old):
            if role_n == role_o and obj_n == obj_o and len(holders_n) == 1 and len(holders_o) == 1 and holders_n != holders_o:
                return "holder"
    moves = _seat(new, True)
    if moves:
        seats = _seat(old, False) + _seat(old, True)
        for who, team in moves:
            for who_o, team_o in seats:
                if who == who_o and team != team_o and not (team <= team_o or team_o <= team):
                    return "moved"
    dn, rn = _day_set(new)
    do, ro = _day_set(old)
    negn, nego = _tokens(new)[2] % 2, _tokens(old)[2] % 2
    # Two "never on <day>" rules add up (blackout days); they do not replace each other.
    if dn and do and dn != do and negn == nego and not negn:
        shared = rn & ro
        if len(shared) >= 2 and len(shared) / min(len(rn), len(ro)) >= 0.75:
            return "days"
    return ""


def contradicts(new: str, old: str, near: bool = True) -> str:
    """Why the newer statement contradicts the older one, or "" (compatible or unrelated).
    near: the two are Memthena-embedder neighbours (cosine >= MEMTHENA_CONTRADICT_COS); the
    word-level rules (negation, stopped, value) need it, the structural ones do not."""
    if _COMPAT_CUES.search(new):
        return ""
    why = structural_contradiction(new, old)
    if why or not near:
        return why
    cn, vn, negn = _tokens(new)
    co, vo, nego = _tokens(old)
    sn, so = set(cn), set(co)
    shared = sn & so
    if not sn or not so:
        return ""
    overlap = len(shared) / min(len(sn), len(so))
    dn, do = sn - so, so - sn
    if (negn % 2) != (nego % 2) and not dn and not do and len(shared) >= 2:
        return "negation"
    if _STOP_CUES.search(new) and not _STOP_CUES.search(old) and len(shared) >= 3 and overlap >= 0.75:
        # What stopped must be what the older fact says ("we no longer use Redis ..."), not
        # something new the fact adds ("runs on Postgres 16, not MySQL any more").
        clause = next((c for c in re.split(r"[,;:.()]", new) if _STOP_CUES.search(c)), "")
        stopped = set(_tokens(clause)[0])
        if len(stopped & shared) >= 2 and len(stopped & shared) > len(stopped & dn):
            return "stopped"
    if (negn % 2) == (nego % 2) and dn and do and len(dn) <= 3 and len(do) <= 3 and len(shared) >= 3 and overlap >= 0.6:
        days_only = all((w[:-1] if w.endswith("s") else w) in _DAY_NAMES for w in dn | do)
        if dn <= vn and do <= vo and not (negn % 2 and days_only):
            return "value"
    if (negn % 2) == (nego % 2) and dn and do and len(dn) <= 2 and len(do) <= 2 and len(shared) >= 3 and overlap >= 0.6:
        # A change word ("now", "moved", "switched") allows a plain-word value, but only about
        # the same subject (the first two content words match): "from now on" or "for now" is not one.
        if _CHANGE_CUES.search(_NOT_CHANGE.sub(" ", new)) and cn[:2] == co[:2]:
            return "value"
    return ""


def superseded_refs(project: Path) -> set[str]:
    """Records another record already replaces (brain_supersedes): history, not current."""
    out: set[str] = set()
    okf_dir = project / "okf"
    for rec in okf_dir.rglob("*.md") if okf_dir.is_dir() else []:
        meta, _ = _meta_body(rec)
        for part in re.split(r"[,\[\]]", str(meta.get("brain_supersedes") or "")):
            ref = part.strip().strip("\"'")
            if ref:
                out.add(ref)
                out.add(Path(ref).stem)
        if str(meta.get("status") or "").strip("\"'") == "deprecated" and str(meta.get("superseded_by") or "").strip("\"'"):
            out.add(rec.relative_to(project).as_posix())
            out.add(rec.stem)
    return out


# ------------------------------------------------------- audience scope
# Matching reads other records, so it must never cross an audience boundary: a candidate may
# only merge into, confirm, contradict or replace a record that has the same visibility, and
# an owner-only record is never merged into, replaced by or named back to a lower audience.
# The key is owner-only status (brain_owner_only, private or restricted sensitivity, a
# this-owner / this-agent share scope, secret-bearing text, or a health, privacy, legal or
# finance topic: the same topics the autonomous commit marks private) plus the brain_principal,
# brain_audience and share scope fields. Equal keys match; anything else never does.
_OWNER_TOPIC = re.compile(r"health|clinical|medical|medication|privacy|private life|legal|lawyer|finance|financial|payment|tax\b|bank", re.I)


def _scalar(value) -> str:
    return str(value or "").strip().strip("\"'").strip()


def _ids(value) -> tuple[str, ...]:
    text = str(value or "").replace("[", "").replace("]", "").replace('"', "").replace("'", "")
    return tuple(sorted({part.strip() for part in text.split(",") if part.strip()}))


def audience_key(meta: dict, body: str) -> tuple:
    from secret_patterns import SECRET

    share = _scalar(meta.get("brain_share_scope"))
    if share == "all-agents":
        share = ""
    owner = (
        _scalar(meta.get("brain_owner_only")).lower() == "true"
        or _scalar(meta.get("brain_sensitivity") or meta.get("sensitivity")).lower() in ("private", "restricted")
        or share in ("this-owner", "this-agent")
        or bool(SECRET.search(body))
        or bool(_OWNER_TOPIC.search(f"{meta.get('title', '')}\n{body}"))
    )
    principal = set(_ids(meta.get("brain_principal")))
    if owner:
        principal.discard(os.environ.get("MEMTHENA_OWNER_PRINCIPAL", ""))
    return (owner, tuple(sorted(principal)), _ids(meta.get("brain_audience")), share,
            _scalar(meta.get("brain_share_owner")), _scalar(meta.get("brain_share_agent")))


def decide(candidate: Path) -> str:
    """Memthena's decision for a candidate from any other provider (bring-your-own model, a
    command provider, an agent): `ACTION<TAB>REASON<TAB>CONFIDENCE`. Memthena's own models judge it;
    the provider's own confidence may only lower the result (no outside model rates itself).
    reverify (tentative, capped just below the floor) when System One is at least 0.90 sure it is not
    worth keeping, the text is a security topic, the provider marks it high risk, doubts it (below
    the floor) or asks for re-verification; otherwise persist, capped at 0.89."""
    meta, body = _meta_body(candidate)
    floor = _promote_floor()
    try:
        given = float(str(meta.get("brain_confidence") or meta.get("confidence") or "0.85").strip("\"'"))
    except ValueError:
        given = 0.85
    given = max(0.0, min(1.0, given))
    asked = str(meta.get("brain_commitment_action") or "").strip("\"'")
    keep = None
    s1, pred = system_one()
    if s1 and pred is not None and "keep" in s1.acting(pred) and not s1.protected(body):
        text = f"[TYPE] ReviewItem [TITLE] {meta.get('title', '')} [META] review=proposed sens=internal auth=provider [BODY] {body[:600]}"
        try:
            keep = s1._p(pred, "keep", [(text, None)])[0]
        except Exception:
            keep = None
    cap = round(floor - 0.01, 2)
    if keep is not None and 1.0 - float(keep) >= S1_SURE:
        action, reason = "reverify", "system-one-not-keep"
    elif SECURITY_TOPIC.search(body):
        action, reason = "reverify", "security-topic"
    elif str(meta.get("brain_risk") or meta.get("risk") or "").strip("\"'") == "high":
        action, reason = "reverify", "high-risk"
    elif asked in ("ask", "reverify", "use-now"):
        action, reason = "reverify", f"provider-{asked}"
    elif given < floor:
        action, reason = "reverify", "provider-unsure"
    else:
        action, reason = "persist", "system-one-keep" if keep is not None else "provider-confident"
    conf = min(given, cap) if action == "reverify" else min(given, 0.89)
    return f"{action}\t{reason}\t{conf:.2f}"


def stale(new_record: Path, project: Path) -> list[str]:
    """Tentative records (brain_commitment_action: reverify) that still carry the value a
    newly committed record replaced: the same contradiction rules, the structural ones without
    a cosine floor. One relative path per line; no record text."""
    nmeta, nbody = _meta_body(new_record)
    if not nbody:
        return []
    nkey = audience_key(nmeta, nbody)
    try:
        contra_cos = float(os.environ.get("MEMTHENA_CONTRADICT_COS", str(CONTRADICT_COS)))
    except ValueError:
        contra_cos = CONTRADICT_COS
    emb = embedder()
    nvec = emb.embed(nbody) if emb is not None else None
    out = []
    for sub in ("claims", "procedures", "references"):
        for rec in sorted((project / "okf" / sub).glob("*.md")):
            if rec.resolve() == new_record.resolve():
                continue
            meta, body = _meta_body(rec)
            if not body or str(meta.get("brain_commitment_action", "")).strip("\"'") != "reverify" or meta.get("brain_state_key"):
                continue
            if audience_key(meta, body) != nkey:
                continue
            near = nvec is not None and _cos(nvec, emb.embed(body)) >= contra_cos
            if contradicts(nbody, body, near=near):
                out.append(rec.relative_to(project).as_posix())
    return out


def match(candidate: Path, project: Path) -> str:
    """Best existing canonical record this candidate repeats, for automatic merging.
    Output (one line, no record text): `dup<TAB>REL<TAB>SCORE<TAB>INDEPENDENT<TAB>TENTATIVE` or `none`.
    A duplicate is the same normalised statement, Memthena-embedder cosine >= MEMTHENA_MERGE_COS
    (default 0.85), or System One dup >= 0.90 (never on protected text).
    A contradiction (see `contradicts`, embedder cosine >= MEMTHENA_CONTRADICT_COS) wins over a
    near-duplicate, since a changed value reads almost the same:
    `contra<TAB>REL<TAB>SCORE<TAB>REASON`. An exact repeat of some other current record still merges.
    Only records with the candidate's own audience key (see `audience_key`) are considered."""
    cmeta, cbody = _meta_body(candidate)
    if not cbody:
        return "none"
    # Lineage (a state key, a replacement, a conflict) is the promotion gate's job:
    # its belief check, superseded-repeat and flip-flop rules settle those, not a merge.
    if any(cmeta.get(k) for k in ("brain_state_key", "brain_supersedes", "brain_version_of", "brain_conflicts")):
        return "none"
    try:
        merge_cos = float(os.environ.get("MEMTHENA_MERGE_COS", "0.85"))
    except ValueError:
        merge_cos = 0.85
    try:
        contra_cos = float(os.environ.get("MEMTHENA_CONTRADICT_COS", str(CONTRADICT_COS)))
    except ValueError:
        contra_cos = CONTRADICT_COS
    retracted = {p.stem for p in (project / "okf" / "retractions").glob("*.md")}
    replaced = superseded_refs(project)
    contra = None
    emb = embedder()
    s1, pred = system_one()
    heads = s1.acting(pred) if (s1 and pred is not None) else frozenset()
    cvec = emb.embed(cbody) if emb is not None else None
    cprot = bool(s1 and s1.protected(cbody))
    ckey = audience_key(cmeta, cbody)
    best = None
    for sub in ("claims", "procedures", "references"):
        for rec in sorted((project / "okf" / sub).glob("*.md")):
            if rec.stem in retracted or rec.stem in replaced or rec.relative_to(project).as_posix() in replaced:
                continue
            meta, body = _meta_body(rec)
            if not body or meta.get("status", "stable") != "stable":
                continue
            if meta.get("brain_state_key"):
                continue
            if audience_key(meta, body) != ckey:
                continue
            score = 1.0 if _norm(body) == _norm(cbody) else 0.0
            if score < 1.0 and cvec is not None:
                score = max(score, _cos(cvec, emb.embed(body)))
            if score < 1.0:
                why = contradicts(cbody, body, near=score >= contra_cos)
                if why:
                    # A confirmed record is the one to replace; tentative copies of the same old
                    # value are then forgotten with it (see `stale`).
                    rank = (str(meta.get("brain_commitment_action", "")).strip("\"'") != "reverify", score)
                    if contra is None or rank > contra[3]:
                        contra = (score, rec, why, rank)
                    continue
            if score < merge_cos and "dup" in heads and not cprot and not s1.protected(body):
                try:
                    p = s1._p(pred, "dup", [(f"[TYPE] ReviewItem [TITLE] {cmeta.get('title', '')} [BODY] {cbody[:600]}",
                                             f"[TITLE] {meta.get('title', '')} [BODY] {body[:400]}")])[0]
                    if p >= S1_SURE:
                        score = max(score, merge_cos)
                except Exception:
                    pass
            if score >= merge_cos and (best is None or score > best[0]):
                best = (score, rec, meta)
    if contra is not None and (best is None or best[0] < 1.0):
        return f"contra\t{contra[1].relative_to(project).as_posix()}\t{contra[0]:.3f}\t{contra[2]}"
    if best is None:
        return "none"
    score, rec, meta = best
    origins = record_origins(project, meta)
    cprov = cmeta.get("brain_provenance", "")
    chash = _episode_source_hash(project, cprov)
    hashes = {h for h in (_episode_source_hash(project, o) for o in origins) if h}
    independent = bool(cprov) and cprov not in origins and not (chash and chash in hashes)
    tentative = meta.get("brain_commitment_action", "") == "reverify"
    return f"dup\t{rec.relative_to(project).as_posix()}\t{score:.3f}\t{int(independent)}\t{int(tentative)}"


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    try:
        if args[:1] == ["status"]:
            folder = installed()
            state = "installed" if folder else "absent"
            runtime = "ok"
            try:
                import numpy, onnxruntime, tokenizers  # noqa: F401
            except Exception:
                runtime = "missing"
            print(f"extractor={state} runtime={runtime}")
            return 0
        if args[:1] == ["segment"] and len(args) == 2:
            for s in segment(Path(args[1]).read_text(encoding="utf-8")):
                print(json.dumps(s, ensure_ascii=False))
            return 0
        if args[:1] == ["score"] and len(args) == 2:
            ex = load_extractor()
            cands, s1_tag, emb_tag = judge(extract(Path(args[1]).read_text(encoding="utf-8"), ex))
            for c in cands:
                print(json.dumps({k: c[k] for k in ("fine", "kind", "confidence", "p_extract", "s1_keep", "s1_lowered", "role", "text")}, ensure_ascii=False))
            return 0
        if args[:1] == ["decide"] and len(args) == 2:
            print(decide(Path(args[1])))
            return 0
        if args[:1] == ["stale"] and len(args) == 3:
            for rel in stale(Path(args[1]), Path(args[2])):
                print(rel)
            return 0
        if args[:1] == ["contradicts"] and len(args) == 3:
            print(contradicts(args[1], args[2]) or "compatible")
            return 0
        if args[:1] == ["audience-key"] and len(args) == 2:
            ameta, abody = _meta_body(Path(args[1]))
            print(json.dumps(audience_key(ameta, abody), ensure_ascii=False))
            return 0
        if args[:1] == ["match"] and len(args) == 3:
            print(match(Path(args[1]), Path(args[2])))
            return 0
        if len(args) != 2:
            print("usage: memthena_extract.py REQUEST_FILE OUT_DIR | segment FILE | score FILE | match CANDIDATE PROJECT_DIR | audience-key RECORD | decide CANDIDATE | contradicts NEW OLD | stale RECORD PROJECT_DIR | status", file=sys.stderr)
            return 64
        return run(Path(args[0]), Path(args[1]))
    except ExtractorError as exc:
        print(f"memthena-extractor: {exc}", file=sys.stderr)
        return exc.code


if __name__ == "__main__":
    raise SystemExit(main())
