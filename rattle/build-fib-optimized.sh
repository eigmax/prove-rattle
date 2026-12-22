#!/bin/bash
# build-fib-optimized.sh RATTLE_CHECKOUT COMPILER OUTDIR LEVEL
#
# Compiles rattle/fib and the standard library from source with `rattle build --unproved`, so with
# no proofs. RATTLE_CHECKOUT is a clone of https://github.com/anthropics/rattle, COMPILER is the
# `rattle` that its bootstrap installs (build/rattle), and LEVEL is `dev` (the default generator:
# it specializes, inlines and allocates registers) or `o3` (every pass). The executable is
# written to OUTDIR/fib.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
checkout=$(realpath "$1"); compiler=$(realpath "$2"); out=$(realpath -m "$3"); level=$4
mkdir -p "$out" "$checkout/rattle/tests/programs/fib/src"
cp "$here/fib/BUILD.bazel" "$checkout/rattle/tests/programs/fib/BUILD.bazel"
cp "$here/fib/src/main.rt" "$checkout/rattle/tests/programs/fib/src/main.rt"
cd "$checkout/rattle"
source bootstrap/steps.sh
dependencies() {
  [ "$1" = library/core ] || echo library/core
  sed -En 's|^ *(deps = \[)?"//([^"]*).*|\2|p' "${1%:*}/BUILD.bazel"
}
crates_and_roots=()
for crate in $(crates tests/programs/fib); do
  below=$(for dependency in $(dependencies "$crate"); do name "$dependency"; done | paste -sd,)
  crates_and_roots+=("$(name "$crate")=$(root "$crate")${below:+,$below}")
done
options=()
[ "$level" = dev ] || options=(-O3)
"$compiler" build --unproved "${options[@]}" --crate-name fib --output "$out/fib" \
  --library-crates core,os,access,heap,global,alloc,std "${crates_and_roots[@]}"
sha256sum "$out/fib"
