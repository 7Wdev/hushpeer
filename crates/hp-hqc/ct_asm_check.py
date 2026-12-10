"""Lists the conditional branches of hp-hqc's secret-touching functions in the compiled code.

Usage (from anywhere in the workspace): python -I crates/hp-hqc/ct_asm_check.py [TARGET ...]
Default targets: x86_64-pc-windows-msvc and aarch64-linux-android (the phones); any installed
target works. It builds hp-hqc in release with `--cfg hp_hqc_ct_asm` (which keeps the functions
below out of line) into target/ct-asm (or $CARGO_TARGET_DIR/ct-asm), and prints, for each
conditional branch, the instruction that set its condition. A reviewer then checks that every
one is a loop bound or another public value. CONSTANT-TIME.md records the last review. Re-run it
after a toolchain update: a compiler may turn a mask into a branch (it did; see that note).
"""
import os, pathlib, re, subprocess, sys

FUNCS = ['write_support', 'sample_fixed_wt_rej', 'sample_fixed_wt_mod', 'base_mul_acc']
X86_FLAGS = re.compile(r'^\s+(cmp|test|sub|add|and|or|xor|inc|dec|neg|bt|sh[lr]|sar)[a-z]*\s')
ARM_FLAGS = re.compile(r'^\s+(cmp|cmn|subs|adds|tst|ands|bics|ccmp)\s')
crate = pathlib.Path(__file__).resolve().parent
base = pathlib.Path(os.environ.get('CARGO_TARGET_DIR', crate.parent.parent / 'target')) / 'ct-asm'
targets = sys.argv[1:] or ['x86_64-pc-windows-msvc', 'aarch64-linux-android']
for target in targets:
    arm = target.startswith('aarch64')
    subprocess.run(['cargo', 'rustc', '-q', '-p', 'hp-hqc', '--release', '--lib', '--target', target,
                    '--target-dir', str(base), '--', '--emit', 'asm', '--cfg', 'hp_hqc_ct_asm'],
                   cwd=crate, check=True)
    asm = max((base / target).rglob('hp_hqc*.s'), key=lambda p: p.stat().st_mtime)
    lines = asm.read_text(encoding='utf-8', errors='replace').splitlines()
    cond = re.compile(r'^\s+(b\.[a-z]+|cbn?z|tbn?z)\s' if arm else r'^\s+(j(?!mp\b)[a-z]+)\s')
    flags = ARM_FLAGS if arm else X86_FLAGS
    print(f'### {target}')
    cur = None
    for i, l in enumerate(lines):
        m = re.match(r'^([A-Za-z_$][^\s:]*):', l)
        if m and not m.group(1).startswith(('L', '.L', '$')):
            cur = next((f for f in FUNCS if f in m.group(1)), None)
            if cur:
                print(f'== {cur}')
            continue
        if cur and cond.match(l):
            ins = l.split()[0]
            src = l.strip() if ins in ('cbz', 'cbnz', 'tbz', 'tbnz') else next(
                (lines[j].strip() for j in range(i - 1, max(0, i - 40), -1) if flags.match(lines[j])), '?')
            print(f'   {l.strip():30s} set by: {src}')
