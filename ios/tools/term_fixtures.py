#!/usr/bin/env python3
"""Writes the recorded terminal output the phone's Labs renderer replays
(docs/ios-terminal-ghostty-spike.md, step 3) and its emulator tests read.

The recordings are asciicast v2 files (what `asciinema rec` writes): a JSON
header line, then one `[seconds, "o", text]` line per chunk of output. They
are synthetic on purpose, so no real session's private output is committed:

- agent.cast: a coding agent's TUI, drawn as Claude Code draws it: a
  welcome box, a spinner redrawn in place inside synchronized output
  (mode 2026), styled markdown, a colored diff, CJK, emoji, and the prompt
  box at the bottom.
- top.cast: a process monitor in the alternate screen, as htop draws one:
  colored meters, a reverse-video header, full-width background rows, and
  numbers that change twice a second.

A real recording works the same: `asciinema rec -c htop top.cast`.

Run: python3 ios/tools/term_fixtures.py [OUTPUT_DIR]
"""

import json
import random
import re
import sys
from pathlib import Path

DEFAULT_OUT = Path(__file__).resolve().parents[1] / "SheprdRemoteCore/Tests/SheprdTerminalTests/Fixtures/term"

ESC = "\x1b"
CSI = ESC + "["
SYNC_ON = CSI + "?2026h"
SYNC_OFF = CSI + "?2026l"
RESET = CSI + "0m"


def rgb(r, g, b):
    return f"{CSI}38;2;{r};{g};{b}m"


def bg_rgb(r, g, b):
    return f"{CSI}48;2;{r};{g};{b}m"


def visible(text):
    """The columns `text` covers without its escapes (all narrow here)."""
    return len(re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text))


def boxed(color, inner, content):
    return color + "│" + RESET + content + " " * (inner - visible(content)) + color + "│" + RESET


def at(row, col):
    return f"{CSI}{row};{col}H"


class Cast:
    def __init__(self, width, height, title):
        self.header = {"version": 2, "width": width, "height": height, "title": title,
                       "env": {"TERM": "xterm-256color"}}
        self.time = 0.0
        self.events = []

    def out(self, text, after=0.0):
        self.time += after
        self.events.append([round(self.time, 3), "o", text])

    def write(self, path):
        lines = [json.dumps(self.header, ensure_ascii=False)]
        lines += [json.dumps(event, ensure_ascii=False) for event in self.events]
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")


ORANGE = rgb(215, 119, 87)
GREY = rgb(136, 136, 136)
DIM = CSI + "2m"
BOLD = CSI + "1m"
ITALIC = CSI + "3m"


