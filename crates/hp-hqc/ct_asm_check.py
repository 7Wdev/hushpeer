"""Lists the conditional branches of hp-hqc's secret-touching functions in the compiled code,
and checks them against the reviewed list.

Usage (from anywhere in the workspace):
    python -I crates/hp-hqc/ct_asm_check.py [TARGET ...]            list, for a reviewer
    python -I crates/hp-hqc/ct_asm_check.py --check [TARGET ...]    CI: compare with the list
    python -I crates/hp-hqc/ct_asm_check.py --update [TARGET ...]   rewrite the list's lines

Default targets: x86_64-pc-windows-msvc and aarch64-linux-android (the phones); any installed
target works. It builds hp-hqc in release with `--cfg hp_hqc_ct_asm` (which keeps the functions
below out of line) into target/ct-asm (or $CARGO_TARGET_DIR/ct-asm). For each conditional
branch it finds the instruction that set its condition.

The reviewed list is ct_asm_allow.txt: one line per branch, `TARGET FUNCTION BRANCH <- SETTER
# why`, registers as R, memory operands as M, immediates kept. `--check` fails (exit 1) when a
target's branches differ from the list in any way, when one of the functions is missing, or when
a line is still marked `# REVIEW`. A compiler may turn a mask into a branch (rustc did:
CONSTANT-TIME.md, finding 1), so a new toolchain that changes these functions fails the check
until someone reviews the new branches. `--update` writes the target's lines from the compiled
code, keeping the reason of every line that did not change and marking the others `# REVIEW`;
the reviewer replaces each mark with the reason the branch is on a public value.
"""
import collections, os, pathlib, re, subprocess, sys

FUNCS = ['write_support', 'sample_fixed_wt_rej', 'sample_fixed_wt_mod', 'base_mul_acc']
X86_FLAGS = re.compile(r'^\s+(cmp|test|sub|add|and|or|xor|inc|dec|neg|bt|sh[lr]|sar)[a-z]*\s')
ARM_FLAGS = re.compile(r'^\s+(cmp|cmn|subs|adds|tst|ands|bics|ccmp)\s')
ARM_SELF = ('cbz', 'cbnz', 'tbz', 'tbnz')
DEFAULT = ['x86_64-pc-windows-msvc', 'aarch64-linux-android']
crate = pathlib.Path(__file__).resolve().parent
allow_file = crate / 'ct_asm_allow.txt'
base = pathlib.Path(os.environ.get('CARGO_TARGET_DIR', crate.parent.parent / 'target')) / 'ct-asm'


def norm(ins, arm):
    """An instruction without registers, memory operands or labels: R, M; immediates kept."""
    s = re.sub(r'\s+', ' ', ins.strip())
    if arm:
        s = re.sub(r'\[[^\]]*\]!?', 'M', s)
        s = re.sub(r'\b([xw]\d+|[xw]zr|sp)\b', 'R', s)
    else:
        s = re.sub(r'-?\w*\(%[^)]*\)', 'M', s)
        s = re.sub(r'%[a-z0-9]+', 'R', s)
    return re.sub(r'\s*,?\s*\.?L\w+$', '', s)


