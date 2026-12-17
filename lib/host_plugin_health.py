#!/usr/bin/env python3
"""Read-only scan of local agent hosts for a missing or stale Memthena plugin.

Looks only at files under HOME, HERMES_HOME, CODEX_HOME and MEMTHENA_GEMINI_ROOT
(or the former LLM_BRAIN_GEMINI_ROOT). Never writes, never calls a host CLI, and never uses
the network. A host is "installed" when its well-known config, plugin or
profile folder is present; a stray cache-only folder is ignored.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path
from typing import Iterable, Optional

# >>> memthena-compat
# Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
# same rule as the CLI, for when this module is entered without the CLI.
for _name, _value in list(os.environ.items()):
    if _name.startswith("LLM_BRAIN_") and len(_name) > 10:
        if _value and not os.environ.get("MEMTHENA_" + _name[10:]):
            os.environ["MEMTHENA_" + _name[10:]] = _value
# <<< memthena-compat

sys.dont_write_bytecode = True

PLUGIN_IDS = ("llm-brain", "memthena")
VERSION_RE = re.compile(r"^[0-9]+(?:\.[0-9]+)*")

# health_findings-compatible rows: (category, ref, detail, recommendation)
Finding = tuple[str, str, str, str]


def _exists(path: Path) -> bool:
    try:
        return path.exists()
    except OSError:
        return False


def _is_dir(path: Path) -> bool:
    try:
        return path.is_dir()
    except OSError:
        return False


def _is_file(path: Path) -> bool:
    try:
        return path.is_file()
    except OSError:
        return False


def _read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def _env(environ: dict[str, str], *names: str) -> str:
    for name in names:
        value = environ.get(name, "").strip()
        if value:
            return value
    return ""


def _home(environ: dict[str, str]) -> Path:
    return Path(_env(environ, "HOME") or str(Path.home())).expanduser()


def expected_version(environ: dict[str, str], explicit: str = "") -> str:
    if explicit.strip():
        return explicit.strip()
    here = Path(__file__).resolve()
    for candidate in (here.parent.parent / "VERSION", here.parent / "VERSION"):
        if _is_file(candidate):
            text = _read_text(candidate).strip()
            if text:
                return text
    return "0.0.0"


def parse_version(text: str) -> Optional[tuple[int, ...]]:
    raw = (text or "").strip().lstrip("vV")
    if raw in {"", "__LLM_BRAIN_VERSION__", "__MEMTHENA_VERSION__"}:
        return None
    core = re.split(r"[-+]", raw, maxsplit=1)[0]
    if not VERSION_RE.fullmatch(core):
        return None
    try:
        return tuple(int(part) for part in core.split("."))
    except ValueError:
        return None


def is_older(found: str, expected: str) -> bool:
    a, b = parse_version(found), parse_version(expected)
    if b is None:
        return False
    if a is None:
        return True
    # Pad so 0.14 compares with 0.14.0.
    width = max(len(a), len(b))
    return a + (0,) * (width - len(a)) < b + (0,) * (width - len(b))


def _json_name_version(path: Path) -> tuple[str, str]:
    text = _read_text(path)
    try:
        payload = json.loads(text)
    except json.JSONDecodeError:
        return "", ""
    if not isinstance(payload, dict):
        return "", ""
    name = str(payload.get("name") or payload.get("id") or "").strip()
    version = str(payload.get("version") or "").strip()
    return name, version


def _yaml_version(path: Path) -> str:
    match = re.search(r'(?m)^version:\s*["\']?([^"\'\s#]+)', _read_text(path))
    return match.group(1) if match else ""


def _yaml_scalar(text: str, dotted: str, section: str, key: str) -> str:
    match = re.search(rf'(?m)^{re.escape(dotted)}:\s*["\']?([A-Za-z0-9._-]+)', text)
    if match:
        return match.group(1)
    in_section = False
    for line in text.splitlines():
        if re.match(rf"^{re.escape(section)}:\s*$", line):
            in_section = True
            continue
        if in_section:
            if line.strip() and not line[:1].isspace():
                in_section = False
                continue
            match = re.match(rf'^\s+{re.escape(key)}:\s*["\']?([A-Za-z0-9._-]+)', line)
            if match:
                return match.group(1)
    return ""


def _yaml_enabled_plugins(text: str) -> Optional[list[str]]:
    """Return enabled plugin ids, or None when plugins.enabled is absent."""
    if not re.search(r"(?m)^plugins:\s*$", text) and "plugins.enabled" not in text:
        return None
    names: list[str] = []
    # Flow or dotted form: plugins.enabled: [llm-brain] / plugins.enabled: llm-brain
    match = re.search(r"(?m)^plugins\.enabled:\s*(.+)$", text)
    if match:
        blob = match.group(1).strip()
        if blob and blob not in {":", "[]"}:
            names.extend(re.findall(r"[A-Za-z0-9._-]+", blob))
            return names
    in_plugins = False
    in_enabled = False
    enabled_indent: Optional[int] = None
    for line in text.splitlines():
        if re.match(r"^plugins:\s*$", line):
            in_plugins = True
            in_enabled = False
            continue
        if not in_plugins:
            continue
        if line.lstrip().startswith("#"):
            # Comment lines (even a column-0 banner) don't end the block.
            continue
        if line.strip() and not line[:1].isspace():
            break
        indent = len(line) - len(line.lstrip(" \t"))
        stripped = line.strip()
        if re.match(r"enabled:\s*(\[.*\])?\s*$", stripped):
            in_enabled = True
            enabled_indent = indent
            flow = re.search(r"\[(.*)\]", stripped)
            if flow:
                names.extend(re.findall(r"[A-Za-z0-9._-]+", flow.group(1)))
            continue
        if in_enabled:
            if stripped and indent <= (enabled_indent or 0) and not stripped.startswith("-"):
                in_enabled = False
                continue
            if stripped.startswith("-"):
                item = re.sub(r'^-\s*["\']?', "", stripped)
                item = re.sub(r'["\']\s*$', "", item).strip()
                if item:
                    names.append(item)
    if in_enabled or names or re.search(r"(?m)^\s+enabled:", text):
        return names
    return None


def _is_ours(name: str) -> bool:
    token = (name or "").split("@", 1)[0].strip().lower()
    return token in PLUGIN_IDS


def _mentions_us(text: str) -> bool:
    lowered = text.lower()
    return any(token in lowered for token in PLUGIN_IDS)


def _best_version(versions: Iterable[str]) -> str:
    known: list[tuple[tuple[int, ...], str]] = []
    unknown: list[str] = []
    for version in versions:
        if not version:
            continue
        parsed = parse_version(version)
        if parsed is None:
            unknown.append(version)
        else:
            known.append((parsed, version))
    if known:
        return max(known, key=lambda item: item[0] + (0,) * 8)[1]
    return unknown[0] if unknown else ""


def _dir_has(path: Path, *names: str) -> bool:
    return any(_exists(path / name) for name in names)


def _iter_named_manifests(root: Path, rel_patterns: tuple[str, ...]) -> list[Path]:
    found: list[Path] = []
    if not _is_dir(root):
        return found
    for pattern in rel_patterns:
        try:
            for path in root.glob(pattern):
                if _is_file(path):
                    found.append(path)
        except OSError:
            continue
    return found


def _versions_from_manifests(paths: Iterable[Path]) -> list[str]:
    versions: list[str] = []
    for path in paths:
        if path.name.endswith(".yaml") or path.name.endswith(".yml"):
            version = _yaml_version(path)
            name = ""
            match = re.search(r'(?m)^name:\s*["\']?([^"\'\s#]+)', _read_text(path))
            if match:
                name = match.group(1)
            if version and (not name or _is_ours(name)):
                versions.append(version)
            continue
        name, version = _json_name_version(path)
        if version and (not name or _is_ours(name) or _is_ours(path.parent.name) or _is_ours(path.parent.parent.name)):
            versions.append(version)
    return versions


def _plugin_versions(paths: Iterable[Path], also_match_parent: bool = True) -> str:
    return _best_version(_versions_from_manifests(paths))


def _missing(host: str, ref: str, detail: str, recommendation: str) -> Finding:
    return ("missing-host-plugin", ref, detail, recommendation)


def _missing_provider(ref: str, detail: str, recommendation: str) -> Finding:
    return ("missing-memory-provider", ref, detail, recommendation)


def _stale(ref: str, detail: str, recommendation: str) -> Finding:
    return ("stale-host-plugin", ref, detail, recommendation)


def _hermes_plugin_paths(root: Path) -> list[Path]:
    patterns = (
        "plugins/llm-brain/plugin.yaml",
        "plugins/memthena/plugin.yaml",
        "desktop-plugins/llm-brain/plugin.yaml",
        "desktop-plugins/memthena/plugin.yaml",
        "plugins/llm-brain/plugin.json",
        "plugins/memthena/plugin.json",
    )
    return _iter_named_manifests(root, patterns)


def _scan_hermes_config(path: Path, label: str) -> list[Finding]:
    findings: list[Finding] = []
    if not _is_file(path):
        return findings
    text = _read_text(path)
    provider = _yaml_scalar(text, "memory.provider", "memory", "provider")
    if not _is_ours(provider):
        seen = provider or "unset"
        findings.append(
            _missing_provider(
                str(path),
                f"{label}: memory.provider is {seen}, not llm-brain or memthena",
                "run hermes memory setup llm-brain, or set memory.provider: llm-brain in this config",
            )
        )
    enabled = _yaml_enabled_plugins(text)
    if enabled is not None and not any(_is_ours(item) for item in enabled):
        findings.append(
            _missing(
                "hermes",
                str(path),
                f"{label}: plugins.enabled does not include llm-brain or memthena",
                "add llm-brain to plugins.enabled in this config.yaml",
            )
        )
    return findings


def scan_hermes(environ: dict[str, str], expected: str) -> list[Finding]:
    home = _home(environ)
    explicit = _env(environ, "HERMES_HOME")
    root = Path(explicit).expanduser() if explicit else home / ".hermes"
    markers = ("config.yaml", "plugins", "profiles", "memories", "desktop-plugins")
    if not _is_dir(root) or not _dir_has(root, *markers):
        return []
    findings: list[Finding] = []
    manifests = _hermes_plugin_paths(root)
    version = _plugin_versions(manifests)
    if not manifests:
        findings.append(
            _missing(
                "hermes",
                str(root),
                "Hermes is installed but has no Memthena plugin",
                "install the plugin under $HERMES_HOME/plugins/llm-brain/ and run hermes memory setup llm-brain",
            )
        )
    elif is_older(version, expected):
        shown = version or "unknown"
        findings.append(
            _stale(
                str(manifests[0].parent),
                f"Hermes plugin version {shown} is older than {expected}",
                f"upgrade the plugin under {root / 'plugins'} to {expected}",
            )
        )
    config = root / "config.yaml"
    if _is_file(config):
        findings.extend(_scan_hermes_config(config, "Hermes"))
    profiles = root / "profiles"
    if _is_dir(profiles):
        try:
            entries = sorted(profiles.iterdir(), key=lambda item: item.name)
        except OSError:
            entries = []
        for entry in entries:
            if not _is_dir(entry):
                continue
            profile_config = entry / "config.yaml"
            if not _is_file(profile_config):
                continue
            findings.extend(
                _scan_hermes_config(profile_config, f"Hermes profile '{entry.name}'")
            )
            # A profile may ship its own plugin copy.
            local = _hermes_plugin_paths(entry)
            local_version = _plugin_versions(local)
            if local and is_older(local_version, expected):
                shown = local_version or "unknown"
                findings.append(
                    _stale(
                        str(local[0].parent),
                        f"Hermes profile '{entry.name}' plugin version {shown} is older than {expected}",
                        f"upgrade the plugin in this profile to {expected}",
                    )
                )
    return findings


def _codex_plugin_paths(root: Path) -> list[Path]:
    patterns = (
        "plugins/llm-brain/.codex-plugin/plugin.json",
        "plugins/memthena/.codex-plugin/plugin.json",
        "plugins/llm-brain/plugin.json",
        "plugins/memthena/plugin.json",
        "plugins/cache/*/*llm-brain*/*/.codex-plugin/plugin.json",
        "plugins/cache/*/*memthena*/*/.codex-plugin/plugin.json",
        "plugins/cache/*/llm-brain/*/.codex-plugin/plugin.json",
        "plugins/cache/*/memthena/*/.codex-plugin/plugin.json",
        "plugins/cache/*/llm-brain/.codex-plugin/plugin.json",
        "plugins/cache/*/memthena/.codex-plugin/plugin.json",
    )
    return _iter_named_manifests(root, patterns)


def _claude_plugin_paths(root: Path) -> list[Path]:
    patterns = (
        "plugins/llm-brain/.claude-plugin/plugin.json",
        "plugins/memthena/.claude-plugin/plugin.json",
        "plugins/llm-brain/plugin.json",
        "plugins/memthena/plugin.json",
        "plugins/installed/llm-brain/.claude-plugin/plugin.json",
        "plugins/installed/memthena/.claude-plugin/plugin.json",
        "plugins/cache/*/llm-brain/.claude-plugin/plugin.json",
        "plugins/cache/*/memthena/.claude-plugin/plugin.json",
        "plugins/cache/*/llm-brain/*/plugin.json",
        "plugins/marketplaces/*/llm-brain/.claude-plugin/plugin.json",
        "plugins/marketplaces/*/memthena/.claude-plugin/plugin.json",
        "plugins/marketplaces/*/llm-brain/plugin.json",
        "plugins/marketplaces/*/memthena/plugin.json",
    )
    return _iter_named_manifests(root, patterns)


def _gemini_plugin_paths(root: Path, extra_root: str = "") -> list[Path]:
    paths = _iter_named_manifests(
        root,
        (
            "extensions/llm-brain/gemini-extension.json",
            "extensions/memthena/gemini-extension.json",
        ),
    )
    if extra_root:
        manifest = Path(extra_root).expanduser() / "gemini-extension.json"
        if _is_file(manifest):
            paths.append(manifest)
    return paths


def scan_codex(environ: dict[str, str], expected: str) -> list[Finding]:
    home = _home(environ)
    explicit = _env(environ, "CODEX_HOME")
    root = Path(explicit).expanduser() if explicit else home / ".codex"
    if not _is_dir(root) or not _dir_has(root, "config.toml", "config.json", "plugins", "AGENTS.md", "memories"):
        return []
    manifests = _codex_plugin_paths(root)
    if not manifests:
        return [
            _missing(
                "codex",
                str(root),
                "Codex is installed but has no Memthena plugin",
                "install the Codex plugin (marketplace or local) so .codex-plugin/plugin.json is present",
            )
        ]
    version = _plugin_versions(manifests)
    if is_older(version, expected):
        shown = version or "unknown"
        return [
            _stale(
                str(manifests[0].parent),
                f"Codex plugin version {shown} is older than {expected}",
                f"upgrade the Codex Memthena plugin (llm-brain) to {expected}",
            )
        ]
    return []


def scan_claude(environ: dict[str, str], expected: str) -> list[Finding]:
    root = _home(environ) / ".claude"
    if not _is_dir(root) or not _dir_has(
        root, "settings.json", "settings.local.json", "CLAUDE.md", "plugins", "projects"
    ):
        return []
    manifests = _claude_plugin_paths(root)
    if not manifests:
        return [
            _missing(
                "claude-code",
                str(root),
                "Claude Code is installed but has no Memthena plugin",
                "install the Claude Code plugin so .claude-plugin/plugin.json is present",
            )
        ]
    version = _plugin_versions(manifests)
    if is_older(version, expected):
        shown = version or "unknown"
        return [
            _stale(
                str(manifests[0].parent),
                f"Claude Code plugin version {shown} is older than {expected}",
                f"upgrade the Claude Code Memthena plugin (llm-brain) to {expected}",
            )
        ]
    return []


def scan_gemini(environ: dict[str, str], expected: str) -> list[Finding]:
    home = _home(environ)
    root = home / ".gemini"
    extra = _env(environ, "MEMTHENA_GEMINI_ROOT")
    present = (_is_dir(root) and _dir_has(root, "settings.json", "extensions", "GEMINI.md")) or bool(extra)
    if not present:
        return []
    manifests = _gemini_plugin_paths(root, extra)
    ref = str(root if _is_dir(root) else Path(extra).expanduser())
    if not manifests:
        return [
            _missing(
                "gemini",
                ref,
                "Gemini CLI is installed but has no Memthena plugin",
                "install the extension under ~/.gemini/extensions/llm-brain/",
            )
        ]
    version = _plugin_versions(manifests)
    if is_older(version, expected):
        shown = version or "unknown"
        return [
            _stale(
                str(manifests[0].parent),
                f"Gemini CLI extension version {shown} is older than {expected}",
                f"upgrade the Gemini Memthena extension (llm-brain) to {expected}",
            )
        ]
    return []


def scan(expected: str = "", environ: Optional[dict[str, str]] = None) -> list[Finding]:
    env = dict(os.environ if environ is None else environ)
    want = expected_version(env, expected)
    findings: list[Finding] = []
    for scanner in (scan_hermes, scan_codex, scan_claude, scan_gemini):
        findings.extend(scanner(env, want))
    # Stable, de-duplicated, health_findings order.
    return sorted(set(findings))


def format_tsv(findings: list[Finding]) -> str:
    lines = ["category\tref\tdetail\trecommendation"]
    for row in findings:
        lines.append("\t".join(row))
    return "\n".join(lines) + ("\n" if findings else "\n")


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", default="", help="expected plugin version (default: VERSION file)")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    findings = scan(expected=args.version)
    if args.json:
        print(
            json.dumps(
                {
                    "status": "ok",
                    "derived": True,
                    "findings": [
                        {"category": c, "ref": r, "detail": d, "recommendation": a}
                        for c, r, d, a in findings
                    ],
                },
                ensure_ascii=False,
                separators=(",", ":"),
            )
        )
    else:
        # No header when empty so the CLI can treat any line as a warning.
        for row in findings:
            print("\t".join(row))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
