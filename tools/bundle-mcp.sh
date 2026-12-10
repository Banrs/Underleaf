#!/bin/sh
# Copies texlocal-mcp, the helper agents' MCP clients start, into the app's Helpers and signs it as bundle.sh signs
# TeXpresso's. Runs after "Bundle TeXpresso", which can empty Helpers.
set -e
[ $# = 1 ] && [ -n "$1" ] || { echo "usage: bundle-mcp.sh <app>/Contents" >&2; exit 1; }
cd "$(dirname "$0")/.."
from=target/debug/texlocal-mcp
[ "$CONFIGURATION" = Release ] && from=target/release/texlocal-mcp
[ -x "$from" ] || { echo "bundle-mcp.sh: there's no $from; tools/build-core.sh builds it" >&2; exit 1; }
mkdir -p "$1/Helpers"
cp "$from" "$1/Helpers/texlocal-mcp"
identity=${EXPANDED_CODE_SIGN_IDENTITY:-"-"}
if [ "$identity" = - ]; then
  codesign --force --sign - --options runtime "$1/Helpers/texlocal-mcp"
else
  codesign --force --sign "$identity" --options runtime --timestamp "$1/Helpers/texlocal-mcp"
fi
