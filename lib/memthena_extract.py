#!/usr/bin/env python3
"""Memthena extractor: the default reflection provider (`--provider memthena`, also `local`).

Extractive, not generative. The episode is split into sentences; Memthena's own extractor model
(an int8 ONNX sentence classifier, installed with `memthena models install extractor`) scores each
one memory-worthy or not and labels its kind. A kept candidate's statement and quote are the
verbatim sentence, so quote grounding holds by construction. Memthena System One then checks
duplicates and may lower (never raise) confidence when it is very sure a candidate is not worth
keeping; nothing else is consulted. No network, no outside model.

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
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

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
    (P(not keep) >= 0.90).  It then caps confidence just below the auto-promotion floor, so a person
    decides; it never zeroes or raises it.  Otherwise the extractor's probability stands.  With no
    System One keep opinion (no model, or protected text) the cap is 0.89 as before.
    Returns (confidence, lowered)."""
    p = max(0.0, min(1.0, float(p_extract)))
    if s1_keep is None:
        return round(min(p, 0.89), 2), False
    if 1.0 - float(s1_keep) >= S1_SURE:
        cap = round(_promote_floor() - 0.01, 2)
        return round(min(p, cap), 2), p > cap
    return round(p, 2), False


def system_one():
    """(module, predictor) for Memthena System One, or (module, None) when no model is usable."""
    try:
        import memthena_s1 as s1
    except Exception:
        return None, None
    try:
        return s1, s1.load_predictor("bundled")
    except Exception:
        return s1, None


def embedder():
    """The Memthena embedder (lbembed, bundled, pure Python); None if it cannot load."""
    try:
        here = Path(__file__).resolve().parent.parent / "models"
        sys.path.insert(0, str(here))
        from lbembed import LBEmbed  # type: ignore
        return LBEmbed(os.environ.get("LBEMBED_MODEL") or str(here / "lbembed-v2-int4.bin"))
    except Exception:
        return None
    finally:
        if sys.path and sys.path[0] == str(Path(__file__).resolve().parent.parent / "models"):
            sys.path.pop(0)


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
    end = text.find("\n---", 4)
    if end < 0:
        return {}, text
    meta = {}
    for line in text[4:end].splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            meta[k.strip()] = v.strip().strip('"')
    return meta, text[end + 4:].lstrip("\n")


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
        if len(args) != 2:
            print("usage: memthena_extract.py REQUEST_FILE OUT_DIR | segment FILE | score FILE | status", file=sys.stderr)
            return 64
        return run(Path(args[0]), Path(args[1]))
    except ExtractorError as exc:
        print(f"memthena-extractor: {exc}", file=sys.stderr)
        return exc.code


if __name__ == "__main__":
    raise SystemExit(main())
