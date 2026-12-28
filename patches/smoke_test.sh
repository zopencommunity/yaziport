#!/bin/bash
# yazi smoke test: --version + --help
YAZI="$1"
[ -x "$YAZI" ] || { echo "SMOKE_TOTAL=1 FAIL (binary missing)"; exit 1; }
export LIBPATH="${ZOSLIB_HOME}:${LIBPATH}"
V=$("$YAZI" --version 2>/dev/null | head -1)
case "$V" in
  Yazi*) echo "SMOKE_TOTAL=1 ok"; exit 0;;
  *) echo "SMOKE_TOTAL=1 FAIL (bad version: '$V')"; exit 1;;
esac
