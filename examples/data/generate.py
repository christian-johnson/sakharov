"""Synthetic CSVs that poke at the table view's search and plots.

    python3 examples/data/generate.py      # writes next to this file

Deterministic (fixed seed).  Needs numpy.
"""
import csv
import math
import os
from datetime import datetime, timedelta, timezone

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(7)


def write(name, header, rows):
    path = os.path.join(HERE, name)
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(header)
        w.writerows(rows)
    print(f"{name}: {os.path.getsize(path) / 1e6:.1f} MB")


def sensors():
    """Two weeks of 1-minute readings from 3 sensors: daily cycle, drift,
    dropouts (empty cells) and the odd spike.  `:line ts temp_c`."""
    start = datetime(2026, 3, 1, tzinfo=timezone.utc)
    rows = []
    for i in range(14 * 24 * 60):
        t = start + timedelta(minutes=i)
        hour = t.hour + t.minute / 60
        for s, (base, amp) in enumerate([(18, 4), (21, 2.5), (12, 7)]):
            temp = base + amp * math.sin((hour - 9) / 24 * 2 * math.pi) + 0.0002 * i + rng.normal(0, 0.4)
            if rng.random() < 0.0005:
                temp += rng.choice([-1, 1]) * rng.uniform(15, 30)
            hum = 55 - 1.8 * (temp - base) + rng.normal(0, 2)
            dropout = rng.random() < 0.01
            rows.append([
                t.strftime("%Y-%m-%dT%H:%M:%SZ"), f"sensor-{s + 1}",
                "" if dropout else f"{temp:.2f}", "" if dropout else f"{hum:.1f}",
                f"{3.3 - 0.00002 * i - s * 0.05:.3f}",
            ])
    write("sensors.csv", ["ts", "sensor", "temp_c", "humidity", "battery_v"], rows)


def training():
    """A training run: noisy falling loss, a warmup + cosine lr schedule,
    eval every 100 steps.  `:line step loss`, `:scatter lr loss`."""
    rows = []
    steps = 20_000
    for step in range(steps):
        lr = 3e-4 * min(1, step / 500) * 0.5 * (1 + math.cos(math.pi * step / steps))
        loss = 0.9 + 3.5 * math.exp(-step / 2500) + 0.25 * math.exp(-step / 300) + rng.normal(0, 0.06)
        if 9_000 <= step < 9_150:  # a loss spike
            loss += 1.2 * math.exp(-(step - 9_000) / 40)
        val = f"{loss + 0.08 + rng.normal(0, 0.02):.4f}" if step % 100 == 0 else ""
        rows.append([step, f"{loss:.4f}", val, f"{lr:.3e}", int(rng.integers(30_000, 34_000))])
    write("training_log.csv", ["step", "loss", "val_loss", "lr", "tokens_per_sec"], rows)


def clusters():
    """Blobs, a ring and a line of outliers: things a scatter should show.
    `:scatter x y`, `p` on label for value counts."""
    rows = []
    for label, (cx, cy, sd, n) in {"alpha": (-4, 2, 0.8, 1500), "beta": (3, 3, 1.4, 2500), "gamma": (0, -4, 0.5, 800)}.items():
        for x, y in zip(rng.normal(cx, sd, n), rng.normal(cy, sd, n)):
            rows.append([f"{x:.4f}", f"{y:.4f}", label])
    for th in rng.uniform(0, 2 * math.pi, 2000):
        r = 7 + rng.normal(0, 0.2)
        rows.append([f"{r * math.cos(th):.4f}", f"{r * math.sin(th):.4f}", "ring"])
    for x in np.linspace(-9, 9, 60):
        rows.append([f"{x:.4f}", f"{0.4 * x + 8:.4f}", "outlier"])
    order = rng.permutation(len(rows))
    write("clusters.csv", ["x", "y", "label"], [rows[i] for i in order])


def events():
    """1.2M web requests (~80 MB): past the 500k-row plot sample, heavy-tailed
    latency (try `s` for log scale), Zipf-ish countries, discrete status codes."""
    n = 1_200_000
    start = datetime(2026, 11, 1).timestamp()
    ts = np.sort(start + rng.uniform(0, 30 * 86400, n))
    countries = np.array(["US", "DE", "IN", "BR", "GB", "FR", "JP", "NG", "CA", "MX", "ID", "KR", "NO", "Ísland", "Côte d'Ivoire"])
    p = 1 / np.arange(1, len(countries) + 1) ** 1.1
    country = rng.choice(countries, n, p=p / p.sum())
    latency = rng.lognormal(4.2, 0.9, n)
    status = rng.choice([200, 201, 204, 301, 304, 400, 401, 403, 404, 429, 500, 502, 503], n,
                        p=[.80, .02, .02, .01, .05, .02, .01, .005, .04, .01, .008, .004, .003])
    nbytes = (rng.pareto(1.5, n) * 2000).astype(int)
    paths = np.array(["/", "/login", "/api/v1/items", "/api/v1/items/{id}", "/search?q=", "/static/app.js", "/health"])
    path = rng.choice(paths, n, p=[.15, .05, .3, .25, .1, .1, .05])
    user = rng.integers(1, 80_000, n)
    path_f = os.path.join(HERE, "web_events.csv")
    with open(path_f, "w", encoding="utf-8") as f:
        f.write("ts,user_id,country,path,status,latency_ms,bytes\n")
        for i in range(n):
            t = datetime.fromtimestamp(ts[i]).strftime("%Y-%m-%d %H:%M:%S")
            c = country[i]
            c = f'"{c}"' if "'" in c else c
            f.write(f"{t},{user[i]},{c},{path[i]},{status[i]},{latency[i]:.1f},{nbytes[i]}\n")
    print(f"web_events.csv: {os.path.getsize(path_f) / 1e6:.1f} MB")


def messy():
    """Everything a real export gets wrong: duplicate headers, quoted commas
    and newlines, unicode/emoji/CJK, numbers as text with separators, mixed
    date formats, NaN/NULL/blank, a very long cell."""
    names = ["Zoë", "José", "李雷", "Ã˜ystein", "O'Brien, Pat", "Ana\nMaria", "🦀 Ferris", "  padded  ", "Ωmega", "Søren"]
    date_forms = ["%Y-%m-%d", "%Y/%m/%d", "%d.%m.%Y", "%Y-%m-%dT%H:%M:%S+02:00", "%b %d %Y"]
    rows = []
    for i in range(3000):
        d = datetime(2020, 1, 1) + timedelta(days=int(rng.integers(0, 2000)))
        amount = rng.lognormal(6, 1.2)
        amount_s = rng.choice([f"{amount:.2f}", f"{amount:,.2f}", "NaN", "", "NULL", f"${amount:.0f}"], p=[.6, .2, .05, .05, .05, .05])
        rows.append([
            i, names[i % len(names)], d.strftime(date_forms[0] if rng.random() < 0.85 else rng.choice(date_forms)),
            amount_s, int(rng.integers(1, 6)), rng.choice(["yes", "no", "Yes", "TRUE", "0", ""]),
            "lorem ipsum " * 60 if i == 1234 else rng.choice(["ok", "needs review", "see \"notes\"", "a,b,c", "tab\there"]),
            f"{rng.normal(50, 15):.1f}",
        ])
    write("messy.csv", ["id", "name", "date", "amount", "rating", "active", "notes", "rating"], rows)


if __name__ == "__main__":
    sensors()
    training()
    clusters()
    messy()
    events()
