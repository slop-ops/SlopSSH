# Known limitations

What SlopSSH does not do, or has not been shown to do. Sign-in, proxy, jump
host, forwarding, X11 and import limits are in the
[supported-feature table](supported-features.md).

## Testing and platforms

- 0.6 is a beta. It has been used on one Linux machine, from source. Windows and
  the installed packages are what the beta tests. There is no macOS package.
- Packages are not signed.
- No usability study has been run. An eight-hour load test was not run either; one
  hour was.
- Performance was [measured](baselines/linux-candidate/README.md) on one Linux
  machine. Stopping endless output with Ctrl+C over SSH took up to 0.4 s, and
  memory used by closed tabs is mostly kept for new ones.

## Workspace

- After a restart, or when a closed tab is reopened, remote panes are offline
  until you connect them. Processes and scrollback are not restored; local panes
  start new shells.
- A tab holds at most 16 panes and there are at most 64 tabs.
- Closing the window hides SlopSSH to the tray when a tray is available, and quits
  otherwise. Use **Quit** to exit in either case.
- Folders for saved hosts can be created but not renamed or deleted in the
  interface.
- SlopSSH registers no file type. Bring an exported file in with
  **Import sessions**.

## Files

- File access uses SFTP. A server without it has no Files view.
- Folders cannot be transferred. Archive them first. Archiving and extraction run
  commands on the server.
- An interrupted transfer starts again from the beginning. The partial file is
  listed so that you can delete it.
- The built-in editor edits remote files up to 10 MiB in UTF-8 or UTF-16.
  Files it cannot reproduce byte for byte are rejected.
- **Parallel Transfers** (default 4, at most 16) limits transfers per host. The
  server's own limits, such as OpenSSH `MaxSessions`, can be lower and make some
  transfers fail; lower the setting if that happens.

## Tools

- The remote tools expect Linux with OpenSSH and the usual utilities. A panel
  says which one is missing. Accounts limited to SFTP cannot run them.
- Results can be partial when permission is denied or a time or size limit is
  reached; the panel says so.

## Credentials

- Passwords and passphrases are kept in the system keyring. On Linux that is the
  Secret Service of the desktop (GNOME Keyring, KWallet, KeePassXC). Without a
  usable keyring they are kept in memory and lost on exit.
- Keyboard-interactive answers and jump host answers typed while connecting are
  not saved. Jump host passwords and key passphrases can be saved from the
  session editor.
- The older `credentials.json` store is obfuscation, not protection: its key is
  derived from the configuration path and user name. Migrate it in
  **Settings → Connection**.

## Language

- English is complete. The Chinese, German, French, Spanish, Portuguese and
  Russian translations cover only part of the interface; the rest appears in
  English. Native menus and tray entries are English only.

## Plugins

- Plugins are a preview that packaged builds leave out. See the
  [plugin guide](plugins.md) for what they can do and how to build with them.
