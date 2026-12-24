# SlopSSH Fix Plan

## Sprint Status

| Sprint | Status | Completed |
|--------|--------|-----------|
| 1: Critical UI Fixes | DONE | 2026-07-05 |
| 2: Terminal Improvements | DONE | 2026-07-05 |
| 3: Tools Fixes | DONE | 2026-07-05 |
| 4: Split Terminal | DONE | 2026-07-05 |
| 5: Per-Session Workspace | DONE | 2026-07-05 |
| 6: Sidebar Groups | DONE | 2026-07-05 |
| 7: Update Checker | DONE | 2026-07-05 |
| 8: Performance & Polish | DONE | 2026-07-05 |

## Issues Summary

| # | Issue | Severity | Root Cause |
|---|-------|----------|------------|
| 1 | Sessions share workspace - no per-session isolation | Critical | Flat `activeSessionId` + shared terminal tabs ✅ |
| 2 | No minimize/hide hosts, no groups/folders UI | Medium | Sidebar collapse exists but no folder CRUD UI ✅ |
| 3 | `&#9664;`/`&#9728;` show as gibberish | Low | Svelte escapes HTML entities in text nodes |
| 4 | Dark mode: selects/host list white bg | Medium | Missing CSS variable overrides |
| 5 | No "new terminal" button for current session | Medium | Only `+$` button in tab bar |
| 6 | Tools not cached | Medium | Only ProcessViewer, PortViewer, SysInfo, DiskAnalyzer use cache |
| 7 | No graphs for monitoring | Medium | SystemLoad has basic sparklines but no real graph UI |
| 8 | Ports tool freezes app | High | Synchronous `remote_exec` with 15s timeout blocks UI |
| 9 | Ctrl+Backspace only deletes 1 char | Medium | xterm.js doesn't handle ctrl+backspace by default |
| 10 | Terminal rendering slow | High | Base64 encoding per chunk + no write batching |
| 11 | Terminal overflows screen edge | Medium | Missing `overflow: hidden` on terminal container |
| 12 | Split terminal doesn't work | Medium | Split renders placeholder, no second terminal |
| 12b | Split resize doesn't work | Medium | No drag handler on split divider |
| 13 | Check for updates broken | Medium | Frontend reads `has_update` but backend returns `is_newer` ✅ |
| 14 | Remove "Session" from top bar | Low | Menu has session submenu that should be removed |
| 15 | Close/delete X buttons barely visible | Low | `opacity: 0` until hover, no persistent red color |
| 16 | Theme toggle doesn't update terminal | Medium | Terminal theme set once at mount, no reactive update |
| 17 | Windows build shows 0.1 | Medium | Version not read from Cargo.toml during Windows NSIS build |

## Hidden Bugs Found

| ID | Bug | Location |
|----|-----|----------|
| B1 | `ProcessViewer` sorted derived calls function `sorted()` - should be `sorted` | `ProcessViewer.svelte:~line 120` |
| B2 | `PortForwarding.svelte` uses `sessionId` before it's declared via `$props()` | `PortForwarding.svelte:~line 30` |
| B3 | `persistTheme()` is never called after `toggleTheme()` in AppShell | `AppShell.svelte:~line 113` |
| B4 | Tool cache has no session-scoped invalidation on disconnect | `toolCache.ts` + `AppShell.svelte` |
| B5 | xterm.js WebGL addon silently fails but no Canvas fallback attempted | `Terminal.svelte:72-79` ✅ |
| B6 | `ss -tlnp` output parsing in PortViewer assumes header format, fails on many distros | `PortViewer.svelte:~line 50` ✅ |
| B7 | `remote_exec` timeout applies per-channel-msg, not to total execution | `remote_exec.rs:~line 40` ✅ |
| B8 | `check_for_updates` returns `{"is_newer": false}` but frontend expects `{"has_update": false}` | `system_cmds.rs:90` vs `types.ts:199` ✅ |
| B9 | No `select` styling override for dark mode - `--bg-input` not defined in dark theme for `select` dropdown options | `app.css` |
| B10 | `initTheme()` is never called on app startup | `theme.svelte.ts:22` + `main.ts` |

---

## Sprint 1: Critical UI Fixes (Quick Wins) ✅

**Goal:** Fix all visual/cosmetic issues and small bugs that can be done in < 1 hour each.

### 1.1 Fix HTML entity gibberish (Issue #3) ✅
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Change:** Replace `&#9664;` / `&#9654;` / `&#9728;` / `&#9790;` with Unicode characters: `\u25C0`, `\u25B6`, `\u2600`, `\u263E`
- **Why:** Svelte escapes HTML entities in text interpolation. Unicode chars work directly.

