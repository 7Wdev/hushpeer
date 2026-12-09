#!/usr/bin/env python3
"""Privacy check for this public repository (owner request, 2026-12-08).

Finds what must never be committed: public IP addresses, paths from someone's machine that
name a user, and private key blocks. In documentation (Markdown, and anything under docs/) it
also finds concrete private host addresses: RFC 1918, the carrier-grade NAT range 100.64.0.0/10,
and link-local (orch, 2026-12-09); commit messages are checked for these too. Range forms (`10.0.0.0/8`, a network address ending in `.0`)
and code, where such addresses are test fixtures, are not flagged. It cannot know every secret (a knock secret, an invite
link, a key in another format); the rule in CLAUDE.md covers those.

Findings never print the value, only where it is, so CI logs of this public repository do
not repeat it. Run with --show on your own machine to see the values.

    python tools/privacy-check.py --staged           added lines of the staged change (pre-commit)
    python tools/privacy-check.py --message FILE     a commit message (commit-msg)
    python tools/privacy-check.py --tree             every tracked text file
    python tools/privacy-check.py --log A..B         commit messages and added lines in a range

A line that must keep a public address (a well-known resolver, a boundary case in a test)
carries the marker `privacy-check: allow` (in Markdown, an HTML comment). Exit status 1 when anything is found.
"""

import ipaddress
import re
import subprocess
import sys

ALLOW_MARK = "privacy-check: allow"

# Public addresses that identify no one: well-known DNS resolvers, example.com, and the
# conventional made-up 1.2.3.4.
KNOWN_PUBLIC = {"8.8.8.8", "8.8.4.4", "1.1.1.1", "1.0.0.1", "9.9.9.9", "149.112.112.112", "93.184.216.34", "1.2.3.4"}
# The same for IPv6: Google's, Cloudflare's and Quad9's resolver blocks.
KNOWN_PUBLIC6 = [ipaddress.IPv6Network(n) for n in ("2001:4860::/32", "2606:4700::/32", "2620:fe::/48")]
GLOBAL_UNICAST6 = ipaddress.IPv6Network("2000::/3")
# A dotted quad right after these words is a version number, not an address.
VERSION_WORDS = ("kernel ", "version ", "release ")

# Third-party code and generated files are not ours to police.
SKIP_PREFIXES = ("vendor/", "target/", "reference/")
SKIP_FILES = {"Cargo.lock", "tools/privacy-check.py"}

IPV4 = re.compile(r"(?<![\w.])(\d{1,3}(?:\.\d{1,3}){3})(?!\.?\d)(?![\w])")
IPV6 = re.compile(r"(?<![\w:.])([0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7})(?![\w:])(?!\.\w)")
# C:\Users\name, /c/Users/name, /Users/name, /home/name
HOME = re.compile(r"(?i)(?:\b[a-z]:[\\/]{1,2}|/[a-z]/|(?<![\w.])/)(?:users|home)[\\/]{1,2}([^\\/\s\"'`<>|:*?)\]]+)")
PLACEHOLDER_USERS = {
    "user", "username", "you", "me", "name", "runner", "public", "default", "all users",
    "$user", "%username%", "$env:username", "${user}", "{user}", "...", "\u2026", "x", "xxx",
}
PRIVATE_KEY = re.compile(r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----")
# Private host addresses that identify a home network, flagged in documentation only.
PRIVATE4 = [ipaddress.IPv4Network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "169.254.0.0/16")]
LINK_LOCAL6 = ipaddress.IPv6Network("fe80::/10")
# A link-local IPv6 host: fe80:: and an interface part, with an optional zone (%eth0).
IPV6_LL = re.compile(r"(?<![\w:.])([fF][eE][89aAbB][0-9A-Fa-f]::?[0-9A-Fa-f:]*[0-9A-Fa-f])(?:%[\w.-]+)?(?![\w:])")
DOC_SUFFIXES = (".md", ".markdown")
DOC_PREFIXES = ("docs/",)


def is_doc(path):
    path = path.replace("\\", "/")
    return path.lower().endswith(DOC_SUFFIXES) or path.startswith(DOC_PREFIXES)


def range_form(line, end):
    """Whether the address ending at `end` is written as a range (`/8`, `/24`, ...)."""
    return re.match(r"/\d", line[end:end + 2]) is not None


def private_findings(line):
    """Concrete private, carrier-grade NAT and link-local host addresses (documentation only)."""
    if ALLOW_MARK in line:
        return []
    out = []
    for m in IPV4.finditer(line):
        s = m.group(1)
        try:
            ip = ipaddress.IPv4Address(s)
        except ValueError:
            continue
        if line[: m.start(1)].lower().endswith(VERSION_WORDS) or range_form(line, m.end(1)) or s.endswith(".0"):
            continue
        if any(ip in n for n in PRIVATE4):
            out.append(("private host address", m.start(1), s))
    for m in IPV6_LL.finditer(line):
        s = m.group(1)
        try:
            ip = ipaddress.IPv6Address(s)
        except ValueError:
            continue
        if ip in LINK_LOCAL6 and not range_form(line, m.end(0)):
            out.append(("link-local host address", m.start(1), s))
    return out


