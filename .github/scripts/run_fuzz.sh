#!/usr/bin/env bash
# Runs every cargo-fuzz target of the repository for FUZZ_SECONDS (spec 26.3, rule N6).
# Used by the `Rust: fuzz` job of ci.yml (60 s per target) and the nightly fuzz jobs of
# nightly.yml (600 s per target, split over shards).
#
# Environment: NIGHTLY (pinned nightly toolchain), FUZZ_SECONDS (default 60), SHARD_INDEX and
# SHARD_TOTAL (1-based, default 1 of 1). Targets are seeded from the conformance cases where a
# test named fuzz_seeds writes them (core/tests/conformance.rs). An input that runs longer than
# 10 s, allocates more than 2 GiB at once or uses more than 4 GiB in total is a finding (libFuzzer
# flags an allocation of at least -malloc_limit_mb, hence 2049 to allow exactly 2 GiB). 2 GiB is
# the core's own bound for one decoded image (MAX_DECODED in core/src/resource/mod.rs), which
# the conversion to RGBA8 may hold next to its 1 GiB result. Every target runs even after
# another one found a crash; crash inputs stay in `<fuzz dir>/artifacts/<target>/`.
set -euo pipefail

: "${NIGHTLY:?set NIGHTLY to the pinned nightly toolchain}"
seconds="${FUZZ_SECONDS:-60}"
index="${SHARD_INDEX:-1}"
total="${SHARD_TOTAL:-1}"
# The prebuilt cargo-fuzz is a musl binary and would default to the musl target, which the
# nightly toolchain does not have; build for the toolchain's own host instead.
host=$(rustc +"$NIGHTLY" -vV | sed -n 's/^host: //p')

if [ -f core/tests/conformance.rs ]; then
  cargo test --locked -p strata-core --test conformance -- --ignored --exact fuzz_seeds
fi

status=0
n=0
for dir in $(git ls-files '*fuzz/Cargo.toml' | xargs -r -n1 dirname); do
  for target in $(cargo +"$NIGHTLY" fuzz list --fuzz-dir "$dir"); do
    n=$((n + 1))
    [ $(((n - 1) % total)) -eq $((index - 1)) ] || continue
    mkdir -p "$dir/corpus/$target" "$dir/seeds/$target"
    echo "::group::fuzz $dir $target (${seconds} s)"
    cargo +"$NIGHTLY" fuzz run --target "$host" --fuzz-dir "$dir" "$target" \
      "$dir/corpus/$target" "$dir/seeds/$target" -- \
      -max_total_time="$seconds" -timeout=10 -rss_limit_mb=4096 -malloc_limit_mb=2049 \
      || status=1
    echo "::endgroup::"
  done
done
exit "$status"
