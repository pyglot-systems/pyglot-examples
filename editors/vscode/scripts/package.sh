#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
root="$(cd ../.. && pwd)"

# Include canonical repository licenses in the distribution,
# without maintaining duplicate source-controlled copies.
for name in LICENSE LICENSE-MIT LICENSE-APACHE NOTICE; do
    test ! -e "$name"
done

trap 'rm -f LICENSE LICENSE-MIT LICENSE-APACHE NOTICE' EXIT

cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/NOTICE" .

{
    printf 'Pyglot examples: MIT OR Apache-2.0\n\n'
    printf 'Recipients may choose either license.\n\n'
    cat LICENSE-MIT
    printf '\n\n'
    cat LICENSE-APACHE
} > LICENSE

npm exec --yes --package=@vscode/vsce@4.1.1 -- \
    vsce package "$@"
