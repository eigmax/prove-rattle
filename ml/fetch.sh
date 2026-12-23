#!/bin/bash
# fetch.sh OUTDIR
#
# Downloads the stories260K checkpoint and its 512-token vocabulary of the llama2.c project
# (https://github.com/karpathy/llama2.c) from https://huggingface.co/karpathy/tinyllamas, whose
# model card declares the MIT licence, and checks their SHA-256.
set -euo pipefail
out=$1
mkdir -p "$out"
base=https://huggingface.co/karpathy/tinyllamas/resolve/main
fetch() {
  [ -f "$out/$2" ] || curl -sSL --fail -o "$out/$2" "$base/$1"
  echo "$3  $out/$2" | sha256sum -c -
}
fetch stories260K/stories260K.bin stories260K.bin b0a507e7ad0f626624f17112325e66691f9076d622e1d3274d103d00299f2696
fetch stories260K/tok512.bin tok512.bin 037cb335abb25d1fa9e8ecae30ed2a3a8ace9302862ebcdc05d51a6bbb10c312
if [ "${2:-}" = 15M ]; then
  fetch stories15M.bin stories15M.bin "${STORIES15M_SHA256:?set STORIES15M_SHA256}"
fi
