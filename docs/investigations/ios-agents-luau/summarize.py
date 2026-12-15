"""Recompute the December 2026 Agents measurements with the Python standard library."""

import csv
from itertools import product
from pathlib import Path
from random import Random
from statistics import median, quantiles

DATA = Path(__file__).with_name("data")
SIZES = ("80", "400")
MODES = ("cached", "compiled")
OPERATIONS = ("New list", "No change", "One row changed")


def load(name, count):
    with (DATA / f"{name}.csv").open(newline="") as file:
        records = list(csv.DictReader(file))
    assert len(records) == count, name
    return records


def table(title, *headers):
    print(f"\n## {title}\n")
    row(*headers)
    row(*["---"] * len(headers))


def row(*values):
    print("| " + " | ".join(f"{v:.3f}" if isinstance(v, float) else str(v) for v in values) + " |")


def mid(records, field):
    return median(float(r[field]) for r in records)


def prototypes():
    runs = load("prototype-scroll", 9)
    table("Prototype", "Stage", "Runs", "First ms", "Luau rows per run", "Hitches")
    for stage in dict.fromkeys(r["trial"].rsplit("-", 1)[0] for r in runs):
        group = [r for r in runs if r["trial"].startswith(stage)]
        row(stage, len(group), mid(group, "firstPopulationMs"), mid(group, "luauRows"),
            sum(int(r["hitches"]) for r in group))

    probes = load("probe", 15)
    table("Layout probe", "Process", "First ms", "Hit 1", "Hit 2", "Schema change", "Hit 3")
    for process in "123":
        group = [r for r in probes if r["process"] == process]
        assert [r["cache_hit"] for r in group] == ["false", "true", "true", "false", "true"]
        row(process, *(float(r["elapsed_ms"]) for r in group))

    runs = load("preload", 22)
    table("Fresh processes", "Engine", "Runs", "Preload start ms", "Setup ms", "Model ms", "Total ms")
    for engine in ("UIKit", "Luau uncached", "Luau on demand", "Luau preloaded"):
        group = [r for r in runs if r["Engine"] == engine]
        assert len(group) == (1 if engine == "Luau uncached" else 7)
        assert all((r["Preload ready"] == "true") == (engine == "Luau preloaded") for r in group)
        row(engine, len(group), *(mid(group, field) for field in list(runs[0])[-4:]))


def handoffs():
    discovery = load("upstream-handoff", 40)
    runs = load("reuse-handoff", 80)
    table("Native rows first", "Agents", "Plan", "Pass", "First ms", "Wait ms", "Extra ms",
          "Combined ms", "Combined CPU ms", "Saved")
    for size, mode in product(SIZES, MODES):
        for stage in ("forced", "before", "after"):
            source = discovery if stage == "forced" else runs
            group = [r for r in source if r["agents"] == size and r["mode"] == mode
                     and r.get("stage", "forced") == stage]
            assert sorted(int(r["trial"]) for r in group) == list(range(1, 11))
            wait, extra = "await_plan_ms", "second"
            if stage != "forced":
                wait, extra = "remaining_wait_ms", "extra"
                for r in group:
                    refresh = stage == "before"
                    assert r["notified"] == str(refresh).lower()
                    assert int(r["rebound_rows"]) == (int(size) if refresh else 0)
                    assert (float(r["extra_elapsed_ms"]) > 0) == refresh
            elapsed, cpu = [
                median(float(r[f"initial_{k}_ms"]) + float(r[f"{extra}_{k}_ms"]) for r in group)
                for k in ("elapsed", "cpu")
            ]
            if stage == "before":
                baseline = elapsed
            saved = f"{100 * (1 - elapsed / baseline):.1f}%" if stage == "after" else ""
            row(size, mode, stage, mid(group, "initial_elapsed_ms"), mid(group, wait),
                mid(group, f"{extra}_elapsed_ms"), elapsed, cpu, saved)


def models(session):
    runs = load(f"{session}-models", 552)
    rand = Random(400)
    table(f"Ready template, {session}", "Agents", "Operation", "Clock", "UIKit ms", "Luau ms",
          "Paired Δ ms", "95% interval ms", "UIKit p90", "Luau p90")
    for size, operation in product(SIZES, OPERATIONS):
        items = [r for r in runs if r["agents"] == size and r["operation"] == operation]
        for clock in ("thread", "elapsed"):
            series = []
            for engine in ("UIKit", "Luau"):
                ordered = sorted((int(r["pair"]), float(r[f"{clock}_ms"]))
                                 for r in items if r["engine"] == engine)
                assert [i for i, _ in ordered] == list(range(1, 47))
                series.append([t for _, t in ordered])
            ui, luau = series
            diffs = [b - a for a, b in zip(ui, luau)]
            boot = sorted(median(rand.choices(diffs, k=len(diffs))) for _ in range(3000))
            row(size, operation, clock, median(ui), median(luau), median(diffs),
                f"{boot[75]:.3f} to {boot[-76]:.3f}",
                quantiles(ui, n=10)[8], quantiles(luau, n=10)[8])


def scrolling():
    table("Scrolling with updates", "Session", "Engine", "First ms", "Frames", "FPS", "Hitches",
          "Hitch ms/s", "Worst ms")
    for session in ("upstream", "reuse"):
        runs = load(f"{session}-scroll", 10)
        assert [r["engine"] for r in runs] == ["swift", "luau", "luau", "swift", "swift",
                                              "luau", "swift", "luau", "luau", "swift"]
        for engine in ("swift", "luau"):
            group = [r for r in runs if r["engine"] == engine and "warmup" not in r["trial"]]
            assert len(group) == 4
            for r in group:
                assert r["agents"] == "80" and r["fallbacks"] == "0" and r["maxFramesPerSecond"] == "60"
                if engine == "luau":
                    assert r["layoutCacheHit"] == "True" and r["firstPopulationUsedLuau"] == "False"
                    assert int(r["luauRows"]) > 0
            frames = sum(int(r["frames"]) for r in group)
            row(session, engine, mid(group, "firstPopulationMs"), frames,
                frames / sum(float(r["seconds"]) for r in group), sum(int(r["hitches"]) for r in group),
                mid(group, "hitchMsPerS"), max(float(r["worstFrameMs"]) for r in group))
    table("Static fleet", "Trial", "First ms", "Bindings", "Hitches")
    for r in load("static", 2):
        assert r["layoutReady"] == "True" and r["layoutRevision"] == "0" and r["fallbacks"] == "0"
        row(r["trial"], float(r["firstPopulationMs"]), r["luauRows"], r["hitches"])


if __name__ == "__main__":
    print("# Agents benchmark tables\n")
    print("Times are medians unless indicated. See [the method](README.md) for scope and exclusions.")
    prototypes()
    handoffs()
    models("upstream")
    models("reuse")
    scrolling()
