#!/usr/bin/env python3
"""Claim projection for one evidence view. Same text as the CLI helper."""

from __future__ import annotations

import re
import sys
from pathlib import Path

import re as _rs_re

_RS_FORWARD = _rs_re.compile(r"^\s*(?:-{2,}\s*forwarded message\s*-{2,}|begin forwarded message:?|-{2,}\s*original message\s*-{2,}|fwd?:.*)\s*$", _rs_re.I)
_RS_WROTE = _rs_re.compile(r"^\s*On\b.{0,160}?([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,2})\s*(?:<[^>]*>)?\s*wrote:\s*$")
_RS_FROM = _rs_re.compile(r"^\s*From:\s*\"?([^<\"\n]+?)\"?\s*(?:<[^>]*>)?\s*$", _rs_re.I)
_RS_SPEAKER = _rs_re.compile(r"^###\s+\d+\.\s+speaker:\s*([\w-]+)\s*$", _rs_re.I)
_RS_ROLE = _rs_re.compile(r"^[ \t>]*(?:\(quoted\)\s*)?(?:\[(?:user|human|assistant|ai|system|developer|tool)\]|(?:user|human|assistant|ai|system|developer|tool))[ \t]*:", _rs_re.I)
_RS_NAMED = _rs_re.compile(r"^[ \t>]*([A-Z][a-z]+(?:[ \t]+[A-Z][a-z]+)?)[ \t]*:[ \t]+(?=\S)")
_RS_NOT_NAMES = {"note", "notes", "re", "subject", "from", "to", "date", "cc", "bcc", "todo", "update", "ps", "summary", "question", "answer", "edit", "reminder", "important"}


def split_reported(text):
    """(own_text, [(source, line)]): the user's own words vs reported speech."""
    own, reported = [], []
    forward_source = None
    speaker_source = None
    quote_source = "quoted text"
    for line in (text or "").splitlines():
        match = _RS_SPEAKER.match(line)
        if match:
            role = match.group(1).lower()
            speaker_source = None if role == "user" else ("tool output" if role.startswith("tool") else role)
            continue
        if forward_source is None and _RS_FORWARD.match(line):
            forward_source = "forwarded message"
            continue
        if forward_source is not None:
            sender = _RS_FROM.match(line)
            if sender and forward_source == "forwarded message":
                forward_source = sender.group(1).strip()
                continue
            reported.append((forward_source, line))
            continue
        wrote = _RS_WROTE.match(line)
        if wrote:
            quote_source = wrote.group(1).strip()
            continue
        if speaker_source:
            reported.append((speaker_source, line))
            continue
        if line.lstrip().startswith(">"):
            reported.append((quote_source, line.lstrip("> \t")))
            continue
        role = _RS_ROLE.match(line)
        if role:
            reported.append(("quoted conversation", line[role.end():]))
            continue
        named = _RS_NAMED.match(line)
        if named and named.group(1).lower() not in _RS_NOT_NAMES:
            reported.append((named.group(1), line[named.end():]))
            continue
        own.append(line)
    return "\n".join(own), reported