### 1.2 Fix dark mode select/host list colors (Issue #4) ✅
- **File:** `frontend/src/app.css`
- **Change:** Ensure `--bg-input` is explicitly set in both dark/light themes. Add `select` option styling:
  ```css
  select option {
    background: var(--bg-input);
    color: var(--text-primary);
  }
  ```
- **File:** `frontend/src/components/layout/Sidebar.svelte`
- **Change:** Add `background: var(--bg-secondary)` to `.session-item` and `.active-session` if missing.

### 1.3 Fix theme persistence (Bug B3) ✅
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Change:** In `handleToggleTheme()`, add `persistTheme(theme)` call after `toggleTheme()`.

### 1.4 Fix initTheme not called (Bug B10) ✅
- **File:** `frontend/src/main.ts`
- **Change:** Already implemented - `initTheme()` is called at line 6 before App mount.

### 1.5 Fix ProcessViewer sorted() function call (Bug B1) ✅
- **File:** `frontend/src/components/tools/ProcessViewer.svelte`
- **Change:** `sorted()` is a derived that returns a function - change to a plain derived value:
  ```typescript
  let sorted = $derived.by(() => { ... })
  ```
  And use `{#each sorted as p}` instead of `{#each sorted() as p}`.

### 1.6 Fix PortForwarding sessionId ordering (Bug B2) ✅
- **File:** `frontend/src/components/tools/PortForwarding.svelte`
- **Change:** Move `let { sessionId } = $props()` before its first usage.

### 1.7 Make close/delete X buttons always visible (Issue #15) ✅
- **File:** `frontend/src/components/layout/Sidebar.svelte`
- **Change:** Remove `opacity: 0` from `.disconnect-btn` and `.delete-btn`. Set them to `opacity: 0.6` by default, `opacity: 1` on hover, with `color: #e06c75` (light red) always visible.

### 1.8 Remove "Session" from top bar (Issue #14) ✅
- **File:** `crates/slopssh-tauri/src/menu.rs`
- **Change:** Remove the `session_menu` submenu from the menu bar. Keep connect/disconnect/duplicate/delete accessible via sidebar context menu or toolbar buttons.

### 1.9 Fix terminal overflow (Issue #11) ✅
- **File:** `frontend/src/lib/terminal/Terminal.svelte` and `frontend/src/components/terminal/LocalTerminal.svelte`
- **Change:** Ensure `.terminal-container` has `overflow: hidden` and `position: relative`. Ensure the xterm.js viewport is properly constrained with `height: 100%`.

---

## Sprint 2: Terminal Improvements ✅

**Goal:** Fix terminal rendering, keyboard handling, and theme switching.

### 2.1 Terminal rendering optimization (Issue #10) ✅
- **File:** `frontend/src/lib/terminal/Terminal.svelte`
- **Changes:**
  - Use `requestAnimationFrame` batching for writes: queue incoming data and flush on animation frame
  - Replace manual base64 with `Uint8Array.from(atob(...), c => c.charCodeAt(0))` for faster decode
  - Consider using xterm.js `BufferedAddon` if available, or implement simple write batching:
    ```typescript
    let writeQueue: string[] = []
    let writeScheduled = false
    function scheduleWrite(data: string) {
      writeQueue.push(data)
      if (!writeScheduled) {
        writeScheduled = true
        requestAnimationFrame(flushWrites)
      }
    }
    function flushWrites() {
      const batch = writeQueue.join('')
      writeQueue = []
      writeScheduled = false
      terminal?.write(batch)
    }
    ```

### 2.2 Ctrl+Backspace and keyboard shortcuts (Issue #9) ✅
- **File:** `frontend/src/lib/terminal/Terminal.svelte`
- **Change:** Add xterm.js custom keybinding handler:
  ```typescript
  terminal.attachCustomKeyEventHandler((e) => {
    if (e.ctrlKey && e.key === 'Backspace') {
      // Send \x17 (Ctrl+W) which deletes last word in most shells
      terminal.write('\x17')
      return false
    }
    return true
  })
  ```
- Also add other common shortcuts: Ctrl+Delete (delete word forward), Home/End mapping.

### 2.3 Terminal theme switching (Issue #16) ✅
- **File:** `frontend/src/lib/terminal/Terminal.svelte`
- **Change:** Add a reactive `$effect` that watches `getTheme()` and calls `terminal.options.theme = newTheme` when it changes:
  ```typescript
  $effect(() => {
    const t = getTheme()
    if (terminal) {
      terminal.options.theme = t === 'light' ? lightTheme : darkTheme
    }
  })
  ```
- **File:** `frontend/src/components/terminal/LocalTerminal.svelte`
- **Change:** Same reactive theme effect.

### 2.4 Fix terminal overflow edge (Issue #11 - deeper fix) ✅
- **File:** `frontend/src/components/terminal/Terminal.svelte`
- **Change:** Ensure the `.terminal-wrapper` uses `display: flex; flex-direction: column` and `.terminal-container` uses `flex: 1; min-height: 0; overflow: hidden`. This ensures the xterm viewport doesn't grow beyond its container.

