# Daily triage checklist

**Not yet used.** Run it every day of the pilot, for at least 14 days.

Date: ______  Pilot day: ______  Triage owner: ______  Candidate commit/hash: ______

- [ ] New public issues and private security reports read and acknowledged
- [ ] Reports and attachments checked for secrets; remove and tell the reporter
- [ ] Each report has a priority:
  - P0: data loss, wrong-host input, trust or credential failure
  - P1: repeated crash or startup failure, or a core task impossible
  - P2: fault with a workaround
  - P3: cosmetic
- [ ] Any stop condition met? If yes, follow the [runbook](incident-runbook.md) now
      (trust failure, data loss, wrong-host input, signature mismatch, repeated
      startup failure)
- [ ] Every crash has an explanation or an owner
- [ ] Coverage this week: Linux, Windows, more than one keyboard layout, home and
      enterprise networks, large transfers, long sessions
- [ ] P0 and P1 have an owner and next step
- [ ] After a candidate change: affected tests restarted and recorded

| Open | P0 | P1 | P2 | P3 |
|---|---|---|---|---|
| Count | | | | |

Notes:
