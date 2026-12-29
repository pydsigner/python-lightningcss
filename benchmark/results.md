# Benchmark results

Recorded 2026-12-28 on a 12th Gen Intel Core i7-1270P, Linux 6.18.68-1-MANJARO.
This run uses the class-based visitor AST. Visitor arguments stay lazy until a
callback reads, mutates, or keeps the node.

- Python: 3.15.0rc2, release `maturin develop --release` build of this branch
- Node: v26.15.0, `lightningcss` 1.33.0
- Timing: 5 warmup runs, 30 measured runs, minify enabled
- Stylesheet: 500 rules / 48,065 bytes, and 5,000 rules / 500,568 bytes

The Node package is newer than the Rust crate used by these bindings, so
absolute times are a same-machine reference. Compare visitor overhead against
each runtime's own no-visitor baseline.

Raw output is in [results-python.txt](results-python.txt),
[results-python.json](results-python.json), [results-node.txt](results-node.txt),
and [results-node.json](results-node.json).

## Python

| Case | Median | Mean | p90 | vs no visitor |
|---|---:|---:|---:|---:|
| small, no visitor | 0.003 ms | 0.003 ms | 0.003 ms | 1.00x |
| small, empty `Visitor()` | 0.027 ms | 0.027 ms | 0.028 ms | 8.70x |
| small, length observe | 0.007 ms | 0.007 ms | 0.007 ms | 2.30x |
| small, length mutate | 0.007 ms | 0.007 ms | 0.007 ms | 2.36x |
| 500 rules, no visitor | 1.858 ms | 1.869 ms | 1.923 ms | 1.00x |
| 500 rules, empty `Visitor()` | 1.841 ms | 1.846 ms | 1.905 ms | 0.99x |
| 500 rules, length observe | 2.802 ms | 2.831 ms | 2.933 ms | 1.51x |
| 500 rules, length mutate | 3.606 ms | 3.617 ms | 3.709 ms | 1.94x |
| 500 rules, property observe | 2.074 ms | 2.092 ms | 2.148 ms | 1.12x |
| 500 rules, rule observe | 1.867 ms | 1.869 ms | 1.904 ms | 1.00x |
| 500 rules, combined | 4.336 ms | 4.368 ms | 4.546 ms | 2.33x |
| 5,000 rules, no visitor | 19.852 ms | 20.024 ms | 20.787 ms | 1.00x |
| 5,000 rules, length mutate | 37.650 ms | 37.614 ms | 38.014 ms | 1.90x |
| 5,000 rules, combined | 43.452 ms | 43.431 ms | 43.851 ms | 2.19x |

The combined visitor is length mutate plus color, URL, rule, and property
callbacks. On the 500-rule sheet that produced 3,000 length callbacks, 1,000
color callbacks, 500 URL callbacks, 500 rule callbacks, and 2,500 property
callbacks.

### Per-node breakdown, 500 rules

| Case | Median | vs baseline |
|---|---:|---:|
| baseline | 1.645 ms | 1.00x |
| length observe | 2.582 ms | 1.57x |
| length mutate | 3.438 ms | 2.09x |
| color identity return | 1.731 ms | 1.05x |
| URL identity return | 1.698 ms | 1.03x |
| selector identity return | 2.935 ms | 1.78x |
| stylesheet observe | 1.651 ms | 1.00x |
| property identity return | 1.911 ms | 1.16x |
| rule identity return | 1.698 ms | 1.03x |

Rule, property, color, URL, and stylesheet visitors stay close to the
no-visitor baseline when the callback does not inspect the node. Length and
selector visitors still convert each visited value, because those callbacks
read or return the node contents.

The earlier eager class run on the same day measured 29.394 ms for the
500-rule combined visitor and 298.774 ms for the 5,000-rule combined visitor.
The 2026-12-27 dict-based run measured 18.749 ms and 229.871 ms for those
same combined cases. Length mutation is still a little slower than that dict
run, which measured 2.614 ms on the 500-rule sheet.

## Node `lightningcss` 1.33.0

| Case | Median | Mean | p90 | vs no visitor |
|---|---:|---:|---:|---:|
| 500 rules, no visitor | 1.365 ms | 1.376 ms | 1.439 ms | 1.00x |
| 500 rules, length mutate | 5.711 ms | 5.792 ms | 6.155 ms | 4.18x |
| 500 rules, property observe | 11.121 ms | 11.274 ms | 11.821 ms | 8.14x |
| 500 rules, rule observe | 12.805 ms | 12.921 ms | 13.073 ms | 9.38x |
| 500 rules, combined | 32.426 ms | 32.832 ms | 34.242 ms | 23.75x |
| 5,000 rules, no visitor | 15.488 ms | 15.833 ms | 17.541 ms | 1.00x |
| 5,000 rules, length mutate | 60.882 ms | 62.952 ms | 66.433 ms | 3.93x |
| 5,000 rules, combined | 372.698 ms | 377.512 ms | 403.026 ms | 24.06x |
