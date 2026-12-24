#!/usr/bin/env bash
set -u

attempts=$1
shift
status=1
for ((attempt = 1; attempt <= attempts; attempt++)); do
    if "$@"; then
        exit 0
    else
        status=$?
    fi
    if ((attempt < attempts)); then
        printf 'Attempt %d of %d failed with status %d\n' "$attempt" "$attempts" "$status" >&2
        sleep 5
    fi
done
exit "$status"