def line_findings(line, path=None, private=False):
    if ALLOW_MARK in line:
        return []
    # private host addresses: in documentation, and in commit messages (`private`)
    out = private_findings(line) if private or (path is not None and is_doc(path)) else []
    for m in IPV4.finditer(line):
        s = m.group(1)
        try:
            ip = ipaddress.IPv4Address(s)
        except ValueError:
            continue
        if line[: m.start(1)].lower().endswith(VERSION_WORDS):
            continue
        if ip.is_global and not ip.is_multicast and s not in KNOWN_PUBLIC:
            out.append(("public IPv4 address", m.start(1), s))
    for m in IPV6.finditer(line):
        s = m.group(1)
        # a real address or prefix names at least three groups ("2000::" alone is the class)
        if sum(1 for g in s.split(":") if g) < 3:
            continue
        try:
            ip = ipaddress.IPv6Address(s)
        except ValueError:
            continue
        if ip in GLOBAL_UNICAST6 and ip.is_global and not any(ip in n for n in KNOWN_PUBLIC6):
            out.append(("public IPv6 address", m.start(1), s))
    for m in HOME.finditer(line):
        name = m.group(1).strip().lower()
        if name in PLACEHOLDER_USERS or name.startswith(("<", "$", "%", "{")):
            continue
        out.append(("path naming a user", m.start(1), m.group(0)))
    for m in PRIVATE_KEY.finditer(line):
        out.append(("private key block", m.start(), m.group(0)))
    return out


def skipped(path):
    path = path.replace("\\", "/")
    return path in SKIP_FILES or path.startswith(SKIP_PREFIXES)


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, check=True).stdout


def text_of(data):
    if b"\0" in data:
        return None
    return data.decode("utf-8", errors="replace")


def scan_added_lines(diff):
    """Yields (path, line number, text) for each added line of a unified diff with -U0."""
    path, n = None, 0
    for raw in diff.splitlines():
        if raw.startswith("+++ "):
            p = raw[4:]
            path = p[2:] if p.startswith("b/") else None
        elif raw.startswith("@@"):
            m = re.search(r"\+(\d+)", raw)
            n = int(m.group(1)) if m else 0
        elif raw.startswith("+") and path is not None:
            yield path, n, raw[1:]
            n += 1


def report(where, findings, show):
    for kind, col, value in findings:
        print(f"{where}:{col + 1}: {kind}" + (f": {value}" if show else " (value hidden)"))
    return len(findings)


def check_diff(diff_bytes, show, label=""):
    count = 0
    diff = text_of(diff_bytes) or ""
    for path, n, text in scan_added_lines(diff):
        if not skipped(path):
            count += report(f"{label}{path}:{n}", line_findings(text, path), show)
    return count


def check_message(text, where, show):
    count = 0
    for i, line in enumerate(text.splitlines(), 1):
        if not line.startswith("#"):
            count += report(f"{where}:{i}", line_findings(line, private=True), show)
    return count


def main(argv):
    show = "--show" in argv
    args = [a for a in argv if a != "--show"]
    count = 0
    if args[:1] == ["--staged"]:
        count = check_diff(git("diff", "--cached", "-U0", "--no-color", "--no-ext-diff", "--diff-filter=ACMR"), show)
    elif args[:1] == ["--message"] and len(args) == 2:
        with open(args[1], encoding="utf-8", errors="replace") as f:
            count = check_message(f.read(), "commit message", show)
    elif args[:1] == ["--tree"]:
        for path in git("ls-files", "-z").decode("utf-8").split("\0"):
            if not path or skipped(path):
                continue
            try:
                with open(path, "rb") as f:
                    text = text_of(f.read())
            except OSError:
                continue
            if text is None:
                continue
            for i, line in enumerate(text.splitlines(), 1):
                count += report(f"{path}:{i}", line_findings(line, path), show)
    elif args[:1] == ["--log"] and len(args) == 2:
        for sha in git("rev-list", args[1]).decode().split():
            msg = git("log", "-1", "--format=%B", sha).decode("utf-8", errors="replace")
            count += check_message(msg, f"commit {sha[:7]} message", show)
            count += check_diff(git("show", "-U0", "--no-color", "--no-ext-diff", "--format=", sha), show, f"commit {sha[:7]} ")
    else:
        print(__doc__)
        return 2
    if count:
        print(f"\nprivacy-check: {count} finding(s). Replace addresses (public, and in documentation and commit messages also private, "
              "carrier-grade NAT and link-local hosts) with x.x.x.x or a documentation range "
              "(192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24, 2001:db8::/32), user names with <user>. "
              f"A line that must keep a public address takes the marker '{ALLOW_MARK}'.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
