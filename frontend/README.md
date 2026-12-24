# SlopSSH webview

From this directory run `npm ci`, then `npm run dev` for a browser preview. Use [the desktop launch](../README.md) for real IPC, clipboard permissions, shell I/O and native accelerators. Vite and Tauri share port 1420. Stop the standalone server before launching desktop development.

## Trace a terminal action

1. `src/App.svelte` mounts `components/layout/AppShell.svelte` under src. AppShell selects the session, workspace, view and active tab.
2. `components/terminal/TerminalHolder.svelte` chooses the visible panels. SSH uses `lib/terminal/Terminal.svelte` and local sessions use `components/terminal/LocalTerminal.svelte`.
3. Both connect xterm input to `lib/api/invoke.ts`. Follow command names to `../crates/slopssh-tauri/src/commands`. Output returns via a channel-specific terminal-output event carrying base64 bytes. A message boundary can fall inside a character.
4. For shortcuts inspect `lib/utils/shortcuts.ts`, AppShell's action switch, both xterm handlers and native `menu.rs`. Check where focus actually resides, including xterm's hidden textarea.
5. For stale tool data inspect `lib/utils/toolCache.ts`, component effects and disconnect cleanup. Distinguish the saved session from a live connection.

## Verification

```sh
npm test
npm run check
npm run build
npx playwright install chromium --only-shell
npm run test:e2e
```

Playwright starts Vite. Its current smoke tests can pass without exercising the desktop bridge. Prefer role-based locators and assertions on visible state changes. Verify a menu command, its shortcut and its button reach the same target exactly once. Use an explicit IPC fixture for browser tests and repeat critical flows in the packaged app. See [review](../PRODUCTION_REVIEW.md) for known gaps.
