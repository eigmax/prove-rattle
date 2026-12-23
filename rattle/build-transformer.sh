#!/bin/bash
# build-transformer.sh RATTLE_CHECKOUT COMPILER OUTDIR LEVEL
#
# Compiles rattle/transformer and the standard library from source with `rattle build --unproved`,
# so with no proofs. RATTLE_CHECKOUT is a clone of https://github.com/anthropics/rattle, COMPILER
# is the `rattle` that its bootstrap installs (build/rattle), and LEVEL is `dev` (the default
# generator) or `o3` (every pass). The executable is written to OUTDIR/transformer. The sources
# are copied to tests/programs/transformer of the checkout first, so that the file names which the
# compiler puts into the executable do not depend on where this repository is.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
checkout=$(realpath "$1"); compiler=$(realpath "$2"); out=$(realpath -m "$3"); level=$4
mkdir -p "$out" "$checkout/rattle/tests/programs/transformer/src"
cp "$here/transformer/BUILD.bazel" "$checkout/rattle/tests/programs/transformer/BUILD.bazel"
cp "$here"/transformer/src/*.rs "$checkout/rattle/tests/programs/transformer/src/"
cd "$checkout/rattle"
options=()
[ "$level" = dev ] || options=(-O3)
"$compiler" build --unproved "${options[@]}" --crate-name transformer --output "$out/transformer" \
  --library-crates core,os,access,heap,global,alloc,std \
  core=library/core/src/lib.rt \
  os=library/os/src/lib.rt,core \
  access=library/access/src/lib.rt,core,os \
  global=library/global/src/lib.rt,core \
  alloc=library/alloc/src/lib.rt,core,global \
  heap=library/heap/src/lib.rt,core,access,os \
  std=library/std/src/lib.rt,core,access,alloc,global,heap,os \
  transformer=tests/programs/transformer/src/main.rs,core,std
sha256sum "$out/transformer"
