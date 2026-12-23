#!/bin/bash
# build-contract.sh RATTLE_CHECKOUT COMPILER BAZEL OUTDIR [BAZEL_OPTION]...
#
# Builds rattle/contract-dot with its proofs checked. RATTLE_CHECKOUT is a clone of
# https://github.com/anthropics/rattle, COMPILER is the `rattle` that its bootstrap installs
# (build/rattle), and BAZEL is Bazel 9.3.1 (the version in the checkout's .bazelversion). Any
# BAZEL_OPTION, such as --output_user_root=DIR, goes before `build`.
#
# Bazel runs the compiler's steps `logic`, `contracts`, `theorem` and `typing` for the logic and
# for the library crates core, os, access, global, alloc, heap and std, then `theorem` and
# `verdict` for the program. A verdict is written only if every proof checks; it is the
# executable. The dev build is copied to OUTDIR/dot, the build with every pass to OUTDIR/dot-o3.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
checkout=$(realpath "$1"); compiler=$(realpath "$2"); bazel=$(realpath "$3"); out=$(realpath -m "$4")
shift 4
package=tests/programs/dot_product
mkdir -p "$out" "$checkout/rattle/build" "$checkout/rattle/$package"
cmp -s "$compiler" "$checkout/rattle/build/rattle" || cp "$compiler" "$checkout/rattle/build/rattle"
for folder in src specs proofs; do
  rm -rf "$checkout/rattle/$package/$folder"
  cp -r "$here/contract-dot/$folder" "$checkout/rattle/$package/$folder"
done
cp "$here/contract-dot/BUILD.bazel" "$checkout/rattle/$package/BUILD.bazel"
cd "$checkout/rattle"
"$bazel" "$@" build "//$package:dot_product" "//$package:dot_product.o3"
bin=$("$bazel" "$@" info bazel-bin)
cp "$bin/$package/dot_product" "$out/dot"
cp "$bin/$package/dot_product.o3" "$out/dot-o3"
chmod u+w "$out/dot" "$out/dot-o3"
sha256sum "$out/dot" "$out/dot-o3"
