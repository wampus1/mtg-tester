#!/bin/sh
# Explain the translation of the named cards: scripts/ex.sh "Card A" "Card B"
exec ./target/iter/examples/explain .cache/snapshot.json.gz .cache/forge-index.json.gz "$@"
