"""The first-contact table of M4 spec §15.18/§15.22 and M4c acceptance A6: seven phone-profile
conditions, each `latency_first_contact_through_a_single_use_invite` with N runs (default 30), on
internet paths with seed 1, in release.

Usage (from anywhere in the workspace): python -I crates/hp-netsim/latency_table.py [--runs N]
    [--only NAME,NAME] [--out FILE]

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


def run(exe, old, side, runs):
    env = {k: v for k, v in os.environ.items() if not k.startswith(('HP_SIM_', 'HP_NETSIM_', 'HP_NODE_TRACE', 'HP_LATENCY_'))}
    env.update(HP_NETSIM_SEED='1', HP_NETSIM_PATHS='internet', HP_LATENCY_RUNS=str(runs), HP_SIM_OLD_PHONE=old,
               HP_SIM_OLD_SIDE=side)
    p = subprocess.run([exe, '--ignored', '--exact', TEST, '--nocapture', '--test-threads', '1'], cwd=crate, env=env,
                       capture_output=True, text=True, encoding='utf-8', errors='replace')
    got = {}
    for line in (p.stdout + p.stderr).splitlines():
        m = SUMMARY.match(line)
        if m:
            got[m.group(1).split()[-1].strip(')')] = tuple(float(x) for x in m.group(3, 4, 5)) + (int(m.group(2)),)
    return p.returncode, got


def cell(v, p50_max, p95_max, worst=True):
    p50, p95, top, _ = v
    miss = p50 > p50_max or (p95_max is not None and p95 > p95_max)
    s = f'{p50:.2f} / {p95:.2f}' + (f' / {top:.2f}' if worst else '')
    return s + (' ✗' if miss else '')


def main():
    sys.stdout.reconfigure(encoding='utf-8')
    args = sys.argv[1:]
    runs, only, out = 30, None, None
    while args:
        a = args.pop(0)
        if a == '--runs':
            runs = int(args.pop(0))
        elif a == '--only':
            only = set(args.pop(0).split(','))
        elif a == '--out':
            out = pathlib.Path(args.pop(0))
        else:
            sys.exit(__doc__)
    head = subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], cwd=crate, capture_output=True, text=True).stdout.strip()
    exe = test_binary()
    rows = [f'Tree `{head}`, {runs} runs per condition, internet paths, seed 1. Seconds; knock p50 / p95, '
            'then p50 / p95 / worst run.', '',
            '| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter (p50 ≤ 5, p95 ≤ 8) |',
            '|---|---|---|---|']
    for name, label, old, side in CONDITIONS:
        if only and name not in only:
            continue
        code, got = run(exe, old, side, runs)
        if code != 0 or set(got) != {'knock', 'joiner', 'inviter'}:
            row = f'| {label} | test failed (exit {code}) | | |'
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