def branches(target):
    """{function: [(listing line, signature)]} for the target's compiled code."""
    arm = target.startswith('aarch64')
    subprocess.run(['cargo', 'rustc', '-q', '-p', 'hp-hqc', '--release', '--lib', '--target', target,
                    '--target-dir', str(base), '--', '--emit', 'asm', '--cfg', 'hp_hqc_ct_asm'],
                   cwd=crate, check=True)
    asm = max((base / target).rglob('hp_hqc*.s'), key=lambda p: p.stat().st_mtime)
    lines = asm.read_text(encoding='utf-8', errors='replace').splitlines()
    cond = re.compile(r'^\s+(b\.[a-z]+|cbn?z|tbn?z)\s' if arm else r'^\s+(j(?!mp\b)[a-z]+)\s')
    flags = ARM_FLAGS if arm else X86_FLAGS
    found = {}
    cur = None
    for i, l in enumerate(lines):
        m = re.match(r'^([A-Za-z_$][^\s:]*):', l)
        if m and not m.group(1).startswith(('L', '.L', '$')):
            cur = next((f for f in FUNCS if f in m.group(1)), None)
            if cur:
                found.setdefault(cur, [])
            continue
        if cur and cond.match(l):
            ins = l.split()[0]
            if ins in ARM_SELF:
                src, sig = l.strip(), norm(l, arm)
            else:
                src = next((lines[j].strip() for j in range(i - 1, max(0, i - 40), -1) if flags.match(lines[j])), '?')
                sig = f'{ins} <- {norm(src, arm) if src != "?" else "?"}'
            found[cur].append((f'{l.strip():30s} set by: {src}', sig))
    return found


def read_allow():
    """[(target, function, signature, reason)] and the header lines."""
    rows, head = [], []
    if allow_file.exists():
        for l in allow_file.read_text(encoding='utf-8').splitlines():
            if not l.strip() or l.startswith('#'):
                head.append(l)
                continue
            body, _, why = l.partition(' # ')
            target, func, sig = body.strip().split(' ', 2)
            rows.append((target, func, sig.strip(), why.strip()))
    return rows, head


def rustc_version():
    return subprocess.run(['rustc', '--version'], capture_output=True, text=True).stdout.strip()


def main():
    args = sys.argv[1:]
    mode = args.pop(0) if args and args[0] in ('--check', '--update') else None
    targets = args or DEFAULT
    rows, head = read_allow()
    failed = False
    print(rustc_version())
    for target in targets:
        found = branches(target)
        print(f'### {target}')
        if mode is None:
            for f in FUNCS:
                if f in found:
                    print(f'== {f}')
                    for listing, _ in found[f]:
                        print(f'   {listing}')
            continue
        got = collections.Counter((f, sig) for f in found for _, sig in found[f])
        want = collections.Counter((f, sig) for t, f, sig, _ in rows if t == target)
        if mode == '--update':
            why = {(f, sig): w for t, f, sig, w in rows if t == target}
            keep = [r for r in rows if r[0] != target]
            new = [(target, f, sig, why.get((f, sig), 'REVIEW')) for f in FUNCS for _, sig in found.get(f, [])]
            rows = keep + new
            print(f'   {len(new)} lines; {sum(1 for r in new if r[3] == "REVIEW")} to review')
            continue
        bad = False
        for f in FUNCS:
            if f not in found:
                print(f'   MISSING: {f} is not in the compiled code (renamed or inlined?)')
                bad = True
        for (f, sig), n in sorted((got - want).items()):
            print(f'   NEW ({n}x): {f}: {sig}')
            bad = True
        for (f, sig), n in sorted((want - got).items()):
            print(f'   GONE ({n}x): {f}: {sig}')
            bad = True
        for t, f, sig, w in rows:
            if t == target and w in ('', 'REVIEW'):
                print(f'   NOT REVIEWED: {f}: {sig}')
                bad = True
        if not bad:
            print(f'   ok: {sum(got.values())} branches, all on the reviewed list')
        failed |= bad
    if mode == '--update':
        rows.sort(key=lambda r: (r[0], FUNCS.index(r[1]) if r[1] in FUNCS else 99))
        text = '\n'.join(head + [f'{t} {f} {sig} # {w}' for t, f, sig, w in rows]) + '\n'
        allow_file.write_text(text, encoding='utf-8', newline='\n')
        print(f'wrote {allow_file.name}: review every "# REVIEW" line before committing')
    if failed:
        print('FAILED: the compiled code\'s branches differ from the reviewed list. Review them '
              '(CONSTANT-TIME.md, "Re-running"): a branch on a secret value is a timing leak.')
        sys.exit(1)


main()