def agent(width=60, height=30):
    cast = Cast(width, height, "agent TUI")
    inner = width - 2
    box = [
        ORANGE + "╭" + "─" * inner + "╮" + RESET,
        boxed(ORANGE, inner, f" {ORANGE}✻{RESET} Welcome to the {BOLD}agent{RESET} demo"),
        boxed(ORANGE, inner, ""),
        boxed(ORANGE, inner, f"   {GREY}/help for help, /status for setup{RESET}"),
        ORANGE + "╰" + "─" * inner + "╯" + RESET,
    ]
    cast.out(CSI + "2J" + CSI + "H" + "\r\n".join(box) + "\r\n\r\n")
    cast.out(f"{GREY}>{RESET} fix the flaky resize test and explain why\r\n\r\n", 0.6)

    spinner = "·✢✳✶✻✽"
    words = ["Thinking", "Pondering", "Reading", "Untangling"]
    for step in range(24):
        frame = spinner[step % len(spinner)]
        word = words[(step // 6) % len(words)]
        line = f"\r{CSI}2K{ORANGE}{frame}{RESET} {word}… {GREY}({step // 4}s · esc to interrupt){RESET}"
        cast.out(SYNC_ON + line + SYNC_OFF, 0.12)
    cast.out("\r" + CSI + "2K", 0.05)

    body = [
        f"{rgb(255, 255, 255)}⏺{RESET} I found the cause: the test reads the size {ITALIC}before{RESET} the",
        "  resize settles, so it races the debounce.",
        "",
        f"  {BOLD}Why it flakes{RESET}",
        f"  • the view resizes after {BOLD}250 ms{RESET}, the test waits 200 ms",
        f"  • wide text: 日本語 テスト, 한국어, 中文",
        f"  • emoji take two cells too: 🚀 ✅ 🧪 👍🏽",
        "",
        f"{rgb(255, 255, 255)}⏺{RESET} {BOLD}Update{RESET}(tests/resize.rs)",
        f"  ⎿  Updated {BOLD}tests/resize.rs{RESET} with 2 additions and 1 removal",
    ]
    diff = [
        (" 41", " ", "    let view = open_view();", None),
        (" 42", "-", "    sleep(Duration::from_millis(200));", (90, 30, 30)),
        (" 42", "+", "    view.wait_until_settled();", (25, 70, 35)),
        (" 43", "+", "    assert_eq!(view.size(), (80, 24));", (25, 70, 35)),
        (" 44", " ", "}", None),
    ]
    for line in body:
        cast.out(line + "\r\n", 0.05)
    for number, sign, code, shade in diff:
        text = f"     {GREY}{number}{RESET} "
        if shade:
            text += bg_rgb(*shade) + f"{sign} {code}".ljust(width - 10) + RESET
        else:
            text += f"  {code}"
        cast.out(text + "\r\n", 0.04)
    todos = [("☒", "Find the race", True), ("☒", "Wait for the settled size", True), ("☐", "Run the suite", False)]
    cast.out("\r\n", 0.05)
    for mark, label, done in todos:
        style = f"{CSI}9m{GREY}" if done else ""
        cast.out(f"  {mark} {style}{label}{RESET}\r\n", 0.05)

    # The prompt box at the bottom, with a cursor inside it.
    bottom = [
        GREY + "╭" + "─" * inner + "╮" + RESET,
        boxed(GREY, inner, " > "),
        GREY + "╰" + "─" * inner + "╯" + RESET,
        f"  {GREY}? for shortcuts{RESET}" + " " * 20 + f"{rgb(120, 200, 120)}● ready{RESET}",
    ]
    cast.out(SYNC_ON + "\r\n" + "\r\n".join(bottom) + CSI + "2A" + "\r" + CSI + "4C" + SYNC_OFF, 0.1)
    for char in "thanks":
        cast.out(char, 0.09)
    return cast


def top(width=60, height=24, frames=8):
    cast = Cast(width, height, "process monitor")
    rng = random.Random(7)
    names = ["kernel_task", "WindowServer", "agentd", "builder", "indexer", "renderd", "syncd", "fontd",
             "netd", "logd", "launchd", "shell", "editor", "compiler", "linker", "watcher"]
    cast.out(CSI + "?1049h" + CSI + "?25l" + CSI + "2J")
    for frame in range(frames):
        out = [SYNC_ON]
        for cpu in range(4):
            load = rng.randint(5, 95)
            bars = int(load / 100 * 20)
            green = "|" * min(bars, 12)
            red = "|" * max(0, bars - 12)
            out.append(at(cpu + 1, 1) + f"  {cpu}{BOLD}[{RESET}{rgb(80, 200, 80)}{green}{rgb(220, 70, 70)}{red}{RESET}"
                       + " " * (20 - bars) + f"{load:>3}.{rng.randint(0, 9)}%{BOLD}]{RESET}" + CSI + "K")
        mem = rng.randint(30, 70)
        out.append(at(6, 1) + f"  Mem{BOLD}[{RESET}{rgb(80, 140, 230)}{'|' * (mem // 5)}{RESET}"
                   + " " * (20 - mem // 5) + f"{mem / 10:4.1f}G/16G{BOLD}]{RESET}" + CSI + "K")
        out.append(at(7, 1) + f"  Tasks: {BOLD}{rng.randint(300, 420)}{RESET}, load average: "
                   + f"{BOLD}{rng.random() * 4:.2f}{RESET} {rng.random() * 4:.2f} {rng.random() * 4:.2f}" + CSI + "K")
        header = "  PID USER      CPU%  MEM%   TIME+  Command"
        out.append(at(9, 1) + CSI + "30;42m" + header.ljust(width) + RESET)
        for index in range(height - 11):
            name = names[(index + frame) % len(names)]
            cpu = rng.random() * 40
            line = f"{1000 + index * 37:>5} demo     {cpu:5.1f} {rng.random() * 9:5.1f} {rng.randint(0, 59):3d}:{rng.randint(0, 59):02d}  {name}"
            if index == 2:
                out.append(at(10 + index, 1) + bg_rgb(40, 70, 120) + line.ljust(width) + RESET)
            else:
                color = rgb(220, 70, 70) if cpu > 30 else ""
                out.append(at(10 + index, 1) + color + line + RESET + CSI + "K")
        keys = ["F1Help", "F2Setup", "F3Search", "F9Kill", "F10Quit"]
        out.append(at(height, 1) + "".join(f"{key[:2]}{CSI}30;46m{key[2:]:<6}{RESET}" for key in keys) + CSI + "K")
        out.append(SYNC_OFF)
        cast.out("".join(out), 0.0 if frame == 0 else 0.5)
    cast.out(CSI + "?25h" + CSI + "?1049l", 0.5)
    return cast


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_OUT
    out.mkdir(parents=True, exist_ok=True)
    agent().write(out / "agent.cast")
    top().write(out / "top.cast")
    print(f"Wrote {out}/agent.cast and top.cast")


if __name__ == "__main__":
    main()
