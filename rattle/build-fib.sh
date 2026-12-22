#!/bin/bash
# build-fib.sh RATTLE_CHECKOUT COMPILER OUTDIR
#
# Compiles rattle/fib with the baseline code generator of a Rattle compiler and links it, with no
# proofs. RATTLE_CHECKOUT is a clone of https://github.com/anthropics/rattle, COMPILER is its
# build/stage1/bootstrap (or a later stage's rattle), and the executable is written to OUTDIR/fib.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
checkout=$(realpath "$1"); compiler=$(realpath "$2"); out=$(realpath -m "$3")
mkdir -p "$out" "$checkout/rattle/tests/programs/fib/src"
cp "$here/fib/BUILD.bazel" "$checkout/rattle/tests/programs/fib/BUILD.bazel"
cp "$here/fib/src/main.rt" "$checkout/rattle/tests/programs/fib/src/main.rt"
cd "$checkout/rattle"
source bootstrap/steps.sh
dependencies() {
  [ "$1" = library/core ] || echo library/core
  sed -En 's|^ *(deps = \[)?"//([^"]*).*|\2|p' "${1%:*}/BUILD.bazel"
}
compile "$compiler" "$out" tests/programs/fib
link "$compiler" "$out" fib
sha256sum "$out/fib"
