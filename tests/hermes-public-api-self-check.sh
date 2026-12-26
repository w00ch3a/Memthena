#!/usr/bin/env bash
# The Hermes plugin uses only Hermes 1.0's public plugin API.
# Every import of a Hermes core module in integrations/hermes/llm-brain must be
# on the vendored hermes_cli/data/plugin_api.json (same rules as Hermes'
# `plugin_validate_private_imports`), and every PluginContext attribute the
# plugin touches must be a public PluginContext method.  When HERMES_SOURCE_ROOT
# points at a Hermes checkout that ships the validator, it is run as well.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
# shellcheck source=tests/daemon-harness.sh
source "$repo_root/tests/daemon-harness.sh"
daemon_harness_init
python3 - "$repo_root" "${HERMES_SOURCE_ROOT:-}" <<'PY'
import ast, json, sys
from pathlib import Path

repo, hermes_root = Path(sys.argv[1]), sys.argv[2]
fixture = repo / "tests/fixtures/hermes-1.0"
api = json.loads((fixture / "plugin_api.json").read_text(encoding="utf-8"))
public = {entry for group in api["groups"] for entry in group["entries"]}
ctx_names = set((fixture / "plugin_context_names.txt").read_text().split())
plugin = repo / "integrations/hermes/llm-brain"
core = {"agent", "hermes_cli", "hermes_state", "hermes_state_registry", "hermes_constants", "gateway",
        "plugins", "tools", "run_agent", "cli", "cron", "acp_adapter", "hermes_agent", "batch_runner"}

def is_public(module, name):
    if module in public and not name.startswith("_"):
        return True
    return f"{module}:{name}" in public or (not name and module in public) or f"{module}.{name}" in public

bad, seen, ctx_bad = [], 0, []
for path in sorted(plugin.rglob("*.py")):
    tree = ast.parse(path.read_text(encoding="utf-8"))
    rel = path.relative_to(plugin)
    for node in ast.walk(tree):
        pairs = []
        if isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            pairs = [(node.module, alias.name) for alias in node.names]
        elif isinstance(node, ast.Import):
            pairs = [(alias.name, "") for alias in node.names]
        for module, name in pairs:
            if module.split(".")[0] not in core:
                continue
            seen += 1
            if not is_public(module, name):
                bad.append(f"{rel}:{node.lineno} {module}{'.' + name if name else ''}")
        # ctx.X and getattr(ctx, "X") on the PluginContext handed to register().
        if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name) and node.value.id == "ctx":
            if node.attr not in ctx_names:
                ctx_bad.append(f"{rel}:{node.lineno} ctx.{node.attr}")
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in {"getattr", "hasattr"}
                and len(node.args) >= 2 and isinstance(node.args[0], ast.Name) and node.args[0].id == "ctx"
                and isinstance(node.args[1], ast.Constant) and isinstance(node.args[1].value, str)):
            if node.args[1].value not in ctx_names and node.args[1].value not in {"profile_name", "on_unload"}:
                ctx_bad.append(f"{rel}:{node.lineno} getattr(ctx, {node.args[1].value!r})")
assert seen > 0, "no Hermes imports found: the scan is not looking at the plugin"
assert not bad, "private Hermes imports (not on the 1.0 plugin API):\n" + "\n".join(bad)
assert not ctx_bad, "non-public PluginContext attributes:\n" + "\n".join(ctx_bad)

# Negative control: the 0.15 private imports must be flagged by the same rule.
for module, name in [("agent.context_compressor", "ContextCompressor"), ("agent.redact", "redact_for_egress"),
                     ("hermes_cli.plugins", "VALID_HOOKS")]:
    assert not is_public(module, name), (module, name)
assert is_public("agent.redact", "redact_sensitive_text") and is_public("agent.memory_provider", "MemoryProvider")

validator = Path(hermes_root) / "hermes_cli/plugin_validate_private_imports.py" if hermes_root else None
if validator and validator.is_file():
    sys.path.insert(0, hermes_root)
    from hermes_cli import plugin_validate_private_imports as v
    found = v.private_import_findings(plugin) + v.private_attribute_findings(plugin)
    assert not found, "Hermes validator: " + "; ".join(found)
    print("hermes-validator=ok")
print(f"hermes-public-api-self-check=ok imports={seen}")
PY
