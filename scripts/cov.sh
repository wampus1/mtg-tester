#!/usr/bin/env bash
# Quick coverage check: builds the coverage tool with the fast profile and prints tier A/B counts
# with the change since the last run. Usage: scripts/cov.sh
set -e
cd "$(dirname "$0")/.."
cargo build -q --profile iter -p mtg-sim --example forge_coverage --example gap_brief --example explain 2>&1 | grep -E "^error" -A6 || true
out=$(./target/iter/examples/forge_coverage .cache/snapshot.json.gz .cache/forge-index.json.gz 2>&1)
a=$(echo "$out" | sed -n 's/.*tier A: \([0-9]*\).*/\1/p')
b=$(echo "$out" | sed -n 's/.*tier B: \([0-9]*\).*/\1/p')
tot=$(echo "$out" | head -1 | awk '{print $1}')
prev=$(cat target/.cov_last 2>/dev/null || echo "$a $b")
read pa pb <<< "$prev"
echo "$a $b" > target/.cov_last
awk -v a=$a -v b=$b -v t=$tot -v pa=$pa -v pb=$pb 'BEGIN{printf "A %d (%.1f%%) %+d | B %d %+d | A+B %.2f%%\n", a, 100*a/t, a-pa, b, b-pb, 100*(a+b)/t}'
