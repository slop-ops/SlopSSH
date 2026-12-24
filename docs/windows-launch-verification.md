# Windows installer and Explorer launch verification

Use a disposable Windows 11 desktop session and save each build's installer hash and desktop build number. Test MSI and NSIS independently. Use a fresh profile for each installer and keep the original 0.5.2 record separate from the candidate records.

## Capture

1. Install the selected build under the test account. Check that the account has no Git Bash or installed WSL distribution and that SHELL is unset in its Explorer environment. Keep the existing Windows PowerShell or Command Prompt available.
2. Run the collector from a **separate PowerShell window**. It clears SHELL for its Explorer launcher, samples visible console windows, and records the process IDs and parent IDs it observes. Pick an output path that does not exist.

   ```powershell
   .\scripts\record-windows-launch.ps1 -Executable 'C:\Program Files\SlopSSH\SlopSSH.exe' -Installer msi -Build candidate -Scenario clean -OutputPath .\msi-candidate-clean-01.json
   ```

3. In the clean case, open the first local terminal and type a harmless command to prove the prompt accepts input. Record the displayed prompt and the process that owns the shell.
4. Save a workspace with a local tab, exit through the SlopSSH tray menu, and repeat with the restored scenario. For the fonts scenario, open **Settings → Terminal** while the collector is running. Repeat the clean candidate launch ten times for each installer.
5. On each candidate confirm normal local shell input, resize, exit status, close, and 100 repeated ConPTY launch and close cycles. The Rust suite includes the resize and input check, the repeated close test, and a descendant cleanup test. Compare with observations from the installed build.

## Read the evidence

Match each new visible console window's owner ID to the process samples and inspect the parent chain. A ConPTY engine may run a console-host process without a visible console window. The user-reported problem concerns additional visible windows. Record owners that disappear between samples as unresolved and reproduce with a screen recording or process monitor.

The collector samples visible console windows around every 25 ms except during process snapshots, and it records process names and IDs without command lines or window titles. A brief flash can fall between samples. Record a screen capture of each failing scenario and keep personal information out of any shared evidence. Preserve the collector JSON with the installer hash and the manual prompt and resize observations.
