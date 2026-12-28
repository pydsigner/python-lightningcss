#!/usr/bin/env node
"use strict";

const { transform } = require("lightningcss");
const fs = require("fs");
const os = require("os");
const path = require("path");

function makeCss(n) {
  const rules = [];
  for (let i = 0; i < n; i++) {
    rules.push(
      `.c${i} { width: ${i + 1}px; height: ${i + 2}px; color: red; margin: 1px 2px; background: url(img${i}.png); }`
    );
  }
  return Buffer.from(rules.join("\n"));
}

function timeCalls(fn, n = 30, warmup = 5) {
  for (let i = 0; i < warmup; i++) fn();
  const samples = [];
  for (let i = 0; i < n; i++) {
    const t0 = process.hrtime.bigint();
    fn();
    samples.push(Number(process.hrtime.bigint() - t0) / 1e6);
  }
  samples.sort((a, b) => a - b);
  const median = samples[Math.floor(samples.length / 2)];
  const mean = samples.reduce((a, b) => a + b, 0) / samples.length;
  const p90 = samples[Math.floor(0.9 * (samples.length - 1))];
  const min = samples[0];
  return { median_ms: median, mean_ms: mean, p90_ms: p90, min_ms: min };
}

function parseArgs(argv) {
  const out = { repeats: 30, warmup: 5, json: null };
  for (let i = 2; i < argv.length; i++) {
    if (argv[i] === "--repeats") out.repeats = Number(argv[++i]);
    else if (argv[i] === "--warmup") out.warmup = Number(argv[++i]);
    else if (argv[i] === "--json") out.json = argv[++i];
  }
  return out;
}

const args = parseArgs(process.argv);
const css500 = makeCss(500);
const css5000 = makeCss(5000);
const lightningcssVersion = JSON.parse(
  fs.readFileSync(path.join(__dirname, "node_modules/lightningcss/package.json"), "utf8")
).version;

const cases = [
  ["500 rules no visitor", "500", css500, undefined],
  [
    "500 rules length mutate",
    "500",
    css500,
    {
      Length(length) {
        return { unit: length.unit, value: length.value * 2 };
      },
    },
  ],
  ["500 rules rule observe", "500", css500, { Rule() {} }],
  ["500 rules property observe", "500", css500, { Declaration() {} }],
  [
    "500 rules combined",
    "500",
    css500,
    {
      Length(length) {
        return { unit: length.unit, value: length.value * 2 };
      },
      Color(color) {
        return color;
      },
      Url(url) {
        return url;
      },
      Rule() {},
      Declaration() {},
    },
  ],
  ["5000 rules no visitor", "5000", css5000, undefined],
  [
    "5000 rules length mutate",
    "5000",
    css5000,
    {
      Length(length) {
        return { unit: length.unit, value: length.value * 2 };
      },
    },
  ],
  [
    "5000 rules combined",
    "5000",
    css5000,
    {
      Length(length) {
        return { unit: length.unit, value: length.value * 2 };
      },
      Color(color) {
        return color;
      },
      Url(url) {
        return url;
      },
      Rule() {},
      Declaration() {},
    },
  ],
];

const env = {
  node: process.version,
  platform: `${os.platform()} ${os.release()} ${os.arch()}`,
  processor: os.cpus()[0] && os.cpus()[0].model,
  lightningcss: lightningcssVersion,
  css_bytes_500: css500.length,
  css_bytes_5000: css5000.length,
  repeats: args.repeats,
  warmup: args.warmup,
};

console.log("environment:");
for (const [key, value] of Object.entries(env)) {
  console.log(`  ${key}: ${value}`);
}
console.log();
console.log(
  `${"case".padEnd(32)} ${"median_ms".padStart(10)} ${"mean_ms".padStart(10)} ${"p90_ms".padStart(10)} ${"vs_base".padStart(8)}`
);

const bases = {};
const rows = [];
for (const [name, size, code, visitor] of cases) {
  const stats = timeCalls(
    () =>
      transform({
        filename: "bench.css",
        code,
        minify: true,
        visitor,
      }),
    args.repeats,
    args.warmup
  );
  if (name.endsWith("no visitor")) bases[size] = stats.median_ms;
  const vs_base = stats.median_ms / bases[size];
  rows.push({ name, size, vs_base, ...stats });
  console.log(
    `${name.padEnd(32)} ${stats.median_ms.toFixed(3).padStart(10)} ${stats.mean_ms.toFixed(3).padStart(10)} ${stats.p90_ms.toFixed(3).padStart(10)} ${vs_base.toFixed(2).padStart(7)}x`
  );
}

if (args.json) {
  fs.writeFileSync(
    path.resolve(args.json),
    JSON.stringify({ environment: env, cases: rows }, null, 2) + "\n"
  );
}
