# Visitor benchmarks

These scripts measure `process_stylesheet()` with and without Python visitors,
and compare the same stylesheet shapes against the Node `lightningcss` package.

The synthetic stylesheet is a list of rules like:

```css
.c0 { width: 1px; height: 2px; color: red; margin: 1px 2px; background: url(img0.png); }
```

Each case is warmed up, then timed repeatedly. Reported numbers are median,
mean, and p90 wall-clock milliseconds.

## Run

Install a release build of this package first:

```sh
maturin develop --release
```

Python benchmark:

```sh
python benchmark/bench.py
python benchmark/bench.py --json benchmark/results-python.json
```

Node comparison:

```sh
cd benchmark
npm install
node bench.js
node bench.js --json results-node.json
```

The Node package version is newer than the Rust crate used by these bindings,
so absolute times are a same-machine reference rather than a version-matched
comparison. The useful figure is visitor overhead relative to each runtime's
own no-visitor baseline.

See [results.md](results.md) for the recorded run.
