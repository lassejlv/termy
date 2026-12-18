# macOS permissions: manual check

Programs run in Termy ask for macOS privacy permissions the way they do in Ghostty and iTerm2. The prompt names **Termy**, and a grant to Termy applies to programs in every pane and window. CI checks the parts a machine can see on every prerelease run (`scripts/check-macos-app.sh`): the usage strings, the entitlements on every executable, the signature's designated requirement, and that the session host is the responsible process for its panes. Only a person can click a prompt, so check the rest by hand on a real Mac after installing a new build.

## Before you start

1. Install the build in /Applications and open it once from there.
2. A session host started by an older Termy keeps running across updates and keeps the old behaviour. Save your work in every session, quit Termy (⌘Q), run `/Applications/Termy.app/Contents/MacOS/termy ctl shutdown` from Terminal.app (this ends every Termy session), then reopen Termy.
3. Open the remaining steps in a new Termy window.

## 1. Microphone prompt

Run (needs the Xcode command line tools: `xcode-select --install`):

```sh
swift -e 'import AVFoundation; let done = DispatchSemaphore(value: 0); AVCaptureDevice.requestAccess(for: .audio) { print("microphone allowed:", $0); done.signal() }; done.wait()'
```

**Expected:** a prompt says "**Termy** would like to access the microphone." and shows "A program running in Termy wants to use the microphone." Click Allow and the command prints `microphone allowed: true`; running it again prints that without asking. **System Settings → Privacy & Security → Microphone** now lists Termy, switched on.

**Wrong:** the prompt names another app (Ghostty, Terminal, swift), or no prompt appears and the command prints `microphone allowed: false`.

## 2. Documents folder

Run:

```sh
ls ~/Documents
```

**Expected:** the first time, a prompt says "**Termy** would like to access files in your Documents folder." and shows "A program running in Termy wants to access files in your Documents folder." After you click Allow, the listing prints, and running the command again doesn't prompt. **Privacy & Security → Files & Folders → Termy → Documents Folder** is switched on. If Termy already has Full Disk Access, no prompt appears and the listing prints straight away.

**Wrong:** `ls: Documents: Operation not permitted` with no prompt, or a prompt naming another app.

## 3. Full Disk Access

1. Run `ls ~/Library/Mail`. **Expected before the grant:** `ls: Mail: Operation not permitted`, and no prompt appears (macOS never prompts for Full Disk Access).
2. Open **System Settings → Privacy & Security → Full Disk Access** and switch on Termy. If Termy isn't listed, click **+** and pick /Applications/Termy.app.
3. Quit Termy (⌘Q), run `/Applications/Termy.app/Contents/MacOS/termy ctl shutdown` from Terminal.app, and reopen Termy, because a running process keeps its old access.
4. Run `ls ~/Library/Mail` again. **Expected:** the mailbox folders (such as `V10`) print. Split the pane (or open a new tab), run it there, and expect the same result.

**Wrong:** "Operation not permitted" after the grant and restart, which would mean the grant doesn't reach the panes.

## After the next update

Once the following build installs through **Restart to Update**, restart the host as in "Before you start" and run `ls ~/Library/Mail` again. It should still work without granting again, and the microphone should still be allowed: grants follow the Developer ID requirement, not the exact build.
