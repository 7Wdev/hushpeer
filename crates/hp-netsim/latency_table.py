"""The first-contact table of M4 spec §15.18/§15.22 and M4c acceptance A6: seven phone-profile
conditions, each `latency_first_contact_through_a_single_use_invite` with N runs (default 30), on
internet paths with seed 1, in release.

Usage (from anywhere in the workspace): python -I crates/hp-netsim/latency_table.py [--runs N]
    [--only NAME,NAME] [--out FILE] [--phones FILE]

`--phones FILE` (the old-phone farm): instead of the seven conditions, one row per phone and end of
its range, from a tab-separated file (`#` starts a comment line), one phone per line:
    NAME  LABEL  SIDE  LOW  HIGH  SOURCES
SIDE is `a`, `b` or `both` (`HP_SIM_OLD_SIDE`); LOW and HIGH are `HP_SIM_OLD_PHONE` values
(`THREADS,SLOWDOWN,MINT_SLOWDOWN[,GPU]`) for the slow and the fast end of the phone's measured
range; SOURCES says where each number comes from and may not be empty. Each phone gives two rows,
`NAME-low` and `NAME-high`; `--only` takes those names. The seven conditions are not changed.

It prints a Markdown table: knock p50/p95, and p50 / p95 / worst run at the joiner and at the
inviter, in seconds, with ✗ on a missed target (knock p50 ≤ 3 s; joiner and inviter p50 ≤ 5 s,
p95 ≤ 8 s). The conditions are the ones of the 2026-12-09 table (§15.22, on `434434e`), so a later
tree (M4c, suite 0x02) is compared with the same settings. Every other simulator knob is cleared
first. Run nothing else on the PC meanwhile: other work skews the timings (CLAUDE.md, real runs).
"""
import json, os, pathlib, re, subprocess, sys

# name, label, HP_SIM_OLD_PHONE (threads, slowdown, mint slowdown, GPU Mtries/s), HP_SIM_OLD_SIDE
CONDITIONS = [
    ('flag', 'Flagship on both sides', '4,1.16,1.81,550', 'both'),
    ('bud-b', 'Budget 2022 as the joiner', '4,6.4,10.1,32', 'b'),
    ('bud-both', 'Budget 2022 on both sides', '4,6.4,10.1,32', 'both'),
    ('budc-both', 'Budget 2022, cautious, both sides', '4,6.4,12.1,22', 'both'),
    ('old-b', 'Old low-end as the joiner', '5,11.1,18.8,10', 'b'),
    ('old-both', 'Old low-end on both sides', '5,11.1,18.8,10', 'both'),
    ('oldc-both', 'Old low-end, cautious, both sides', '5,11.1,22.5,6', 'both'),
]
TEST = 'latency_first_contact_through_a_single_use_invite'
SUMMARY = re.compile(r'^\[latency\] first contact, single-use invite: (first link \(the knock\)|contact at the joiner|'
                     r'contact at the inviter): n=(\d+) p50 ([\d.]+) s p95 ([\d.]+) s min [\d.]+ max ([\d.]+)')
crate = pathlib.Path(__file__).resolve().parent


def test_binary():
    """Builds the `app` test in release once and returns its path."""
    out = subprocess.run(['cargo', 'test', '-q', '-p', 'hp-netsim', '--release', '--test', 'app', '--no-run',
                          '--message-format', 'json'], cwd=crate, check=True, capture_output=True, text=True,
                         encoding='utf-8', errors='replace').stdout
    for line in out.splitlines():
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if m.get('reason') == 'compiler-artifact' and m.get('executable') and m['target']['name'] == 'app':
            return m['executable']
    sys.exit('the app test binary was not found')


