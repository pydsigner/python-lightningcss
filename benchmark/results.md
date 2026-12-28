# Benchmark results

Recorded 2026-12-27 on a 12th Gen Intel Core i7-1270P, Linux 6.18.68-1-MANJARO.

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
| small, empty `Visitor()` | 0.026 ms | 0.026 ms | 0.027 ms | 8.45x |
| small, length observe | 0.007 ms | 0.007 ms | 0.007 ms | 2.19x |
| small, length mutate | 0.006 ms | 0.006 ms | 0.006 ms | 1.92x |
| 500 rules, no visitor | 1.851 ms | 1.838 ms | 2.023 ms | 1.00x |
| 500 rules, empty `Visitor()` | 1.677 ms | 1.715 ms | 1.875 ms | 0.91x |
| 500 rules, length observe | 2.044 ms | 2.090 ms | 2.274 ms | 1.10x |
| 500 rules, length mutate | 2.614 ms | 2.642 ms | 2.795 ms | 1.41x |
| 500 rules, property observe | 5.590 ms | 5.643 ms | 5.825 ms | 3.02x |
| 500 rules, rule observe | 12.251 ms | 12.629 ms | 13.601 ms | 6.62x |
| 500 rules, combined | 18.749 ms | 18.792 ms | 19.358 ms | 10.13x |
| 5,000 rules, no visitor | 18.449 ms | 19.214 ms | 21.021 ms | 1.00x |
| 5,000 rules, length mutate | 27.428 ms | 27.450 ms | 27.789 ms | 1.49x |
| 5,000 rules, combined | 229.871 ms | 230.310 ms | 234.424 ms | 12.46x |

The combined visitor is length mutate plus color, URL, rule, and property
callbacks. On the 500-rule sheet that produced 3,000 length callbacks, 1,000
color callbacks, 500 URL callbacks, 500 rule callbacks, and 2,500 property
callbacks.

### Per-node breakdown, 500 rules

| Case | Median | vs baseline |
|---|---:|---:|
| baseline | 1.528 ms | 1.00x |
| length observe | 1.903 ms | 1.25x |
| length mutate | 2.542 ms | 1.66x |
| color identity return | 2.480 ms | 1.62x |
| URL identity return | 1.819 ms | 1.19x |
| selector identity return | 2.463 ms | 1.61x |
| stylesheet observe | 13.585 ms | 8.89x |
| property identity return | 16.102 ms | 10.54x |
| rule identity return | 31.971 ms | 20.93x |

Leaf visitors stay relatively cheap. Rule, property, and stylesheet visitors
are more expensive because each callback converts a larger AST fragment into
Python objects. Returning a replacement also pays deserialize cost.

## Node `lightningcss` 1.33.0

| Case | Median | Mean | p90 | vs no visitor |
|---|---:|---:|---:|---:|
| 500 rules, no visitor | 1.215 ms | 1.253 ms | 1.384 ms | 1.00x |
| 500 rules, length mutate | 5.395 ms | 5.481 ms | 5.853 ms | 4.44x |
| 500 rules, property observe | 10.639 ms | 11.148 ms | 11.422 ms | 8.75x |
| 500 rules, rule observe | 12.015 ms | 12.079 ms | 12.179 ms | 9.89x |
| 500 rules, combined | 33.107 ms | 32.994 ms | 35.151 ms | 27.24x |
| 5,000 rules, no visitor | 14.349 ms | 14.289 ms | 14.501 ms | 1.00x |
| 5,000 rules, length mutate | 56.523 ms | 56.310 ms | 57.339 ms | 3.94x |
| 5,000 rules, combined | 357.623 ms | 363.009 ms | 388.763 ms | 24.92x |
