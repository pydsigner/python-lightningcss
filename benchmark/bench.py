#!/usr/bin/env python3
"""Benchmark python-lightningcss stylesheet processing with and without visitors."""

from __future__ import annotations

import argparse
import json
import platform
import statistics
import sys
import time
from pathlib import Path

import lightningcss as lcss


def make_css(n_rules: int) -> str:
    rules = []
    for i in range(n_rules):
        rules.append(
            f".c{i} {{ width: {i + 1}px; height: {i + 2}px; color: red; "
            f"margin: 1px 2px; background: url(img{i}.png); }}"
        )
    return "\n".join(rules)


def time_calls(fn, n=30, warmup=5):
    for _ in range(warmup):
        fn()
    samples = []
    for _ in range(n):
        t0 = time.perf_counter()
        fn()
        samples.append(time.perf_counter() - t0)
    samples.sort()
    return {
        "median_ms": statistics.median(samples) * 1000,
        "mean_ms": statistics.mean(samples) * 1000,
        "p90_ms": samples[int(0.9 * (len(samples) - 1))] * 1000,
        "min_ms": samples[0] * 1000,
    }


def visitors():
    length_noop = {"Length": lambda length: None}
    length_mutate = {
        "Length": lambda length: {"unit": length["unit"], "value": length["value"] * 2}
    }
    return {
        "length_noop": length_noop,
        "length_mutate": length_mutate,
        "rule_observe": {"Rule": lambda rule: None},
        "property_observe": {"Property": lambda prop: None},
        "combined": {
            "Length": lambda length: {
                "unit": length["unit"],
                "value": length["value"] * 2,
            },
            "Color": lambda color: color,
            "Url": lambda url: url,
            "Rule": lambda rule: None,
            "Property": lambda prop: None,
        },
        "color_identity": {"Color": lambda color: color},
        "url_identity": {"Url": lambda url: url},
        "selector_identity": {"Selector": lambda selector: selector},
        "rule_identity": {"Rule": lambda rule: rule},
        "property_identity": {"Property": lambda prop: prop},
        "stylesheet_observe": {"StyleSheet": lambda stylesheet: None},
    }


def run_case(name, css, visitor, repeats, warmup):
    kwargs = {"minify": True}
    if visitor is not None:
        kwargs["visitor"] = visitor
    stats = time_calls(
        lambda: lcss.process_stylesheet(css, **kwargs),
        n=repeats,
        warmup=warmup,
    )
    return {"name": name, **stats}


def callback_counts(css):
    counts = {"length": 0, "color": 0, "url": 0, "rule": 0, "property": 0}

    def bump(key):
        def inner(_value):
            counts[key] += 1
            return None

        return inner

    lcss.process_stylesheet(
        css,
        visitor={
            "Length": bump("length"),
            "Color": bump("color"),
            "Url": bump("url"),
            "Rule": bump("rule"),
            "Property": bump("property"),
        },
    )
    return counts


def format_table(rows, bases):
    lines = [
        f"{'case':<32} {'median_ms':>10} {'mean_ms':>10} {'p90_ms':>10} {'vs_base':>8}"
    ]
    for row in rows:
        size_key = row["size"]
        ratio = row["median_ms"] / bases[size_key]
        row["vs_base"] = ratio
        lines.append(
            f"{row['name']:<32} {row['median_ms']:10.3f} {row['mean_ms']:10.3f} "
            f"{row['p90_ms']:10.3f} {ratio:8.2f}x"
        )
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeats", type=int, default=30)
    parser.add_argument("--warmup", type=int, default=5)
    parser.add_argument("--json", type=Path, help="Write machine-readable results")
    args = parser.parse_args()

    css_small = ".foo { width: 12px; color: red; }"
    css_med = make_css(500)
    css_large = make_css(5000)
    v = visitors()

    cases = [
        ("small no visitor", "small", css_small, None),
        ("small empty Visitor()", "small", css_small, lcss.Visitor()),
        ("small length noop", "small", css_small, v["length_noop"]),
        ("small length mutate", "small", css_small, v["length_mutate"]),
        ("500 rules no visitor", "500", css_med, None),
        ("500 rules empty Visitor()", "500", css_med, lcss.Visitor()),
        ("500 rules length noop", "500", css_med, v["length_noop"]),
        ("500 rules length mutate", "500", css_med, v["length_mutate"]),
        ("500 rules rule observe", "500", css_med, v["rule_observe"]),
        ("500 rules property observe", "500", css_med, v["property_observe"]),
        ("500 rules combined", "500", css_med, v["combined"]),
        ("5000 rules no visitor", "5000", css_large, None),
        ("5000 rules length mutate", "5000", css_large, v["length_mutate"]),
        ("5000 rules combined", "5000", css_large, v["combined"]),
    ]

    breakdown = [
        ("500 rules baseline", "500", css_med, None),
        ("500 rules length noop", "500", css_med, v["length_noop"]),
        ("500 rules length mutate", "500", css_med, v["length_mutate"]),
        ("500 rules color identity", "500", css_med, v["color_identity"]),
        ("500 rules url identity", "500", css_med, v["url_identity"]),
        ("500 rules selector identity", "500", css_med, v["selector_identity"]),
        ("500 rules rule identity return", "500", css_med, v["rule_identity"]),
        ("500 rules property identity return", "500", css_med, v["property_identity"]),
        ("500 rules stylesheet observe", "500", css_med, v["stylesheet_observe"]),
    ]

    rows = []
    bases = {}
    for name, size, css, visitor in cases:
        row = run_case(name, css, visitor, args.repeats, args.warmup)
        row["size"] = size
        if name.endswith("no visitor"):
            bases[size] = row["median_ms"]
        rows.append(row)

    breakdown_rows = []
    breakdown_base = None
    for name, size, css, visitor in breakdown:
        row = run_case(name, css, visitor, args.repeats, args.warmup)
        row["size"] = size
        if breakdown_base is None:
            breakdown_base = row["median_ms"]
        row["vs_base"] = row["median_ms"] / breakdown_base
        breakdown_rows.append(row)

    counts = callback_counts(css_med)
    env = {
        "python": sys.version.split()[0],
        "platform": platform.platform(),
        "processor": platform.processor(),
        "lightningcss_module": lcss.__file__,
        "css_bytes_500": len(css_med),
        "css_bytes_5000": len(css_large),
        "repeats": args.repeats,
        "warmup": args.warmup,
    }

    print("environment:")
    for key, value in env.items():
        print(f"  {key}: {value}")
    print()
    print(format_table(rows, bases))
    print()
    print("callback counts on 500-rule sheet:", counts)
    print()
    print("per-node breakdown:")
    print(
        f"{'case':<40} {'median_ms':>10} {'mean_ms':>10} {'p90_ms':>10} {'vs_base':>8}"
    )
    for row in breakdown_rows:
        print(
            f"{row['name']:<40} {row['median_ms']:10.3f} {row['mean_ms']:10.3f} "
            f"{row['p90_ms']:10.3f} {row['vs_base']:8.2f}x"
        )

    if args.json:
        payload = {
            "environment": env,
            "cases": rows,
            "callback_counts_500": counts,
            "breakdown": breakdown_rows,
        }
        args.json.write_text(json.dumps(payload, indent=2) + "\n")


if __name__ == "__main__":
    main()