---

## Sprint 3: Tools Fixes ✅

**Goal:** Fix ports tool, caching, and add monitoring graphs.

### 3.1 Fix Ports tool freezing (Issue #8)
- **File:** `frontend/src/components/tools/PortViewer.svelte`
- **Changes:**
  - Make `refresh()` non-blocking: use `$effect` with async pattern properly
  - Add a loading spinner/indicator
  - Fix the `ss -tlnp` parsing to handle different output formats across distros:
    ```typescript
    function parsePorts(output: string): PortEntry[] {
      const lines = output.split('\n').filter(l => l.trim())
      // Skip header lines (ss output has header, netstat has header)
      // Parse based on detecting the format
      const entries: PortEntry[] = []
      for (const line of lines) {
        if (line.startsWith('Netid') || line.startsWith('Proto') || line.startsWith('Active')) continue
        // ... robust parsing
      }
      return entries
    }
    ```
  - Use a shorter timeout (5s instead of 15s)
  - Run the command asynchronously without blocking

### 3.2 Fix tool caching (Issue #6)
- **File:** `frontend/src/components/tools/SystemLoad.svelte`
  - No caching needed (monitoring is live) - but cache the initial "not running" state
- **File:** `frontend/src/components/tools/LogViewer.svelte`
  - Add cache for last loaded log path + content
- **File:** `frontend/src/components/tools/PortForwarding.svelte`
  - Add cache for active forwards list
- **File:** `frontend/src/components/tools/SearchPanel.svelte`
  - Add cache for last search results
- **File:** `frontend/src/lib/utils/toolCache.ts`
  - Add session-scoped cache invalidation when disconnecting (call `clearSessionCache(sessionId)` from AppShell on disconnect)

### 3.3 Enhanced monitoring graphs (Issue #7)
- **File:** `frontend/src/components/tools/SystemLoad.svelte`
- **Changes:**
  - Replace simple SVG sparklines with proper graph component:
    - Use canvas-based rendering for better performance
    - Add X-axis time labels, Y-axis percentage labels
    - Add tooltip on hover showing exact value at time point
    - Add min/max/avg summary stats
  - Add network I/O monitoring (parse `/proc/net/dev`)
  - Add disk I/O monitoring (parse `/proc/diskstats`)
  - Make the graph area larger and more readable

---

## Sprint 4: Split Terminal & New Terminal Button ✅

**Goal:** Implement working split terminals and new terminal button.

### 4.1 Add "New Terminal" button (Issue #5)
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Change:** Add a "+" button to the left of the terminal tab bar in the toolbar area. This button should call the existing `openLocalTerminal()` function or create a new SSH terminal for the active session.
- **File:** `frontend/src/components/terminal/TerminalHolder.svelte`
- **Change:** The `+$` button already exists - ensure it works correctly and is prominent enough.

### 4.2 Implement split terminal (Issue #12)
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Changes:**
  - When split mode is active, render TWO `TerminalHolder` components instead of one + placeholder
  - Track secondary tabs separately: `splitTabs: Tab[]` and `splitActiveTabId: string`
  - The secondary pane should have its own tab bar and terminal instances
  - On "Split Vertical/Horizontal" click:
    1. If no secondary terminal exists, prompt to create one (or auto-create a new terminal for the active session)
    2. If secondary terminals exist, show them

### 4.3 Split terminal resize (Issue #12b)
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Changes:**
  - Add mousedown/mousemove/mouseup handlers on `.split-divider`
  - Track drag position and update `flex: 0 0 X%` on the split panes
  - Minimum pane size: 20% of container
  - Store split ratio in state for persistence

---

## Sprint 5: Per-Session Workspace (Issue #1 - Major) ✅

**Goal:** Each session gets its own workspace with its own terminals, files view, and tools.

### 5.1 Design: Session Workspace Model
```
SessionWorkspace {
  sessionId: string
  tabs: Tab[]           // terminal tabs for this session
  activeTabId: string   // active terminal tab
  activeView: string    // 'terminal' | 'files' | 'tools'
  splitMode: ...
  splitTabs: Tab[]
}
```

### 5.2 Refactor AppShell state
- **File:** `frontend/src/components/layout/AppShell.svelte`
- **Changes:**
  - Replace flat `tabs`, `activeTabId`, `activeView`, `splitMode` with a `Map<string, SessionWorkspace>`
  - Add `workspaces: Map<string, SessionWorkspace>` state
  - When clicking a session in sidebar, switch to that session's workspace
  - When connecting a new session, create a new workspace
  - Persist workspace state (tabs, active view) with the session

### 5.3 Update TerminalHolder to be session-scoped
- **File:** `frontend/src/components/terminal/TerminalHolder.svelte`
- **Change:** Accept `sessionId` prop and scope all operations to it.