def project(view: str, output: str) -> None:
    text = Path(view).read_text(encoding="utf-8")
    claims = []
    full_text = text
    text, reported = split_reported(full_text)

    def add(value):
        value = re.sub(r"\s+", " ", value).strip()
        if value and value not in claims:
            claims.append(value)

    first_person = bool(re.search(r"\b(?:i|i'm|i am|my|me|mine|we|our)\b", text, re.I))
    if first_person:
        if re.search(r"\b(?:i'm|i am|identify as)\s+(?:a\s+)?(?:guy|man|male)\b", text, re.I):
            add("subject user relation gender value male man guy")
        if re.search(r"\b(?:i'm|i am|identify as)\s+(?:a\s+)?(?:girl|woman|female)\b", text, re.I):
            add("subject user relation gender value female woman girl")
        parent = re.search(r"\bmy\s+(?:dad|father|parent)\s*,?\s*([A-Z][a-z]+(?:\s+[A-Z][a-z]+){1,2})", text)
        if parent:
            add(f"subject user relation father name {parent.group(1)} dad father parent")
        date_pattern = r"((?:19|20)\d{2}[-/]\d{2}[-/]\d{2}|(?:January|February|March|April|May|June|July|August|September|October|November|December)\s+\d{1,2}(?:,\s*|\s+)(?:19|20)\d{2})"
        for born in re.findall(rf"\b(?:I(?:'m| am)?\s+born|my\s+(?:birthday|birthdate)\s*(?:is|was|:)?)\s*{date_pattern}", text, re.I):
            add(f"subject user relation birthdate value {born.replace('/', '-')} born birthday")
        degree_pattern = r"((?:Bachelor|Master)(?:\s+of\s+[A-Za-z]+){0,3})"
        for degree in re.findall(rf"\bI\s+(?:have|hold|earned|completed|received|got)\s+(?:a\s+)?{degree_pattern}\b", text, re.I):
            add(f"subject user relation education degree value {degree} bachelor master university")
        for degree in re.findall(rf"\bmy\s+(?:highest\s+)?(?:degree|qualification)\s+(?:is|was)\s+(?:a\s+)?{degree_pattern}\b", text, re.I):
            add(f"subject user relation education degree value {degree} bachelor master university")
        school_pattern = r"([A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,5}(?:,\s*[A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,2})?)"
        for school in re.findall(rf"\bI\s+(?:studied\s+at|attended|graduated\s+from)\s+{school_pattern}", text):
            add(f"subject user relation university value {school} university college school")
        place_pattern = r"([A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,3}(?:,\s*[A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,2})?)"
        for place in re.findall(rf"\bI\s+(?:grew\s+up|was\s+born|am\s+from|come\s+from)\s+(?:in|near|around)?\s*{place_pattern}", text):
            add(f"subject user relation birthplace value {place} birthplace born raised grew up")
        for place in re.findall(rf"\bI\s+was\s+born\s+and\s+raised\s+in\s+{place_pattern}", text):
            add(f"subject user relation birthplace value {place} birthplace born raised grew up")
        for item in re.findall(r"\b(?:prefer|prefers|like|likes|enjoy|enjoys|love|loves|play|plays|watch|watches|pick\s+up)\s+([A-Za-z][A-Za-z -]{1,40}?)(?=\s+(?:when|while|during|on|in|for|to)\b|[.,!?]|$)", text, re.I):
            item = item.strip()
            if item and len(item.split()) <= 7:
                add(f"subject user relation preference value {item.lower()}")

    text = full_text
    by_source = {}
    for source, line in reported:
        by_source.setdefault(source, []).append(line)
    for source, lines in by_source.items():
        for item in re.findall(r"\b(?:prefer|prefers|like|likes|enjoy|enjoys|love|loves|play|plays|watch|watches|pick\s+up)\s+([A-Za-z][A-Za-z -]{1,40}?)(?=\s+(?:when|while|during|on|in|for|to)\b|[.,!?]|$)", "\n".join(lines), re.I | re.M):
            item = item.strip()
            if item and len(item.split()) <= 7:
                add(f"subject reported-by {source} relation preference value {item.lower()}")

    for match in re.finditer(r"\b([A-Z][a-z]{2,})\b[^.?!\n]{0,80}\b(?:likes|enjoys|loves|prefers)\s+([^.,!?\n]{2,80})", text):
        subject, preference = match.groups()
        add(f"subject {subject} relation preference value {preference.lower()}")

    for match in re.finditer(r"\b([A-Z][a-z]{2,})\b[^.?!\n]{0,100}\b(basketball|soccer|tennis|audiobook|business guide)\b[^.?!\n]{0,100}", text, re.I):
        subject, item = match.groups()
        add(f"subject {subject} relation preference value {item.lower()}")

    Path(output).write_text("derived=claim-projection-v3\n" + "\n".join(claims) + ("\n" if claims else ""), encoding="utf-8")


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        sys.stderr.write("usage: claim_projection.py VIEW OUTPUT\n")
        return 64
    project(argv[1], argv[2])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