def phones(path):
    """The farm's conditions from `path` (see the module text): (name, label, old, side) rows."""
    rows = []
    for n, line in enumerate(path.read_text(encoding='utf-8').splitlines(), 1):
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        f = [x.strip() for x in line.split('\t')]
        if len(f) != 6 or not all(f):
            sys.exit(f'{path}:{n}: want NAME, LABEL, SIDE, LOW, HIGH and SOURCES, tab-separated, none empty')
        name, label, side, low, high, _sources = f
        if side not in ('a', 'b', 'both'):
            sys.exit(f'{path}:{n}: SIDE is a, b or both')
        for v in (low, high):
            p = v.split(',')
            try:
                ok = len(p) in (3, 4) and int(p[0]) >= 1 and all(float(x) > 0 for x in p[1:3]) and (len(p) == 3 or float(p[3]) >= 0)
            except ValueError:
                ok = False
            if not ok:
                sys.exit(f'{path}:{n}: {v!r} is not THREADS,SLOWDOWN,MINT_SLOWDOWN[,GPU]')
        rows.append((f'{name}-low', f'{label}, slow end', low, side))
        rows.append((f'{name}-high', f'{label}, fast end', high, side))
    if not rows:
        sys.exit(f'{path}: no phones')
    return rows


def run(exe, old, side, runs):
    env = {k: v for k, v in os.environ.items() if not k.startswith(('HP_SIM_', 'HP_NETSIM_', 'HP_NODE_TRACE', 'HP_LATENCY_'))}
    env.update(HP_NETSIM_SEED='1', HP_NETSIM_PATHS='internet', HP_LATENCY_RUNS=str(runs), HP_SIM_OLD_PHONE=old,
               HP_SIM_OLD_SIDE=side)
    p = subprocess.run([exe, '--ignored', '--exact', TEST, '--nocapture', '--test-threads', '1'], cwd=crate, env=env,
                       capture_output=True, text=True, encoding='utf-8', errors='replace')
    got, lines = {}, (p.stdout + p.stderr).splitlines()
    for line in lines:
        m = SUMMARY.match(line)
        if m:
            got[m.group(1).split()[-1].strip(')')] = tuple(float(x) for x in m.group(3, 4, 5)) + (int(m.group(2)),)
    return p.returncode, got, lines


def cell(v, p50_max, p95_max, worst=True):
    p50, p95, top, _ = v
    miss = p50 > p50_max or (p95_max is not None and p95 > p95_max)
    s = f'{p50:.2f} / {p95:.2f}' + (f' / {top:.2f}' if worst else '')
    return s + (' ✗' if miss else '')


def main():
    sys.stdout.reconfigure(encoding='utf-8')
    args = sys.argv[1:]
    runs, only, out, conditions = 30, None, None, CONDITIONS
    while args:
        a = args.pop(0)
        if a == '--runs':
            runs = int(args.pop(0))
        elif a == '--only':
            only = set(args.pop(0).split(','))
        elif a == '--out':
            out = pathlib.Path(args.pop(0))
        elif a == '--phones':
            conditions = phones(pathlib.Path(args.pop(0)))
        else:
            sys.exit(__doc__)
    head = subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], cwd=crate, capture_output=True, text=True).stdout.strip()
    exe = test_binary()
    rows = [f'Tree `{head}`, {runs} runs per condition, internet paths, seed 1. Seconds; knock p50 / p95, '
            'then p50 / p95 / worst run.', '',
            '| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter (p50 ≤ 5, p95 ≤ 8) |',
            '|---|---|---|---|']
    for name, label, old, side in conditions:
        if only and name not in only:
            continue
        code, got, lines = run(exe, old, side, runs)
        if code != 0 or set(got) != {'knock', 'joiner', 'inviter'}:
            row = f'| {label} | test failed (exit {code}) | | |'
            # The test's own last 40 lines, so a failure can be read without a rerun.
            print(f'--- {name} ({old}, {side}): exit {code}, last 40 lines of the test ---', file=sys.stderr)
            print('\n'.join(lines[-40:]), file=sys.stderr, flush=True)
        else:
            row = (f'| {label} | {cell(got["knock"], 3.0, None, worst=False)} | {cell(got["joiner"], 5.0, 8.0)} '
                   f'| {cell(got["inviter"], 5.0, 8.0)} |')
        rows.append(row)
        print(row, flush=True)
    text = '\n'.join(rows) + '\n'
    if out:
        out.write_text(text, encoding='utf-8')
    print()
    print(text)


main()
