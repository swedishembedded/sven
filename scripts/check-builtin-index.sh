#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for reproducible software releases
# that behave the same wherever they are installed, for its clients. If your
# team needs expertise in release engineering then you can procure our
# services by sending an email to info@swedishembedded.com.
#
# Checks that every given sven artifact carries the same built-in content
# (SL-SPEC-011 BLT-3): the digest of its index, as `sven catalog doctor
# --json` reports it, is the same in all of them.
#
#   check-builtin-index.sh ARTIFACT...
#
# An artifact is a Debian package (.deb), an archive (.tar.gz, .tgz) holding
# a `sven` binary, or a sven binary. Exits 1 naming each digest when they
# differ, 2 when an artifact cannot be read.

set -euo pipefail

[ "$#" -ge 1 ] || { echo "usage: $0 ARTIFACT..." >&2; exit 2; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

binary_of() {
  local artifact=$1 into=$2
  mkdir -p "$into"
  case "$artifact" in
    *.deb) dpkg-deb -x "$artifact" "$into" ;;
    *.tar.gz|*.tgz) tar -xzf "$artifact" -C "$into" ;;
    *) cp "$artifact" "$into/sven" ;;
  esac
  find "$into" -type f -name sven -perm -u+x | head -n 1
}

first=""
status=0
n=0
for artifact in "$@"; do
  [ -r "$artifact" ] || { echo "error: $artifact cannot be read" >&2; exit 2; }
  n=$((n + 1))
  sven=$(binary_of "$artifact" "$work/$n")
  [ -n "$sven" ] || { echo "error: no sven binary in $artifact" >&2; exit 2; }
  # An empty home: the index is the binary's own, whatever this machine holds.
  digest=$(HOME="$work/home-$n" "$sven" catalog doctor --json | sed -n 's/^ *"builtin_index": *"\([0-9a-f]*\)".*/\1/p')
  [ -n "$digest" ] || { echo "error: $artifact reports no built-in index" >&2; exit 2; }
  echo "$digest  $artifact"
  if [ -z "$first" ]; then
    first=$digest
  elif [ "$digest" != "$first" ]; then
    status=1
  fi
done
[ "$status" -eq 0 ] || echo "error: the artifacts carry different built-in content" >&2
exit "$status"
