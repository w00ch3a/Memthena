#!/usr/bin/env python3
"""Minimal stdio MCP server for Memthena.

The server is a thin, stdlib-only adapter over the ``memthena`` CLI.  Every
tool shells out to an existing command, so review gates, locks, audit and
secret scanning stay in exactly one place.  Writes are limited to
``brain_capture``, which records source custody and an episode; under the
default autonomous decisions (MEMTHENA_DECISIONS=autonomous) Memthena then
reflects and decides it itself in the background, never a review queue.
``--read-only`` removes the capture tool entirely.

Transport: newline-delimited JSON-RPC 2.0 over stdin/stdout.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

# >>> memthena-compat
# Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
# same rule as the CLI, for when this module is entered without the CLI.
for _name, _value in list(os.environ.items()):
    if _name.startswith("LLM_BRAIN_") and len(_name) > 10:
        if _value and not os.environ.get("MEMTHENA_" + _name[10:]):
            os.environ["MEMTHENA_" + _name[10:]] = _value
# <<< memthena-compat

sys.dont_write_bytecode = True

SERVER_NAME = "memthena"
PROTOCOL_VERSIONS = ("2025-06-18", "2025-03-26", "2024-11-05")
MAX_TEXT = 65536
PROJECT_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$")
TOOL_TIMEOUT = 120

# lookup_service_fallback reported to MCP clients. The lookup service contract
# is that an MCP answer is byte-identical whether it was served from the
# service or computed directly, and whether or not the service is running, so
# the field cannot describe this call's cache hit/miss or the service state.
# It is a constant (the same value bridge recall writes) and carries no
# information about the service.
LOOKUP_SERVICE_FALLBACK = False

try:  # optional resident lookup service (same answers, kept warm); absent -> CLI path only
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import lookup_service
except Exception:  # pragma: no cover - older installs
    lookup_service = None
finally:
    if sys.path and sys.path[0] == str(Path(__file__).resolve().parent):
        sys.path.pop(0)


def context_window() -> str:
    """0.17: MEMTHENA_CONTEXT_WINDOW (tokens) sizes defaults when a call gives no budget."""
    raw = os.environ.get("MEMTHENA_CONTEXT_WINDOW", "").strip()
    return raw if raw.isdigit() and int(raw) >= 512 else ""


def budget_args(arguments: dict[str, Any], key: str, flag: str, value: int) -> list[str]:
    window = context_window()
    if arguments.get(key) is None and window:
        return ["--context-window", window]
    return [flag, str(value)]


def text_property(description: str) -> dict[str, Any]:
    return {"type": "string", "description": description}


PROJECT_PROPS = {
    "project_id": text_property("Memthena project id. Optional when source_root (or the server working directory) maps to exactly one existing project."),
    "source_root": text_property("Repository or workspace path used to resolve the project. Defaults to the server working directory."),
    "principal": text_property("Optional principal for visibility filtering."),
}


def tool(name: str, description: str, properties: dict[str, Any], required: list[str], read_only: bool) -> dict[str, Any]:
    return {
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": {**PROJECT_PROPS, **properties}, "required": required, "additionalProperties": False},
        "annotations": {"readOnlyHint": read_only, "destructiveHint": False, "idempotentHint": read_only, "openWorldHint": False},
    }


TOOL_PROFILES = ("full", "core")


def core_tool_definitions(read_only: bool) -> list[dict[str, Any]]:
    """0.17 lean profile for small models: three tools, short schemas."""
    project = {"project_id": text_property("Project id (optional).")}

    def lean(name: str, description: str, properties: dict[str, Any], required: list[str], ro: bool) -> dict[str, Any]:
        return {
            "name": name,
            "description": description,
            "inputSchema": {"type": "object", "properties": {**project, **properties}, "required": required, "additionalProperties": False},
            "annotations": {"readOnlyHint": ro, "destructiveHint": False, "idempotentHint": ro, "openWorldHint": False},
        }

    tools = [
        lean("brain_recall", "Recall approved project memory with evidence for a question. Advisory: current source and the user outrank it. Open cited evidence before acting on a lesson marked 'Check evidence'.", {
            "query": text_property("Question."),
        }, ["query"], True),
        lean("brain_search", "Search approved project memory (current values only). Returns ranked rows.", {
            "query": text_property("Search text."),
            "limit": {"type": "integer", "minimum": 1, "maximum": 50},
        }, ["query"], True),
    ]
    if not read_only:
        tools.append(lean("brain_capture", "Save a note. Memthena decides it automatically (committed, tentative or forgotten; no review queue); secrets are dropped.", {
            "text": text_property("Note (markdown)."),
        }, ["text"], False))
    return tools


def tool_definitions(read_only: bool, profile: str = "full") -> list[dict[str, Any]]:
    if profile == "core":
        return core_tool_definitions(read_only)
    tools = [
        tool("brain_search", "Search approved project memory (BM25F lexical by default). Honours share scope (this-agent/this-owner/all-agents) and only returns memory the principal may see. Trust is human-reviewed only when a person verified the record after its last edit. When a value has changed, every older copy is left out (current values only). Returns ranked TSV rows.", {
            "query": text_property("Search text."),
            "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum rows (default 8)."},
            "paths": {"type": "array", "items": {"type": "string"}, "description": "Relative file paths the task touches; boosts concepts whose brain_paths match."},
        }, ["query"], True),
        tool("brain_pack_build", "Build a budgeted, cited context pack for a task. Due intentions appear first. Open conflicts keep a reserved share of the budget and are shown together. Failure-derived or conflicting lessons are marked 'Check evidence before acting' — open the cited evidence before using them. Safeguard-relaxing memories appear only when task_type matches. Writes only a derived pack file.", {
            "task": text_property("Task description."),
            "budget_tokens": {"type": "integer", "minimum": 1, "maximum": 32000, "description": "Approximate token budget (default 1200)."},
            "paths": {"type": "array", "items": {"type": "string"}, "description": "Relative file paths the task touches."},
            "action_risk": {"type": "string", "enum": ["low", "medium", "high"], "description": "Optional. high flags stale or single-source premises 're-verify before acting'; low/medium (or omitted) give the default pack."},
            "layout": {"type": "string", "enum": ["ranked", "auto", "timeline", "current-first", "side-by-side", "steps"], "description": "Optional pack layout. auto picks timeline, current-first, side-by-side or steps from the question; default is ranked (0.13 order). Same records, different order."},
            "task_type": text_property("Optional task type (passed as --task-type). Required to surface a safeguard-relaxing memory that is scoped to that task."),
        }, ["task"], False),
        tool("brain_recall", "Bridge recall: approved memory plus captured evidence, rendered as bounded markdown in JSON. Honours share scope. Failure-derived or conflicting lessons are marked 'Check evidence before acting' — open the cited evidence before using them. When a value has changed, older copies are omitted and counted in superseded_omitted.", {
            "query": text_property("Recall question."),
            "budget_tokens": {"type": "integer", "minimum": 1, "maximum": 32000, "description": "Approximate token budget (default 4000)."},
        }, ["query"], True),
        tool("brain_status", "Read-only maintenance status for the project (health, findings and advisory signals).", {}, [], True),
        tool("brain_brief", "Size-capped project brief: durable approved facts, due intentions and recent changes. Honours share scope and safeguard-task scope.", {
            "max_bytes": {"type": "integer", "minimum": 256, "maximum": 16000, "description": "Byte cap (default 4000)."},
        }, [], True),
        tool("brain_share_audit", "Read-only leak probe: check that no owner-only or agent-only lesson reaches another principal. Prints paths only; a leak is reported as isError with those paths (CLI exit 1).", {
            "as_principals": {"type": "array", "items": {"type": "string"}, "description": "Principals to search as. Required; repeat to probe several."},
            "agent": text_property("Optional agent identity when probing this-agent lessons (passed as --agent)."),
        }, ["as_principals"], True),
        tool("brain_custody_verify", "Read-only: re-hash every stored source and list ingest transforms (paths and transform names only). A mismatch or missing file is reported as isError with the table (CLI exit 1).", {}, [], True),
    ]
    if not read_only:
        tools.append(tool("brain_capture", "Capture a note as source custody plus an episode. Memthena then decides it automatically in the background: committed, tentative (forgotten unless confirmed) or forgotten, with no review queue; secrets are dropped by the scanner. MEMTHENA_WORK_AUTORUN=0 defers the decision to the next work run.", {
            "title": text_property("Short title for the note."),
            "text": text_property("Note body (markdown)."),
        }, ["text"], False))
    return tools


class ToolError(Exception):
    pass


class BrainError(Exception):
    pass


def pin_brain(root: str) -> Path:
    """Validate the one brain (vault root) this process may touch.

    On a shared host the brain must be a real directory owned by the server's
    OS user and not writable by group or others; anything else could let a
    second person read or plant memories.
    """
    path = Path(root)
    if not path.is_absolute():
        raise BrainError("brain root must be absolute")
    if path.is_symlink():
        raise BrainError("brain root must not be a symlink")
    try:
        info = path.stat()
    except OSError as error:
        raise BrainError("brain root is unavailable") from error
    if not path.is_dir():
        raise BrainError("brain root is not a directory")
    if hasattr(os, "getuid") and info.st_uid != os.getuid():
        raise BrainError("brain root is owned by another OS user")
    if info.st_mode & 0o022:
        raise BrainError("brain root is writable by group or others; run: chmod 700 BRAIN")
    if info.st_mode & 0o077:
        print("memthena mcp: warning: brain root is readable by other OS users; run: chmod 700 BRAIN", file=sys.stderr)
    return path.resolve()


class Server:
    def __init__(self, cli: str, root: str, read_only: bool, cwd: str, project_id: str = "", tools: str = "full") -> None:
        if tools not in TOOL_PROFILES:
            raise BrainError("--tools must be core or full")
        self.tools = tools
        self.cli = cli
        self.root = str(pin_brain(root))
        self.read_only = read_only
        self.cwd = cwd
        self.pinned_project = project_id
        # Child processes see only this brain.  Scratch files live in a fresh
        # owner-only (0700) directory per server process, never a shared cache.
        self.scratch = Path(tempfile.mkdtemp(prefix="memthena-mcp-"))
        os.chmod(self.scratch, 0o700)
        self.env = {key: value for key, value in os.environ.items() if not key.startswith(("MEMTHENA_ROOT",))}
        self.env["MEMTHENA_ROOT"] = self.root
        self.env["TMPDIR"] = str(self.scratch)
        self.env["PYTHONDONTWRITEBYTECODE"] = "1"
        # Human-only actions (verify, hold set|clear, retracting or
        # replacing a held record) refuse anything that arrives over MCP.
        self.env["MEMTHENA_VIA_MCP"] = "1"
        # Start the per-user resident lookup service (a no-op when it already
        # runs). Lookups then answer from memory while the vault is unchanged;
        # if it cannot start, every call takes the normal CLI path.
        self.service_missed_key = ""
        self.last_structured: dict[str, Any] | None = None
        if lookup_service is not None:
            try:
                subprocess.run([self.cli, "service", "start"], stdin=subprocess.DEVNULL, capture_output=True, timeout=15, cwd=self.cwd, env=self.env)
            except Exception:
                pass

    def service_answer(self, command: list[str]) -> str | None:
        """Answer from the resident lookup service when it holds this exact request, else None.

        On a miss the key is kept for the next CLI run, which then computes and
        stores the answer without asking the service a second time."""
        self.service_missed_key = ""
        if lookup_service is None:
            return None
        try:
            key = lookup_service.request_key("top", self.cli, command, self.cwd, self.env)
            reply = lookup_service.call({"op": "get", "key": key, "root": self.root}, lookup_service.socket_path(self.env), timeout=5.0)
        except Exception:
            return None
        if not reply or not reply.get("hit") or int(reply.get("rc", 1)) != 0:
            if reply is not None:
                self.service_missed_key = key
            return None
        return lookup_service.unb64(reply["out"]).decode("utf-8")

    def search_metadata(self, command: list[str]) -> dict[str, str]:
        """Metadata of the same search, from ``search --metadata-file``.

        The top-level lookup cache never stores requests that carry
        --metadata-file, and a cached top-level answer holds only stdout, so
        the metadata comes from this separate, deterministic run. It does not
        depend on whether the text answer was a service hit or a direct
        computation, so structuredContent is identical on both. Inside the
        CLI the same search is still answered by the service's function-level
        cache, which stores and replays the metadata file."""
        values: dict[str, str] = {}
        try:
            with tempfile.TemporaryDirectory(prefix="memthena-mcp-meta.", dir=self.scratch) as scratch:
                meta = Path(scratch) / "metadata"
                completed = subprocess.run(
                    [self.cli, "--root", self.root, *command, "--metadata-file", str(meta)],
                    stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=TOOL_TIMEOUT, cwd=self.cwd, env=self.env)
                if completed.returncode == 0 and meta.is_file():
                    for line in meta.read_text(encoding="utf-8", errors="replace").splitlines():
                        key, sep, value = line.partition("=")
                        if sep and key not in values:
                            values[key] = value
        except (OSError, subprocess.TimeoutExpired):
            # Metadata is optional for the text answer; a missing count stays 0.
            values = {}
        return values

    def run_cli(self, *arguments: str) -> str:
        command = [self.cli, "--root", self.root, *arguments]
        try:
            env = self.env
            if self.service_missed_key:
                env = dict(self.env, MEMTHENA_SERVICE_MISSED_KEY=self.service_missed_key)
                self.service_missed_key = ""
            completed = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=TOOL_TIMEOUT, cwd=self.cwd, env=env)
        except subprocess.TimeoutExpired as error:
            raise ToolError("memthena command timed out") from error
        if completed.returncode != 0:
            message = (completed.stderr or completed.stdout).strip().splitlines()
            raise ToolError(message[-1] if message else f"memthena exited {completed.returncode}")
        return completed.stdout

    def run_cli_report(self, *arguments: str) -> tuple[str, int]:
        """Run a read-only report command that uses exit 1 as a finding, not a crash."""
        command = [self.cli, "--root", self.root, *arguments]
        try:
            env = self.env
            if self.service_missed_key:
                env = dict(self.env, MEMTHENA_SERVICE_MISSED_KEY=self.service_missed_key)
                self.service_missed_key = ""
            completed = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=TOOL_TIMEOUT, cwd=self.cwd, env=env)
        except subprocess.TimeoutExpired as error:
            raise ToolError("memthena command timed out") from error
        output = ((completed.stdout or "") + (completed.stderr or "")).strip()
        if completed.returncode not in (0, 1):
            message = output.splitlines()
            raise ToolError(message[-1] if message else f"memthena exited {completed.returncode}")
        return output, completed.returncode

    @staticmethod
    def text_arg(arguments: dict[str, Any], key: str, required: bool = False) -> str:
        value = arguments.get(key, "")
        if value is None:
            value = ""
        if not isinstance(value, str):
            raise ToolError(f"{key} must be a string")
        if required and not value.strip():
            raise ToolError(f"{key} is required")
        if len(value.encode("utf-8")) > MAX_TEXT:
            raise ToolError(f"{key} exceeds 64 KiB")
        return value

    @staticmethod
    def line_arg(arguments: dict[str, Any], key: str, required: bool = False) -> str:
        value = Server.text_arg(arguments, key, required)
        if "\n" in value or "\r" in value:
            raise ToolError(f"{key} must be a single line")
        return value.strip()

    @staticmethod
    def int_arg(arguments: dict[str, Any], key: str, default: int, low: int, high: int) -> int:
        value = arguments.get(key, default)
        if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= high:
            raise ToolError(f"{key} must be an integer between {low} and {high}")
        return value

    @staticmethod
    def paths_arg(arguments: dict[str, Any]) -> list[str]:
        values = arguments.get("paths", []) or []
        if not isinstance(values, list) or len(values) > 32:
            raise ToolError("paths must be a list of at most 32 relative paths")
        result = []
        for value in values:
            if not isinstance(value, str) or not value or "\n" in value or value.startswith("/") or ".." in value.split("/"):
                raise ToolError("paths must be relative paths inside the project")
            result.append(value)
        return result

    def source_root(self, arguments: dict[str, Any]) -> str:
        root = self.line_arg(arguments, "source_root") or self.cwd
        if not Path(root).is_dir():
            raise ToolError("source_root is not a directory")
        return root

    def project(self, arguments: dict[str, Any]) -> str:
        project_id = self.line_arg(arguments, "project_id")
        if self.pinned_project:
            if project_id and project_id != self.pinned_project:
                raise ToolError("this server is pinned to a different project")
            return self.pinned_project
        if project_id:
            if not PROJECT_ID_RE.fullmatch(project_id):
                raise ToolError("invalid project_id")
            return project_id
        detected = dict(line.split("=", 1) for line in self.run_cli("--cwd", self.source_root(arguments), "detect").splitlines() if "=" in line)
        if detected.get("scope") != "existing-project" or not detected.get("project_id"):
            raise ToolError("no existing Memthena project for this source root; pass project_id")
        return detected["project_id"]

    def principal(self, arguments: dict[str, Any]) -> list[str]:
        principal = self.line_arg(arguments, "principal")
        return ["--principal", principal] if principal else []

    def call(self, name: str, arguments: dict[str, Any]) -> str:
        if name == "brain_search":
            applied_limit = self.int_arg(arguments, "limit", 8, 1, 50)
            command = ["search", self.project(arguments), self.line_arg(arguments, "query", True), "--limit", str(applied_limit)]
            # Only current values of a changed state key.
            command.append("--current-only")
            for path in self.paths_arg(arguments):
                command += ["--path", path]
            command += self.principal(arguments)
            cached = self.service_answer(["--root", self.root, *command])
            out = cached if cached is not None else self.run_cli(*command)
            metadata = self.search_metadata(command)
            dropped = metadata.get("dropped_below_vector_floor", metadata.get("vector_floor_dropped", "0")).strip()
            self.last_structured = {
                "applied_limit": applied_limit,
                "dropped_below_vector_floor": int(dropped) if dropped.isdigit() else 0,
                "lookup_service_fallback": LOOKUP_SERVICE_FALLBACK,
            }
            return out
        if name == "brain_pack_build":
            command = ["pack", "build", self.project(arguments), "--task", self.line_arg(arguments, "task", True), "--agent", "mcp", *budget_args(arguments, "budget_tokens", "--budget-tokens", self.int_arg(arguments, "budget_tokens", 1200, 1, 32000))]
            for path in self.paths_arg(arguments):
                command += ["--path", path]
            action_risk = arguments.get("action_risk")
            if action_risk is not None:
                if action_risk not in ("low", "medium", "high"):
                    raise ToolError("action_risk must be low, medium or high")
                command += ["--action-risk", action_risk]
            layout = arguments.get("layout")
            if layout is not None:
                if layout not in ("ranked", "auto", "timeline", "current-first", "side-by-side", "steps"):
                    raise ToolError("layout must be ranked, auto, timeline, current-first, side-by-side or steps")
                command += ["--layout", layout]
            task_type = self.line_arg(arguments, "task_type")
            if task_type:
                command += ["--task-type", task_type]
            output = self.run_cli(*command, *self.principal(arguments))
            fields = dict(part.split("=", 1) for part in output.split() if "=" in part)
            pack_file = fields.get("file", "")
            if pack_file and Path(pack_file).is_file():
                return output + "\n" + Path(pack_file).read_text(encoding="utf-8")
            return output
        if name == "brain_recall":
            query = self.text_arg(arguments, "query", True)
            with tempfile.TemporaryDirectory(prefix="memthena-mcp.", dir=self.scratch) as scratch:
                query_file = Path(scratch) / "query.txt"
                query_file.write_text(query + "\n", encoding="utf-8")
                command = ["bridge", "recall", "--source-root", self.source_root(arguments), "--query-file", str(query_file), *budget_args(arguments, "budget_tokens", "--budget-tokens", self.int_arg(arguments, "budget_tokens", 4000, 1, 32000))]
                project_id = self.line_arg(arguments, "project_id")
                if project_id:
                    command += ["--project-id", project_id]
                else:
                    command += ["--project-id", self.project(arguments)]
                raw_out = self.run_cli(*command, *self.principal(arguments))
                try:
                    parsed = json.loads(raw_out)
                except (TypeError, ValueError):
                    parsed = None
                if isinstance(parsed, dict):
                    # Same constant as brain_search and as the bridge recall
                    # JSON itself, so the answer never depends on the service.
                    fallback = LOOKUP_SERVICE_FALLBACK
                    parsed["lookup_service_fallback"] = fallback
                    parsed.setdefault("applied_limit", None)
                    parsed.setdefault("dropped_below_vector_floor", 0)
                    if isinstance(parsed.get("retrieval"), dict):
                        parsed["retrieval"]["lookup_service_fallback"] = fallback
                        parsed["retrieval"].setdefault("applied_limit", parsed["applied_limit"])
                        parsed["retrieval"].setdefault("dropped_below_vector_floor", parsed["dropped_below_vector_floor"])
                    self.last_structured = {
                        "applied_limit": parsed["applied_limit"],
                        "dropped_below_vector_floor": parsed["dropped_below_vector_floor"],
                        "lookup_service_fallback": fallback,
                    }
                    return json.dumps(parsed)
                return raw_out
        if name == "brain_status":
            return self.run_cli("maintenance", "status", self.project(arguments), *self.principal(arguments))
        if name == "brain_brief":
            return self.run_cli("brief", self.project(arguments), *budget_args(arguments, "max_bytes", "--max-bytes", self.int_arg(arguments, "max_bytes", 4000, 256, 16000)), *self.principal(arguments))
        if name == "brain_share_audit":
            principals = arguments.get("as_principals") or []
            if not isinstance(principals, list) or not principals or len(principals) > 32:
                raise ToolError("as_principals must be a non-empty list of at most 32 principals")
            command = ["share", "audit", self.project(arguments)]
            for principal in principals:
                if not isinstance(principal, str) or not principal.strip() or "\n" in principal or "\r" in principal:
                    raise ToolError("as_principals must be single-line strings")
                command += ["--as", principal.strip()]
            agent = self.line_arg(arguments, "agent")
            if agent:
                command += ["--agent", agent]
            output, code = self.run_cli_report(*command)
            if code == 1:
                raise ToolError(output or "share audit found a leak")
            return output
        if name == "brain_custody_verify":
            output, code = self.run_cli_report("custody", "verify", self.project(arguments))
            if code == 1:
                raise ToolError(output or "custody verify found a mismatch or missing source")
            return output
        if name == "brain_capture" and not self.read_only:
            text = self.text_arg(arguments, "text", True)
            title = self.line_arg(arguments, "title") or "MCP capture"
            project_id = self.project(arguments)
            with tempfile.TemporaryDirectory(prefix="memthena-mcp.", dir=self.scratch) as scratch:
                record = Path(scratch) / "mcp-capture.md"
                # The note is wrapped, never edited; say so.
                transforms = json.dumps(["wrap:mcp-capture-markdown", "append:trailing-newline"])
                record.write_text(f"---\ntype: MCPCapture\ntitle: {json.dumps(title)}\nbrain_transforms: {transforms}\n---\n# {title}\n\n{text}\n", encoding="utf-8")
                return self.run_cli("bridge", "capture", "--source-root", self.source_root(arguments), "--project-id", project_id, "--record", str(record))
        raise ToolError(f"unknown tool: {name}")

    def handle(self, message: dict[str, Any]) -> dict[str, Any] | None:
        method = message.get("method")
        request_id = message.get("id")
        params = message.get("params") or {}
        if request_id is None:
            return None  # notification (e.g. notifications/initialized)
        if method == "initialize":
            requested = params.get("protocolVersion")
            version = requested if requested in PROTOCOL_VERSIONS else PROTOCOL_VERSIONS[0]
            return result(request_id, {
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": False}},
                "serverInfo": {"name": SERVER_NAME, "version": server_version()},
                "instructions": "Approved Memthena memory is advisory: current source, user direction and live proof outrank it. Captures are decided by Memthena automatically; they never approve memory directly.",
            })
        if method == "ping":
            return result(request_id, {})
        if method == "tools/list":
            return result(request_id, {"tools": tool_definitions(self.read_only, self.tools)})
        if method == "tools/call":
            name = params.get("name")
            arguments = params.get("arguments") or {}
            if not isinstance(name, str) or not isinstance(arguments, dict):
                return error(request_id, -32602, "invalid tools/call params")
            definitions = {entry["name"]: entry for entry in tool_definitions(self.read_only, self.tools)}
            if name not in definitions:
                return error(request_id, -32602, f"unknown tool: {name}")
            unknown = set(arguments) - set(definitions[name]["inputSchema"]["properties"])
            if unknown:
                # e.g. "root" or "brain": a client can never redirect this server.
                return error(request_id, -32602, "unknown arguments: " + ", ".join(sorted(unknown)))
            try:
                self.last_structured = None
                text = self.call(name, arguments)
                payload: dict[str, Any] = {"content": [{"type": "text", "text": text}], "isError": False}
                if self.last_structured is not None:
                    payload["structuredContent"] = self.last_structured
                return result(request_id, payload)
            except ToolError as failure:
                return result(request_id, {"content": [{"type": "text", "text": f"error: {failure}"}], "isError": True})
        return error(request_id, -32601, f"method not found: {method}")


def server_version() -> str:
    for candidate in (Path(__file__).resolve().parent.parent / "VERSION", Path(__file__).resolve().parent / "VERSION"):
        if candidate.is_file():
            return candidate.read_text(encoding="utf-8").strip()
    return "unknown"


def result(request_id: Any, payload: dict[str, Any]) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": request_id, "result": payload}


def error(request_id: Any, code: int, message: str) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message}}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True)
    parser.add_argument("--root", required=True, help="the one brain (vault root) this process serves")
    parser.add_argument("--project-id", default="", help="optionally pin every tool to one project")
    parser.add_argument("--read-only", action="store_true")
    parser.add_argument("--tools", default=os.environ.get("MEMTHENA_MCP_TOOLS", "").strip() or "full",
                        help="tool profile: full (default, every tool) or core (recall, search, capture)")
    parser.add_argument("--cwd", default=os.getcwd())
    args = parser.parse_args()
    cli = str(Path(args.cli).resolve())
    try:
        server = Server(cli, args.root, args.read_only, str(Path(args.cwd).resolve()), args.project_id, args.tools)
    except BrainError as failure:
        print(f"memthena mcp: {failure}", file=sys.stderr)
        return 2
    try:
        return serve(server)
    finally:
        shutil.rmtree(server.scratch, ignore_errors=True)


def serve(server: "Server") -> int:
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            response: dict[str, Any] | None = error(None, -32700, "parse error")
        else:
            if not isinstance(message, dict):
                response = error(None, -32600, "invalid request")
            else:
                response = server.handle(message)
        if response is not None:
            sys.stdout.write(json.dumps(response, ensure_ascii=False) + "\n")
            sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