### 5.4 Update tools/files to be session-scoped
- The `ToolsPanel` and `FileBrowser` already receive `sessionId` - verify they properly scope data.

### 5.5 Update tab state persistence
- **File:** `crates/slopssh-core/src/tab_state.rs`
- **Change:** Extend `TabState` to store per-session workspace data.

---

## Sprint 6: Sidebar Groups & Folders (Issue #2) ✅

**Goal:** Add folder management UI to the sidebar.

### 6.1 Add folder creation UI
- **File:** `frontend/src/components/layout/Sidebar.svelte`
- **Changes:**
  - Add "New Folder" button next to "Import" and "+" buttons
  - Add inline folder name input on creation
  - Call `api.createFolder(name, parentId)` (already exists in backend)

### 6.2 Add drag-and-drop session organization
- Implement drag sessions into folders
- Use HTML5 drag-and-drop API (no external lib needed)

### 6.3 Add folder collapse/expand
- Track collapsed state per folder ID
- Toggle on folder click

### 6.4 Add "Move to folder" context menu
- Right-click on session shows "Move to folder" submenu
- Lists available folders

---

## Sprint 7: Update Checker & Version Fix ✅

**Goal:** Fix the update checker and Windows version issue.

### 7.1 Fix update checker field mismatch (Issue #13, Bug B8)
- **File:** `crates/slopssh-core/src/updater/github.rs`
- **Change:** Add `has_update` field to `UpdateInfo` that mirrors `is_newer`, OR:
- **File:** `crates/slopssh-tauri/src/commands/system_cmds.rs`
- **Change:** In `check_for_updates`, transform the response to include `has_update`:
  ```rust
  Ok(Some(info)) => Ok(serde_json::json!({
      "has_update": info.is_newer,
      "version": info.latest_version,
      "download_url": info.download_url,
      "release_notes": info.release_notes,
      "release_url": info.release_url,
  })),
  Ok(None) => Ok(serde_json::json!({"has_update": false})),
  ```
- **File:** `frontend/src/lib/types.ts`
- **Change:** Update `UpdateInfo` interface to match the actual response.

### 7.2 Fix Windows version showing 0.1 (Issue #17)
- **Investigation:** The `tauri.conf.json` has `version: "0.2.0"` which should be used. The issue may be:
  - NSIS installer reading version differently
  - `Cargo.toml` workspace version not being picked up
  - CI cache serving stale build
- **File:** `crates/slopssh-tauri/Cargo.toml`
- **Change:** Add explicit `version = "0.2.0"` (not `workspace = true`) to verify, or check if NSIS config needs explicit version.
- **File:** `.github/workflows/release.yml`
- **Change:** Verify the build step uses the correct version. Check if `--config` override resets version.
- **Action:** Check if there's a `nsis/installer.nsis` or similar file that hardcodes version.

---

## Sprint 8: Performance & Polish ✅

**Goal:** Final performance tuning and polish.

### 8.1 WebGL addon graceful fallback (Bug B5)
- **File:** `frontend/src/lib/terminal/Terminal.svelte`
- **Change:** If WebGL fails, try Canvas addon as fallback before giving up.

### 8.2 Remote exec timeout fix (Bug B7)
- **File:** `crates/slopssh-core/src/tools/remote_exec.rs`
- **Change:** The current timeout wraps each `channel.wait()` call individually. It should be a total deadline for the entire command execution:
  ```rust
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  loop {
      let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
      if remaining.is_zero() { return Err(SshError::Timeout); }
      let result = timeout(remaining, channel.wait()).await;
      // ...
  }
  ```

### 8.3 Port viewer robustness (Bug B6)
- **File:** `frontend/src/components/tools/PortViewer.svelte`
- **Change:** Improve parsing to handle `ss`, `netstat`, and various Linux distributions' output formats. Add fallback commands.

### 8.4 Final testing pass
- Run `npm run check` for TypeScript errors
- Run `cargo clippy --workspace` for Rust warnings
- Run `cargo test --workspace` for Rust tests
- Manual test all 17 issues
- Manual test all hidden bugs

---

## Execution Order

```
Sprint 1 (Quick Wins)     → 1-2 hours
Sprint 2 (Terminal)       → 2-3 hours
Sprint 3 (Tools)          → 2-3 hours
Sprint 4 (Split Terminal) → 3-4 hours
Sprint 5 (Per-Session)    → 4-6 hours (MAJOR REFACTOR)
Sprint 6 (Sidebar)        → 2-3 hours
Sprint 7 (Updates)        → 1-2 hours
Sprint 8 (Polish)         → 2-3 hours
─────────────────────────────────────
Total estimated:          → 17-26 hours
```

Sprint 5 is the most complex as it requires restructuring the core state management. It should be done carefully with incremental testing.
