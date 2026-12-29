#!/usr/bin/env bash
set -euo pipefail
cd "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
BASH_BIN="$BASH" python3 - <<'PY' || { echo 'test-helpers self-check failed' >&2; exit 1; }
import os, re, subprocess, sys, tempfile; from concurrent.futures import ThreadPoolExecutor
shared, root = 'tests/lib/self-check-helpers.sh', os.path.realpath('tests')
def listed(spec): return {('tests/%s-self-check.sh' % f, n) for n, fs in (e.split('=') for e in spec.split()) for f in fs.split(',')}
allow = listed('b=index-cache,pack-freshness,retract-complete,preference-scope,v010-ideas rec=namesake,pack-layout,fair-benchmark episode=personal-eval,episode-lookup cand=quote-grounding,v010-ideas contains=okf')
loads = {'fn': 'eval "$(fn_source "$fn")"', 'pv': 'eval "$pv_src"', 'rt': '. "$fixture/rt25-funcs.sh"', 'x': ''}
allowed_loads = {(f, loads[k]) for f, k in listed('fn=disclosure-equivalence,missing-core-visibility pv=source-aware-revocation-redteam rt=source-aware-revocation-redteam x=evidence-meta,lock-portability,pr24-structural-invariants')}
extract = re.compile(r'''"\$\((?:sed -n '/\^(\w+)\(\) \{/,/\^\}/p'|grep '\^\w+=') "\$cli"\)"''')
target = re.compile((r'"?(?:(D|\$\(cd "D" && pwd\))/|(\$repo_root|\$\{repo_root\})/)?([\w./-]+)"?').replace('D', r'\$\(dirname "\$(?:0|\{BASH_SOURCE\[0\]\})"\)'))
def sh(text, *opts): return subprocess.run([os.environ['BASH_BIN'], '--norc', '--noprofile', *opts], input=text.encode(), capture_output=True, env={'PATH': '/nonexistent'}, cwd='/')
def canon(f, src):
    body = '__memthena_w() { :\n' + src + '\n\n'; ok = not sh(src + '\n', '-n').returncode and sh(body, '-n').returncode and not sh(body + '}\n', '-n').returncode
    return (ok and sh(body + '}\nbuiltin declare -f __memthena_w\n').stdout.decode('utf-8', 'replace')) or sys.exit(f + ': bash cannot parse this file')
