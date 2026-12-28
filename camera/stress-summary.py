"""Summarize the counters written by stress-ai.ps1. Never reads camera frames."""
import csv
from pathlib import Path
import re
from statistics import mean
import sys


def summarize(folder, name, pids):
    samples = {}
    with (folder / f"{name}-mon.csv").open() as f:
        for r in csv.DictReader(f):
            samples.setdefault(int(r["tick"]), {})[int(r["pid"])] = r
    rows = [row for row in samples.values() if all(i in row for i in pids)]
    if len(rows) < 2:
        raise ValueError(f"{name}: missing counters")
    cpu, mem = [], []
    for a, b in zip(rows, rows[1:]):
        total = float(b[pids[0]]["sys"]) - float(a[pids[0]]["sys"])
        cpu.append(100 * sum(float(b[i]["cpu"]) - float(a[i]["cpu"]) for i in pids) / total)
        mem.append(sum(float(b[i]["mem"]) for i in pids))
    active = sum(int(row[pids[0]]["ai"]) for row in rows)
    print(f"{name}: CPU {mean(cpu):.2f}% peak {max(cpu):.2f}%, "
          f"private working set {mean(mem):.1f} MiB, AI {active}/{len(rows)}")
    for i in range(1, int(name[-1]) + 1):
        with (folder / f"{name}-{i}.csv").open() as f:
            header, *frames, end = list(csv.reader(f))
        if end != ["hr", "00000000"] or header[:3] != ["ready", "1080", "30"]:
            raise ValueError(f"{name}-{i}: capture failed")
        intervals = sorted(float(r[2]) for r in frames)
        repeats = sum(int(r[3]) for r in frames)
        fps = len(frames) * 1000 / float(frames[-1][1])
        print(f"  {i}: {fps:.2f} fps, {repeats} repeated, "
              f"{sum(g > 50 for g in intervals)} gaps >50ms, "
              f"p99 {intervals[int(len(frames)*.99)]:.1f} ms, max {intervals[-1]:.1f} ms")


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    log = (folder / "run.log").read_text()
    for name, pids in re.findall(r"(\w+) ids ([0-9 ]+)", log):
        if "done " + name in log:
            summarize(folder, name, list(map(int, pids.split())))
