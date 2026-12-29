#!/usr/bin/env bash
# Exactly one civil_from_days, in core/src/civil.rs. Scanned: every file in rustc's dep-info for core,
# every core/src/**/*.rs, and all that include!, #[path] (also in cfg_attr) or mod pull in from them,
# even under a disabled cfg. Rust source outside core/src fails. Files reached only through
# include_str!/include_bytes! are data. Accepted residuals: macro-generated names, renamed copies.
set -euo pipefail
cd "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
python3 - <<'PY'
import os, re, subprocess, sys, tempfile
real, join = os.path.realpath, os.path.join
tok = re.compile(r'''//[^\n]*|/\*.*?(?:\*/|\Z)|(?<!\w)[bc]?r(?P<h>#*)"(?P<r>.*?)"(?P=h)|[bc]?"(?P<s>(?:\\.|[^"\\])*)"|\x27(?:\\(?:u\{\w+\}|x..|.)|[^\\\x27\n])\x27|(?:r#)?\w+|\S''', re.S)
class Bad(Exception): pass
def need(ok, msg):
    if not ok: raise Bad(msg)
def depinfo(main, top, tmp):
    out = join(tmp, 'deps.d')
    if os.path.exists(out): os.remove(out)
    env = dict(os.environ, CARGO_MANIFEST_DIR=os.path.dirname(os.path.dirname(main)), CARGO_PKG_VERSION='0.0.0', CARGO_PKG_NAME='core', CARGO_CRATE_NAME='core')
    p = subprocess.run(['rustc', '--edition', '2021', '--crate-type', 'lib', '--error-format=short', '--emit=dep-info=' + out, top], capture_output=True, text=True, env=env)
    # Dependency crates are not built; only the unresolved names that causes are tolerated.
    errs = [l for l in p.stderr.splitlines() if re.search(r'(^|: )error', l) and not re.search(r'error\[E04(12|22|25|32|33|63)\]|^error: aborting due to', l)]
    need(p.returncode in (0, 1) and not errs and os.path.isfile(out), 'could not produce dep-info for %s\n%s' % (main, '\n'.join(errs[:5]) or p.stderr[-500:]))
    deps = {real(d.replace('\\ ', ' ')) for d in re.findall(r'(?:\\ |[^ ])+', open(out).readline().rstrip('\n').split(': ', 1)[1])}
    need(real(main) in deps, 'dep-info lacks ' + main); return deps - {real(top)} | {real(main)}
def tokens(f):
    for m in tok.finditer(open(f, encoding='utf-8', errors='replace').read()):
        s = m['s'] if m['r'] is None else m['r']
        if s is not None: yield ('"', s if m['r'] is not None or '\\' not in s else None)
        elif not m[0].startswith(('//', '/*')): yield (m[0][2:] if m[0].startswith('r#') else m[0],)
def check(src, tmp):
    src = real(src); main, want = join(src, 'main.rs'), join(src, 'civil.rs')
    deps = depinfo(main, main, tmp)
    code = {real(join(d, n)) for d, _, ns in os.walk(src, onerror=lambda e: need(0, e), followlinks=True) for n in ns if n.endswith('.rs')}
    if deps - code:  # re-expand with the data macros stubbed out; whatever is still loaded is code
        top = join(tmp, 'shadow.rs')
        open(top, 'w').write(''.join('macro_rules! %s { ($($t:tt)*) => { "" } }\n' % n for n in ('include_str', 'include_bytes')) + 'include!(r##"%s"##);\n' % main)
        code |= depinfo(main, top, tmp)
    todo, defs = list(code), []
    while todo:
        f = todo.pop(); here = os.path.dirname(f); sub = f[:-3] if f.endswith('.rs') else here
        ts = list(tokens(f)) + [('',)] * 5; k = [t[0] for t in ts]; attr = 0
        def lit(i):
            need(k[i] == '"' and ts[i][1] is not None and k[i + 1] in (')', ']', '}', ','), f + ': include! and #[path] need a plain string literal')
            return ts[i][1]
        for i, w in enumerate(k):
            refs = []
            if w == 'fn' and k[i + 1] == 'civil_from_days': defs.append(f)
            elif w == 'include': need(k[i + 1] == '!', f + ': include must be include! with a plain string literal'); refs = [join(here, lit(i + 3))]
            elif w == 'mod' and k[i + 2] == ';': refs = [p for b in (here, sub) for p in (join(b, k[i + 1] + '.rs'), join(b, k[i + 1], 'mod.rs')) if os.path.isfile(p)]
            elif w == '[' and (attr or k[i - 1] == '#'): attr += 1
            elif w == ']' and attr: attr -= 1
            elif attr and w == 'path' and k[i + 1] == '=' and k[i - 1] in ('[', ',', '('):
                refs = [p for p in (join(here, lit(i + 2)), join(sub, lit(i + 2))) if os.path.isfile(p)] or [join(here, lit(i + 2))]
            for p in map(real, refs):
                need(os.path.isfile(p), '%s: missing Rust source %s' % (f, p))
                if p not in code: code.add(p); todo.append(p)
    out = sorted(p for p in code if os.path.commonpath([p, src]) != src)
    need(not out, 'Rust source outside core/src: ' + ', '.join(out))
    need(defs == [want], 'need exactly one civil_from_days(), in core/src/civil.rs. Found: ' + (', '.join(defs) or '(none)'))
with tempfile.TemporaryDirectory() as tmp:
    try: check('core/src', tmp)
    except (Bad, OSError) as e: sys.exit('civil-date self-check: %s' % e)
    t, fn = join(tmp, 't', 'src'), 'pub fn civil_from_days() {}\n'  # built-in regression cases: A1, A2
    os.makedirs(t); open(join(t, 'civil.rs'), 'w').write(fn); open(join(t, 'a.inc'), 'w').write('include!("b.inc");'); open(join(t, 'b.inc'), 'w').write(fn); open(join(t, '../o.rs'), 'w').write('pub const X: u8 = 0;')
    for extra, good in [('const D: &str = include_str!("../o.rs"); const E: &str = include_str!("b.inc");', 1), ('mod m { include!("a.inc"); }', 0), ('#[cfg(any())] mod m { include!("a.inc"); }', 0),
                        ('const D: &str = include_str!("b.inc"); mod m { include!("b.inc"); }', 0), ('const D: &[u8] = include_bytes!("../o.rs"); include!("../o.rs");', 0),
                        ('#[cfg_attr(all(), path = "../o.rs")] mod m;', 0), ('#[cfg(any())] #[path = "../o.rs"] mod m;', 0), ('fn broken( {', 0)]:
        open(join(t, 'main.rs'), 'w').write('mod civil;\n' + extra)
        try: check(t, tmp); ok = 1
        except Bad: ok = 0
        if ok != good: sys.exit('civil-date self-check: regression on ' + extra)
PY
echo 'civil-date self-check passed'
