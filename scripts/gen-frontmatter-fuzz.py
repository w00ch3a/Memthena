#!/usr/bin/env python3
"""Write a few thousand adversarial frontmatter fixtures. Synthetic only."""
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / "frontmatter-fuzz"

TEMPLATES = [
    "---\ntype: Claim\ntitle: {title}\nbrain_principal: {principal}\nbrain_sensitivity: internal\n---\nbody {n}\n",
    "---\ntype: Claim\ntitle: {title}\n<<: *base\nbrain_sensitivity: internal\n---\nbody {n}\n",
    "---\ntype: Claim\ntitle: {title}\ntitle: other\nbrain_principal: alice\n---\nbody {n}\n",
    "\ufeff---\ntype: Claim\ntitle: {title}\nbrain_audience: [alice, bob]\n---\nbody {n}\n",
    "---\r\ntype: Claim\r\ntitle: {title}\r\nbrain_principal: alice\r\n---\r\nbody {n}\r\n",
    "---\ntype: Claim\ntitle: {title}\nbrain_principal: &p alice\nbrain_audience: *p\n---\nbody {n}\n",
    "---\ntype: Claim\ntitle: !!str {title}\nbrain_sensitivity: private\n---\nbody {n}\n",
    "---\ntype: Claim\ntitle: {title}\nbrain_principal: !secret alice\n---\nbody {n}\n",
    "  ---\ntype: Claim\ntitle: {title}\nbrain_principal: alice\n---\nbody {n}\n",
    "---\ntype: Claim\ntitle: {title}\nbrain_share_scope: this-owner\nbrain_share_owner: owner\n---\nbody {n}\n",
]


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.md"):
        old.unlink()
    n = 0
    principals = ["alice", "bob", "owner", "[alice, bob]", ""]
    for i in range(2400):
        tmpl = TEMPLATES[i % len(TEMPLATES)]
        text = tmpl.format(title=f"Case {i}", principal=principals[i % len(principals)], n=i)
        if i % 17 == 0:
            text = text.replace("brain_principal: alice", "brain_principal: alice\nbrain_principal: bob")
        if i % 19 == 0:
            text = "# comment\n\n" + text
        (OUT / f"case-{i:04d}.md").write_text(text, encoding="utf-8")
        n += 1
    print(f"wrote {n} fixtures to {OUT}")


if __name__ == "__main__":
    main()
