"""The window as a user reaches it: real clicks and keys through X, and the DOM
and the files the shells write to see what happened."""

import json
from pathlib import Path
import subprocess
import sys
import time

import harness

CLIPBOARD = str(Path(__file__).with_name("clipboard.py"))

RECT = """const [css, text] = arguments;
const found = [...document.querySelectorAll(css)].find((e) =>
  e.getClientRects().length && (!text || e.textContent.trim().includes(text)));
if (!found) return null;
const r = found.getBoundingClientRect();
return [r.x + r.width / 2, r.y + r.height / 2];"""


class UI:
    def __init__(self, env, app):
        self.env, self.app, self.x = env, app, env.x
        window = harness.wait_until(self.x.main_window, message="application window")
        harness.wait_until(lambda: self.js("return !!document.querySelector('.app-shell')"),
                           message="application shell")
        # The native menu bar is above the web view.
        self.menu_height = window[2][3] - self.js("return innerHeight")

    def js(self, script, *args):
        return self.app.js(script, *args)

    def wait(self, script, *args, message="page condition", timeout=15):
        return harness.wait_until(lambda: self.js(script, *args), timeout=timeout, message=message)

    def position(self, css, text=None, timeout=15):
        return self.wait(RECT, css, text, message=f"{css} {text or ''}", timeout=timeout)

    def click(self, css, text=None, button=1, double=False):
        x, y = self.position(css, text)
        self.x.click(x, y + self.menu_height, button)
        if double:
            time.sleep(0.08)
            self.x.click(x, y + self.menu_height, button)
        time.sleep(0.3)

    def key(self, name, *modifiers, pause=0.4):
        self.x.key(name, *modifiers)
        time.sleep(pause)

    def chord(self, name, pause=0.4):
        """Ctrl+Shift+name, the application's shortcut layer."""
        self.key(name, "Control_L", "Shift_L", pause=pause)

    def terminal_ready(self):
        self.wait("return document.activeElement?.className === 'xterm-helper-textarea'",
                  message="terminal focus")
        time.sleep(0.3)

    def run(self, command, result=None, timeout=15):
        """Types a command into the focused terminal. With `result`, waits for that
        file to be written and returns its content."""
        self.terminal_ready()
        if result:
            result.unlink(missing_ok=True)
            command = f"{command} > {result}.tmp 2>&1; mv {result}.tmp {result}"
        self.x.type(command + "\n")
        if not result:
            time.sleep(0.5)
            return None
        harness.wait_until(result.exists, timeout=timeout, message=f"output of {command!r}")
        return result.read_text().strip()

    def fill(self, label, text):
        """Types into the dialog field with this label."""
        self.wait("""const found = [...document.querySelectorAll('dialog[open] label, [role=dialog] label')]
            .find((l) => l.textContent.trim().startsWith(arguments[0]));
            if (!found?.control) return false;
            const field = found.control;
            field.focus();
            field.value = '';
            field.dispatchEvent(new Event('input', {bubbles: true}));
            return true;""", label, message=f"field {label}")
        self.x.type(text)
        self.wait("return document.activeElement.value === arguments[0]", text,
                  message=f"value of {label}")

    def set_input(self, css, text):
        self.click(css)
        self.js("""const field = document.querySelector(arguments[0]);
            field.value = ''; field.dispatchEvent(new Event('input', {bubbles: true}));""", css)
        self.x.type(text)
        self.wait("return document.activeElement.value === arguments[0]", text, message=css)

    def command(self, title):
        """Runs a command from the palette."""
        self.chord("p")
        self.wait("return document.activeElement?.getAttribute('role') === 'combobox'",
                  message="command palette")
        self.x.type(title)
        time.sleep(0.5)
        self.key("Return")

    def screen_text(self):
        """The focused terminal's whole buffer, through select all and copy."""
        self.command("select all")
        self.chord("c")
        text = clipboard_read()
        # Selecting is not left on: it would swallow the next paste check.
        self.x.click(*self.center(".pane[data-focused] .xterm-screen, .terminal-panel.active .xterm-screen"))
        return text

    def center(self, css):
        x, y = self.position(css)
        return x, y + self.menu_height

    def shot(self, name):
        self.x.screenshot(self.env.work / f"{name}.png")

    def text(self, css="body"):
        return self.js("return document.querySelector(arguments[0])?.innerText ?? ''", css)

    def dialog(self):
        return self.js("""return [...document.querySelectorAll('dialog[open], [role=dialog], [role=alertdialog]')]
            .filter((e) => e.getClientRects().length).map((e) => e.innerText).join('\\n')""")


def clipboard_read():
    return subprocess.run([sys.executable, "-B", CLIPBOARD, "get"], capture_output=True,
                          text=True, timeout=10, check=True).stdout


class Clipboard:
    """Another application with something on the clipboard, until closed."""

    def __init__(self, text):
        self.process = subprocess.Popen([sys.executable, "-B", CLIPBOARD, "set", text],
                                        stdout=subprocess.PIPE, text=True)
        if self.process.stdout.readline().strip() != "ready":
            raise RuntimeError("could not own the clipboard")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait()


def start(env, extra_env=None):
    return UI(env, env.app(extra_env))


def workspace_file(env):
    import os
    return Path(os.environ["XDG_CONFIG_HOME"]) / "slopssh/workspace.json"


def saved_workspace(env):
    return json.loads(workspace_file(env).read_text())
