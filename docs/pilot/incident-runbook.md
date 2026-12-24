# Incident and rollback runbook

**Not yet rehearsed.** Fill in the owners before the pilot starts.

Release owner: ______  Support owner: ______  How participants are told: ______

## Stop at once on

A trust failure, data loss, input reaching the wrong host, a signature or
checksum mismatch, or repeated startup failure.

## Steps

1. **Stop promotion.** Do not publish or re-tag anything.
2. **Withdraw** the affected release assets and any update metadata, so the
   update check no longer offers it.
3. **Tell users** what is affected, what to stop doing and where to report. Do
   not include exploit details for an unfixed security problem.
4. **Preserve evidence:** version, hashes, redacted logs and reports, times.
5. **Name the last compatible build** that passed verification. If there is none,
   say so and suspend distribution.
6. **Roll back:** quit the app, copy the configuration directory, restore the
   pre-upgrade backup if the older build cannot read the newer files, install the
   older build. See [recovery](../recovery.md).
7. **Check** that hosts load, a connection verifies its host key, and a test
   transfer matches by hash.
8. **Fix** and repeat every affected gate before offering a new candidate.

## Record

| Time | Action | Who | Result |
|---|---|---|---|
| | | | |

Cause:
What test now covers it:
