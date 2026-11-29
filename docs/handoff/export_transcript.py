"""Export a Claude Code session log (.jsonl) to a readable Markdown transcript.

Keeps what the user and the assistant wrote. Drops tool calls, tool output,
internal reasoning and system reminders.

Usage: python -I export_transcript.py <session.jsonl> <out.md> "<title>"
"""

import json
import re
import sys

REMINDER = re.compile(r"<system-reminder>.*?</system-reminder>", re.S)
NOISE = re.compile(r"<(local-command-[a-z]+|command-[a-z]+)>.*?</\1>", re.S)


def text_of(content):
    if isinstance(content, str):
        return content
    parts = []
    for block in content or []:
        if isinstance(block, dict) and block.get("type") == "text":
            parts.append(block.get("text", ""))
    return "\n".join(parts)


def main():
    src, out, title = sys.argv[1], sys.argv[2], sys.argv[3]
    lines = [f"# {title}", "",
             "Readable export: what the user and the assistant wrote. Tool calls, tool output, "
             "internal reasoning and system reminders are omitted. Decisions made through "
             "multiple-choice prompts appear only as their recorded results in the documents.", ""]
    with open(src, encoding="utf-8") as f:
        for raw in f:
            try:
                rec = json.loads(raw)
            except json.JSONDecodeError:
                continue
            kind = rec.get("type")
            if kind not in ("user", "assistant") or rec.get("isMeta"):
                continue
            msg = rec.get("message") or {}
            content = msg.get("content")
            if kind == "user" and isinstance(content, list) and any(
                    isinstance(b, dict) and b.get("type") == "tool_result" for b in content):
                continue
            text = NOISE.sub("", REMINDER.sub("", text_of(content))).strip()
            if not text:
                continue
            who = "User" if kind == "user" else "Assistant"
            if rec.get("isCompactSummary"):
                who = "Context summary (automatic)"
            stamp = (rec.get("timestamp") or "")[:16].replace("T", " ")
            lines += ["---", "", f"## {who} · {stamp}", "", text, ""]
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


if __name__ == "__main__":
    main()