LEAD = set('if then else elif do while until ! { time -p builtin command coproc exec --'.split()); bare = lambda x: re.sub(r'''['"\\]''', '', x)
class Scan:
    def __init__(s, t, acc=None): s.t, s.i, s.docs = t, 0, []; s.defs, s.cmds = acc or ([], []); s.block('')
    def c(s, k=1): return s.t[s.i:s.i + k]
    def eat(s, rx): m = re.compile(rx, re.S).match(s.t, s.i); s.i = m.end(); return m
    def bracket(s):
        d = 0
        while s.c() and (d := d + (0 if (s.c() in ('"', "'") and (s.quote() or True)) or s.expand() else {'[': 1, ']': -1}.get(s.eat('.')[0], 0))): pass
        return s.c() or sys.exit('unclosed bracket')
    def arith(s):
        i, d, t = s.i + 3, 0, s.t
        while i < len(t):
            if t[i] in '"\'':
                q = t[i]; i += 1
                while i < len(t) and t[i] != q: i += 2 if q != "'" and t[i] == '\\' else 1
                i += 1; continue
            if t[i] == '(': d += 1
            elif t[i] == ')' and d: d -= 1
            elif t[i] == ')': return i + 1 < len(t) and t[i + 1] == ')'
            i += 1
        return False
    def span(s):  # arithmetic or array literal
        d = 0
        while s.c() and (d := d + (0 if s.c() in ('"', "'") and (s.quote() or True) else 0 if d and s.expand() else {'(': 1, ')': -1}.get(s.eat('.')[0], 0))): pass
    def quote(s, q=None):
        q = q or s.eat('.')[0]
        while s.c() and s.c() != q:
            s.__setattr__('i', s.i + 2) if q != "'" and s.c() == '\\' else s.quote() if q == '}' and s.c() in ('"', "'") else None if q != "'" and s.expand() else s.__setattr__('i', s.i + 1)
        s.i += 1
    def expand(s):
        if s.c(3) == '$((': a = s.arith(); s.i += 1 if a else 2; s.span() if a else s.block(')')
        elif s.c(2) == '$[': s.i += 1; s.bracket()
        elif s.c(2) in ('$(', '<(', '>('): s.i += 2; s.block(')')
        elif s.c(2) == '${': s.i += 2; s.quote('}')
        elif s.c() == '`': Scan(s.eat(r'`((?:\\.|[^`\\])*)`?')[1].replace('\\`', '`'), (s.defs, s.cmds))
        else: return False
        return True
    def word(s):
        s.eat(r'[ \t]*'); a = s.i
        while s.c() and (s.c() not in ' \t\n;&|()<>' or s.c(2) in ('<(', '>(')):
            if s.c() == '\\': s.i += 2
            elif s.c(2) == "$'": s.eat(r"\$'(?:\\.|[^'\\])*'?")
            elif s.c() == '[': s.bracket() if s.i > a and (s.t[s.i - 1].isalnum() or s.t[s.i - 1] in '_]') else s.__setattr__('i', s.i + 1)
            elif s.c() in ('"', "'"): s.quote()
            elif not s.expand(): s.eat(r'''[^ \t\n;&|()<>\\'"$`\[]+|.''')
        if s.c() == '(' and s.t[a:s.i].endswith('='): s.span()
        return s.t[a:s.i]
    def block(s, close):
        w, cases = [], []
        end = lambda w: s.cmds.extend([(w[0], ' '.join(w[1:]))] if w[:1] in (['eval'], ['source'], ['.'], ['alias']) or (w[:1] == ['shopt'] and 'expand_aliases' in w) else []) or []
        while s.c():
            s.eat(r'(?:[ \t]|\\\n)*'); ch = s.c()
            if not ch: break
            if ch in '\n;&|' and s.c(2) != '&>': w = end(w); op = s.eat(r';;&?|;&|\n|.')[0]; cases.__setitem__(-1, 1) if cases and len(op) > 1 else None; [(lambda d: setattr(s, 'i', (lambda m: m.end() if m else sys.exit('heredoc delimiter not found'))(re.compile(r'^\t*' + re.escape(d) + r'$', re.M).search(s.t, s.i))))(s.docs.pop(0)) for _ in iter(lambda: op == '\n' and bool(s.docs), False)]
            elif ch == '#': s.eat(r'#[^\n]*')
            elif ch == ')':
                w = end(w); s.i += 1
                if cases: cases[-1] = 0
                elif close: return
            elif ch == '(':
                if len(w) == 1 and re.compile(r'\(\s*\)').match(s.t, s.i): s.defs.append(w[0]); w = []; s.eat(r'[^)]*\)')
                elif s.c(2) == '((' or w: s.span()
                else: s.i += 1; (cases and cases[-1]) or s.block(')')
            elif ch in '<>&' and s.c(2) not in ('<(', '>('):
                w.pop() if w and w[-1].isdigit() else None; op = s.eat(r'<<<|<<-?|&?[<>]+[&|]?')[0]; arg = s.word()
                if op in ('<<', '<<-'): s.docs.append(bare(arg))
            else:
                x, pat = s.word(), cases and cases[-1]
                if x == 'esac' and cases and not w: cases.pop(); w = [x]
                elif w or pat: w += [] if pat else [x]
                elif x == 'function': s.defs.append(s.word()); s.eat(r'(?:\s*\(\s*\))?')
                elif x == '[[': [s.eat(r'[ \t\n;&|()<>]*') for _ in iter(lambda: bool(s.c()) and s.word() != ']]', False)]
                elif x == 'case': s.word(); s.eat(r'\s*'); s.word(); cases.append(1)
                elif x not in LEAD and not re.match(r'\w+(\[[^]]*\])?\+?=', x): w = [bare(x)]
        end(w)
