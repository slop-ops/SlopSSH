#!/usr/bin/env bash
# Runs a command and, if it fails in GitHub Actions, shows the end of its output
# as an annotation so the reason is visible without opening the full log.
set -uo pipefail

log=$(mktemp)
"$@" 2>&1 | tee "$log"
status=${PIPESTATUS[0]}
if ((status != 0)) && [[ ${GITHUB_ACTIONS:-} == true ]]; then
    # Lines that name the problem first, then the end of the log.
    text=$({ grep -aE '^error|panicked at|FAILED|FAIL ' "$log" | head -n 25; echo ---; tail -n 40 "$log"; } |
        sed 's/\x1b\[[0-9;]*[A-Za-z]//g' | tr -d '\r' | head -c 6000)
    text=${text//'%'/%25}
    printf '::error title=%s::%s\n' "${*:1:3}" "${text//$'\n'/%0A}"
fi
exit "$status"
