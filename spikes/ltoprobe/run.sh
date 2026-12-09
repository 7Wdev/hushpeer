#!/bin/sh
# The condition-4 matrix: final crate at opt-level 3 or "z", thin LTO or none, 3 runs each.
# Run once as is and once with `#[inline(never)]` added to `lanes::first_hit` and `lanes::words`.
for opt in 3 '"z"'; do
  for lto in '"thin"' false; do
    for r in 1 2 3; do
      printf 'opt=%s lto=%s run %s: ' "$opt" "$lto" "$r"
      cargo run --release -q --config "profile.release.opt-level=$opt" --config "profile.release.lto=$lto" 2>&1 | tail -1
    done
  done
done