def read(f): return open(f, encoding='utf-8', errors='replace').read()
names = set(Scan(canon(shared, read(shared))).defs) - {'__memthena_w'} or sys.exit(shared + ' defines no functions')
def check(f, text):  # returns (problems, files it sources)
    sc, deps = Scan(text), []
    bad = ['%s defines %s()' % (f, n) for n in sc.defs if n in names and (f, n) not in allow]
    for cmd, arg in sc.cmds:
        e, m, found = extract.fullmatch(arg), target.fullmatch(arg), []
        if (f, cmd + ' ' + arg) in allowed_loads or (cmd == 'eval' and (f, '') in allowed_loads and e and e[1] not in names): continue
        if cmd != 'eval' and m and arg.startswith('"') == arg.endswith('"'):
            bases = [os.path.dirname(f)] if m[1] else ['.'] if m[2] else ['.', os.path.dirname(f)]; found = [os.path.normpath(p) for p in (os.path.join(b, m[3]) for b in bases) if os.path.isfile(p)]
        if found and all(os.path.commonpath([os.path.realpath(p), root]) == root for p in found): deps += found
        else: bad.append('%s: %s %s is not a scanned file under tests' % (f, cmd, arg))
    return bad, deps
def listing(top, same):
    seen, top_r = set(), os.path.realpath(top)
    for d, dirs, fs in os.walk(top, onerror=sys.exit, followlinks=True):
        r = os.path.realpath(d)
        if r in seen or top_r.startswith(r.rstrip('/') + '/'): dirs[:] = []; continue
        seen.add(r); yield from (p for p in (os.path.join(d, n) for n in fs) if p.endswith(('.sh', '.bash')) and os.path.isfile(p) and not os.path.samefile(p, same))
with tempfile.TemporaryDirectory() as tmp:  # built-in regression cases: B1, B2, B3, C1, C2
    n, T = sorted(names)[0], tmp + '/t'; os.mkdir(T); open(T + '/s.sh', 'w').close(); os.link(T + '/s.sh', T + '/h.sh'); open(tmp + '/o.sh', 'w').close(); os.symlink('..', T + '/up'); os.symlink('.', T + '/me')
    if list(listing(T, T + '/s.sh')): sys.exit('regression: symlink loop or same-file identity')
    for case in ['%s() if :; then :; fi', '%s() for _ in 1; do :; done', '%s() case 1 in *) :;; esac', 'function %s { : }; :; }', "eval '%s() { :; }'", 'eval "$cmd"', "source /dev/stdin <<'E'\n:\nE", '. "$cmd/daemon-harness.sh"', 'source ' + T + '/s.sh', 'if . "$(dirname "$0")/../x"; then :; fi']:
        if not check('tests/case.sh', canon('case', case.replace('%s', n)))[0]: sys.exit('regression: accepted ' + case)
    if check('tests/case.sh', canon('case', '. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"')) != ([], [shared]): sys.exit('regression: rejected the shared helper')
todo, done, bad, pool = sorted(listing('tests', shared)), set(), [], ThreadPoolExecutor(8)
while todo:
    todo = [f for f in dict.fromkeys(todo) if f not in done and not os.path.samefile(f, shared)]; done.update(todo)
    res = [check(f, t) for f, t in zip(todo, pool.map(lambda f: canon(f, read(f)), todo))]
    bad += [b for r in res for b in r[0]]; todo = [d for r in res for d in r[1]]
if bad: sys.exit('\n'.join(bad))
PY
echo 'test-helpers self-check passed'
