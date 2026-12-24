# Data, backup and recovery

## Where the data is

| System | Configuration | Logs |
|---|---|---|
| Linux | `$XDG_CONFIG_HOME/slopssh`, usually `~/.config/slopssh` | `$XDG_DATA_HOME/slopssh/logs`, usually `~/.local/share/slopssh/logs` |
| Windows | `%APPDATA%\slopssh` | `%LOCALAPPDATA%\slopssh\logs` |
| macOS (source builds) | `~/Library/Application Support/slopssh` | `~/Library/Application Support/slopssh/logs` |

**Portable mode:** if a file named `portable.marker` is beside the executable,
configuration is in `config/` and logs in `logs/` next to it.

Logs are written per day and are not deleted automatically.

Outside this directory: saved secrets are in the system keyring under the service
`slopssh`, and trusted server keys are in your OpenSSH `known_hosts`.

## Files

| File | Contents | Format version |
|---|---|---|
| `sessions.json` | Saved hosts and folders, proxy and jump host settings, credential references | Unversioned; the same shape as 0.5.2 |
| `<name>.bak.1` to `.bak.5` | For `sessions.json`, `settings.toml`, `snippets.json`: the previous five versions, `.1` newest | As the file |
| `<name>.damaged-<time>` | A damaged file, as found | As found |
| `settings.toml` | Settings and changed shortcuts | Unversioned. Changed shortcuts are stored as `"version": 2` |
| `snippets.json` | Snippets | Unversioned |
| `workspace.json` | Tabs, splits and titles. No terminal content or secrets | `"version": 2` |
| `workspace.json.backup-<time>` | A layout that was damaged or had to be repaired | As found |
| `tab_state.json` | Tab list from 0.5.2, read once if there is no `workspace.json` and never changed | Unversioned |
| `staged_transfers.json` | Partial files that may need removing | Unversioned |
| `staged_transfers.corrupt` | A journal that could not be read | As found |
| `credentials.json` | Old encrypted credential file, only on profiles that had one | Unversioned |
| `window_bounds.json` | Window size and position | Unversioned |
| `upload-staging/` | Temporary copies of files dropped onto the window; old ones are removed | |
| `plugins/` | Installed [preview plugins](plugins.md) | `abi_version = 1` in each manifest |
| `plugin_grants.json` | What you allowed each plugin to do | `"version": 1` |

A session export (`.slopssh`) is a separate format, `"slopssh-export"` version 1.
It has no passwords or passphrases.

## Back up

1. Quit SlopSSH (tray or **File → Quit**, not just closing the window).
2. Copy the whole configuration directory somewhere private. It names your hosts,
   users and key files.
3. Keyring entries are not in that copy. Keep the passwords somewhere you trust.
4. Copy `known_hosts` if you want to keep server trust decisions.

## Restore

1. Quit SlopSSH.
2. Move the current directory aside; do not delete it yet.
3. Put the backup in its place and start the version that wrote it.
4. Re-enter any password that is no longer in the keyring.

### A damaged or unreadable file

Every file above is written to a temporary sibling, synced and renamed into
place, so a crash or a full disk leaves the previous version. A file that is a
symbolic link stays a link; its target is replaced. Existing permissions are
kept and new files are private to your user.

`sessions.json`, `settings.toml` and `snippets.json` also keep their previous
five versions as `<name>.bak.1` to `.bak.5`. If one of them cannot be parsed,
SlopSSH shows a notice and:

- keeps the damaged content as `<name>.damaged-<time>`, which is never rotated
  or deleted;
- loads the newest backup that can be parsed, and writes it back as `<name>`;
- if no backup can be parsed, starts empty (settings: defaults) and leaves the
  backups as they are during that run. Later runs rotate backups again, setting
  an unparseable one aside instead of deleting it.

If the file cannot be **read** (permissions, disk error), SlopSSH writes nothing
to it until restarted, and saving reports an error. Fix the cause and restart.

To go back to an earlier version yourself, quit, copy the directory, then copy
the backup you want over the file.

### The layout was not restored

SlopSSH shows a notice.

- A damaged or repaired `workspace.json` is kept as
  `workspace.json.backup-<time>`; the notice gives the path.
- A file that cannot be read, or one written by a newer version, is left alone
  and the layout is not saved during that run.

To migrate the 0.5.2 tab list again, quit and move `workspace.json` away.

### Interrupted transfers

Data is written to a hidden file named `.<name>.slopssh-part-<id>` beside the
destination and only then moved into place. If the app or connection stops, the
destination keeps its old content and the partial file is listed under
**Incomplete files left behind** in the Files view. **Delete** removes it;
**Keep and forget** leaves it on disk and drops it from the list. For a remote
file, connect to the host first. Without `staged_transfers.json`, look for
`*.slopssh-part-*` yourself.

## Roll back to 0.5.2

0.5.2 is commit `cb355c9`. This was tried once on Linux with a build from
source: 0.5.2 opened a newer profile with its host and settings, and the newer
version read it back. **It has not been tried with installed packages.**

1. Quit SlopSSH and back up the configuration directory.
2. Best: restore the backup taken before the upgrade.
3. Install 0.5.2.

If you keep the newer configuration instead, 0.5.2:

- reads `sessions.json` and `snippets.json`;
- does not read `workspace.json`. It restores the tab list from
  `tab_state.json`, as it was before the upgrade, or nothing on a new profile;
- changes any theme other than dark or light to dark;
- ignores the settings added since (paste warning, local shell profile) and
  changed shortcuts, and can drop them when it saves settings;
- does not read `staged_transfers.json`; remove partial files first;
- can read secrets from the keyring, but not ones that were only kept in memory.
  If you removed `credentials.json` after migrating and the keyring is
  unavailable, enter them again.
