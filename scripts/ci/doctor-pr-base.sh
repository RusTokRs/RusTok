#!/usr/bin/env bash
# Doctor compares the checked-out synthetic merge against its actual base.
# The webhook's base SHA may be older than that merge and absent at depth 2.
set -euo pipefail

if [[ $# != 2 || -z "${1:-}" || -z "${2:-}" ]]; then
    echo "Doctor PR gate requires the expected merge SHA and PR head SHA" >&2
    exit 2
fi

read -r actual base head extra <<< "$(git rev-list --parents -n 1 HEAD)"
if [[ "$actual" != "$1" || -z "$base" || "$head" != "$2" || -n "$extra" ]]; then
    echo "Doctor PR gate requires the expected two-parent merge checkout and PR head" >&2
    exit 2
fi

# Never silently replace an unavailable parent with an unrelated commit.
if ! git cat-file -e "${base}^{commit}" || ! git cat-file -e "${head}^{commit}"; then
    echo "Doctor PR gate requires both merge parent commits at checkout" >&2
    exit 2
fi

printf '%s\n' "$base"
