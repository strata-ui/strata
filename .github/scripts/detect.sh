#!/usr/bin/env bash
# Tells the workflows which code exists in this checkout, so that every job skips itself until
# its code appears (like `rules:exists` of the archived GitLab CI). Writes `name=true|false`
# lines to GITHUB_OUTPUT and to stdout.
set -euo pipefail

out="${GITHUB_OUTPUT:-/dev/null}"
files="$(git ls-files)"

# has NAME REGEX: true when a tracked path matches the extended regular expression.
has() {
  if grep -Eq "$2" <<<"$files"; then value=true; else value=false; fi
  echo "$1=$value" >>"$out"
  echo "$1=$value"
}

has rules '^\.strata-rules\.toml$'
has cargo '^Cargo\.toml$'
has deny '^deny\.toml$'
has schema '^tools/schema_tool\.py$'
has generated '^tools/strata_gen\.py$'
has python '\.pyi?$'
has pytest '(^|/)test_[^/]*\.py$'
has typescript '\.(ts|tsx|mts|cts)$'
has typescript_core '^bindings/typescript/package\.json$'
has python_core '^bindings/python/tests/test_ffi\.py$'
has c_ffi '^core/tests/c/run\.py$'
has bench '^bench/strata_bench\.rs$'
has fuzz '(^|/)fuzz/Cargo\.toml$'

# The sanitizer job needs a C test program that can build with a sanitizer.
if [ -f core/tests/c/run.py ] && grep -q -- '--sanitize' core/tests/c/run.py; then
  value=true
else
  value=false
fi
echo "sanitizers=$value" >>"$out"
echo "sanitizers=$value"
