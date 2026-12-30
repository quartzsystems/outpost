# HANDOFF R2A: typing, Block Guest Input and viewer adjustments

R2 finished the viewer's panels and version 0.1.0 was released. The user then
used the viewer between two real computers for the first time and found two
faults and asked for five changes. R2A fixes the faults first and then makes
the changes. It adds no new feature area.

`docs/M0.md` to `docs/M4.md`, `docs/R0.md` to `docs/R2.md` (each with its "What
changed" section and the reports) and `CLAUDE.md` describe the repository as it
stands. Everything in them still holds unless this handoff says otherwise. This
handoff was written against `main` at `73e55f7`.

Where the user showed another product as the model, only the arrangement
matters: copy no colors, icons or wording from any other product, and do not
name one.

## 1. Goal

In this order:

1. **Fault: typing in the viewer does not reach the device.** The mouse does.
2. **Fault: Block Guest Input does not block.** With it on, the device's own
   mouse still moved the pointer and clicked.
3. **Hover opens panels:** a toolbar icon opens its panel when the pointer is
   over it.
4. **View panel:** Full Screen and Statistics sit to the right of Share My
   Desktop.
5. **Transfer progress** is visible without opening the File Transfer panel.
6. **Drop to place:** a file dragged onto the picture goes to the desktop or the
   folder it was dropped on, without the folder window.

## 2. Working rules

All rules of `CLAUDE.md` apply, in particular:

- **Git.** You are free to commit and push. One line per commit message, short but
  specific about what changed; never a body or description, no trailers, no
  `Co-Authored-By`, no "Generated with", no emoji. Commit only as the configured git
  identity and never add yourself in any form. Never pass `--author`, set
  `GIT_AUTHOR_*` or `GIT_COMMITTER_*`, or touch `git config user.*`. Never
  force-push or rewrite history. Commit only when `just check` passes. Push to
  `origin` on `main`.
- License header on every source file. Dependencies only through `cargo add` /
  `bun add`, and only under licenses `deny.toml` allows. Copy no code from
  RustDesk or any other AGPL or GPL project.
- `rmm` and `remote` never depend on each other. `outpost-agent` takes no part in
  a session.
- Two-factor is asked at sign-in only. Add no other prompt or requirement.
- Do not use the names "ConnectWise", "ScreenConnect", "IT Glue" or "Kaseya".
- No new keys are needed from the user. Never read or ask for the private signing
  keys.
- Everything new travels inside the session's encrypted channel, as R2's
  section 3 says. The server learns nothing new except what section 9 lists.
- If a decision here turns out to be wrong for a concrete reason, stop and say so
  instead of working around it.

## 3. What is known about the two faults

**Neither cause is confirmed.** What follows was read from the code, not run.
Treat it as where to look first, not as the answer. For each fault: reproduce
it, find where it stops, fix that, and write what the cause really was into
"What changed while building".

The user's setup: the viewer on a Windows desktop PC, the device a Windows
laptop, through their own server. Until now every session was built and measured
with viewer and device on one computer, where real typing cannot be tried by
hand. The user said of typing: "I never tested it before so it likely never
worked". So do not assume either thing ever worked between two computers.

### 3.1 Typing

The path of a key today:

1. `platform/window` `windows/keyboard.rs`: a low-level keyboard hook on its own
   thread. A key is the device's only while `taken` is set **and**
   `GetForegroundWindow()` equals the pane's window handle.
2. `viewer/outpost-viewer` `app.rs` `keys()` sets `taken` only when the session
   is joined, input is not suspended, the keyboard was not freed with
   Ctrl+Alt+Shift+Q (`keys_freed`, cleared by a click on the picture), and
   nothing is being asked (`files.is_modal()`, a credentials form, `asking`).
   The mouse ignores the last two groups of conditions, which fits "mouse works,
   typing does not".
3. `Happened::Key` becomes `KeyChanged { display, scan_code, extended, down, tag }`.
4. On the device the helper's actor thread injects it with `SendInput`
   (`platform/input` `windows.rs`, `Act::Key`).

Things to check, none of them confirmed:

- Whether `keys()` is called at every moment its conditions change. If a
  condition becomes true after the last call, `taken` stays false for good.
- Whether a transfer question or the folder window can be left behind unseen
  (`asked` not empty, `browser` set) so that keys stay local.
- Whether the window handle the hook compares with is the one Windows reports
  as the foreground window, also for popped-out monitors and in full screen.
- Whether the hook thread is alive and the hook installed at the time (Windows
  removes a low-level hook silently when its thread answers too slowly).
- The hook does not look at `LLKHF_INJECTED`. On one computer, keys the device
  injects come back through the viewer's hook. Decide what is right and test it.
- On the device: whether `KeyChanged` arrives, whether `SendInput` reports the
  keys as taken, and whether the helper is on the desktop that has the focus.

**Make it findable first.** Add logging at debug level for one key's whole way:
hook saw it and why it was or was not taken, viewer sent it, device received
it, `SendInput` returned what. Never log which key it was, at any level: only
that there was one, its direction and the tag. Passwords travel this way.
Statistics in the viewer gains two counts, keys sent and keys the device
confirmed, so that the user can see on which side it stops.

**Say so when keys are not the device's.** Whenever the session is joined and
the pointer is on the picture but keys would stay local, the viewer shows why
in one short line (for example "Typing is paused while a question is open" or
"Click the picture to type on the device"). Today only the freed case says
anything, once.

### 3.2 Block Guest Input

`platform/input` `windows.rs`: `block()` calls `BlockInput`. `is_blocked()`
finds out whether the block still holds by calling `BlockInput(1)` again and,
if that succeeds, `BlockInput(0)`. `Switches::look` asks this several times a
second while the switch is on. That relies on Windows refusing a second block
from the same thread. If Windows accepts it, the check itself lifts the block
a moment after it was set. Other candidates: the actor thread that set the
block ends or the helper is replaced (Windows lifts a block when the thread
that set it exits); `BlockInput` returns success on a desktop where it has no
effect.

Required behavior, unchanged from R1's section on switches:

- While the switch is on, the device's own keyboard, mouse, touchpad and touch
  screen do nothing. The technician's input still works.
- Ctrl+Alt+Del at the device always ends it (Windows does that) and the switch
  then shows off.
- It ends with the session, however the session ends, and is never left on.

Whatever tells the viewer that the block has ended must not itself change the
block. If no reliable way exists to notice it, say so and stop; do not ship a
check that can lift it.

The switch may only show on when the device has confirmed the block. If the
device cannot block, the switch stays off and says why.

## 4. Hover opens panels

- Moving the pointer onto a toolbar icon opens its panel. All six icons (View,
  Essentials, File Transfer, Capture, Sound, Information) open panels and none
  acts by itself, so hovering can set nothing off.
- The panel stays open while the pointer is over the icon or the panel, and
  closes about 300 ms after it has left both. Moving from one icon to the next
  switches panels at once, without the delay.
- A click on an icon still works and pins the panel: it then stays until
  another click on the icon, a click on the picture, or Esc, as today. This
  keeps the toolbar usable without a mouse.
- A panel with something unfolded in it or a field being typed into (zoom
  value, a credentials form) does not close by the pointer leaving.
- Tiles inside panels still need a click. Nothing inside a panel acts on hover.
- While a mouse button is held on the picture (a drag on the device), passing
  over the toolbar opens nothing.

## 5. View panel

Full Screen and Statistics move out of their own row at the bottom and sit in
the same row as Share My Desktop, to its right, in the order Share My Desktop,
Full Screen, Statistics. What Share My Desktop unfolds stays under that row.
The panel-width test of R2 must still pass.

## 6. Transfer progress

A small card at the bottom right of the picture, in the look of the notices,
whenever at least one transfer is running or has just ended:

- One line per running transfer: name (file, or folder with its count),
  direction, a bar, percent, speed, time left. More than three: the first three
  and "and N more".
- Overall bar on top when there is more than one.
- A finished transfer shows "Done" for 4 seconds, a failed one shows its reason
  until dismissed. The card goes when it is empty.
- A click on the card opens the File Transfer panel on Transfers. Each line has
  Cancel.
- The card takes no keyboard focus and does not count as "asking": typing to
  the device goes on while it shows.
- With popped-out monitors it shows in the main window only.

The bars in the File Transfer panel stay as they are and show the same numbers.

## 7. Drop to place

Today a drop onto the picture opens the "Send to a folder" window. New:

1. The viewer sends the drop's point (display and position, as for a click) and
   asks the device what is there, before sending any file.
2. The helper, in the logon session being looked at, answers one of:
   - **Desktop:** the point is on the desktop itself or on a desktop icon that
     is not a folder. Target: that user's Desktop folder.
   - **Folder:** the point is on a File Explorer window showing a real file
     system folder, or on a folder's icon on the desktop or in such a window.
     Target: that folder.
   - **Nowhere:** anything else (another program's window, the taskbar, the
     Start menu, a virtual place such as This PC, a library, a search result, a
     zip file, the lock or sign-in screen).
3. Desktop or Folder: the transfer starts at once with no window, and the
   progress card of section 6 names where it goes ("to Desktop", "to
   C:\Users\…\Reports"). Nowhere: the "Send to a folder" window opens as
   today.

Rules:

- The helper only says where; the service still writes the files, as R2 built
  it. The answer carries the folder's path and nothing else about the window.
- A file that already exists there is asked about exactly as today. That
  question is the one window that may still appear.
- If the device does not answer within 1 second, treat it as Nowhere.
- Several files and folders dropped together go to the one target.
- The record of the session lists the target folder as for any transfer.
- Send Files and Send Folder in the panel keep the folder window.
- Find the folder through the shell's own interfaces for open Explorer windows
  and items; do not read window titles. If a reliable answer for a kind of
  window is not possible, answer Nowhere for it.
- Nothing is dropped *into* a program on the device. This is a file transfer to
  a folder, not drag and drop between computers.

## 8. Tests

- **Typing, on CI's installed agent with the real window** (R2 added that
  run): a test that puts keys into the viewer the way a keyboard does and reads
  them from a text field on the device. If viewer and device on one runner make
  that impossible because of the hook, test each half against a recorded
  middle, and say so. Cover: after a panel was opened and closed, after a
  transfer question was answered, after a drop, in full screen, in a popped-out
  monitor, after a reconnect.
- **Block Guest Input:** a test that proves a block set stays set across at
  least 5 seconds of `look` calls, and that the check never calls anything that
  changes the block. Real input devices cannot be tested on CI; say so.
- Hover: opens, switches, closes after the delay, pinned by click, not while a
  button is held.
- Progress card: one, several, more than three, done, failed, cancel.
- Drop targets: desktop, desktop folder icon, Explorer window, each kind of
  Nowhere, no answer in time, existing file.
- R2's measurements must not get worse: frame rate and delay beside a transfer,
  viewer memory.

## 9. What the server learns

Nothing new. A dropped transfer is recorded like any other transfer of R2.

## 10. Order of work and commit points

1. Logging and the two counts for keys. Reproduce the typing fault, or show
   with logs on a session between two computers where it stops.
2. Fix typing. The line that says why keys are local.
3. Reproduce and fix Block Guest Input.
4. Hover.
5. View panel row.
6. Progress card.
7. Drop to place.
8. `docs/R2A.md`: this handoff with "What changed while building" and a short
   "Report" (the real cause of each fault, and what the user must check).
9. Release 0.1.1 by the steps in `docs/releasing.md`, so that the user's
   installed agents and viewer update themselves.

If step 1 cannot reproduce the typing fault on one computer, still do steps 1
and 2's logging and counts, release, and ask the user for the viewer's and the
device's logs from a session. Do not guess a fix into a release without
evidence.

## 11. Acceptance

By the user, viewer on one computer and device on another:

1. Typing in Notepad and in a browser's search box on the device works: letters,
   Enter, Backspace, arrows, Ctrl+C / Ctrl+V, Alt+Tab, the Windows key.
2. It still works after: opening and closing each panel, a file transfer, a
   drop, full screen on and off, popping a monitor out, a reconnect.
3. Block Guest Input on: the device's own keyboard, touchpad and mouse do
   nothing for a full minute while the technician can still type and click.
   Ctrl+Alt+Del at the device ends it and the switch shows off. Ending the
   session ends it.
4. Each toolbar icon opens on hover and closes after the pointer leaves.
5. Full Screen and Statistics are right of Share My Desktop.
6. A transfer shows the progress card without opening the panel.
7. A file dropped on the device's desktop lands on its Desktop; dropped on an
   open folder window lands in that folder; dropped on another program opens
   the folder window.

## 12. Out of scope

Everything in the web UI (table views, search, device page, inventory, Policies
& Packages, uninstalling an agent from the web UI): that is the next handoff.
macOS and Linux, the Communicator policy, chat, recording, code signing.

## 13. Assumptions (flag if wrong)

- The hover delay of 300 ms, and that a click pins a panel.
- The progress card sits at the bottom right and shows in the main window only.
- A drop on a folder's icon counts as that folder; a drop on any other icon on
  the desktop counts as the Desktop.
- Dropping on the lock or sign-in screen opens the folder window.
- The fixes go out as version 0.1.1.

## 14. What changed while building

- **There is no release yet.** Step 9 waits until the user says so. Until then the entries stay
  under `Unreleased` in `CHANGELOG.md`, and installed agents and viewers do not update themselves.
- **Each key and mouse block is now held twice.** Windows' own block stays, and beside it
  the helper drops whatever the technician has not sent. See the report for why.
- **Looking whether a block still holds changes nothing:** another thread moves the mouse by one
  pixel, ten times a second. While Windows blocks the input, it drops that before the helper's
  hook sees it. Once the hook sees it, the block is gone, and the hook drops it, so the pointer
  never moves. Two other ways were built first and were wrong, which CI's tests found before
  anything was released: Windows shows a hook even the keys it blocks, and `SendInput` does not
  report that it was refused, although its documentation says so.
- **Keys that programs on the technician's computer make are passed on** like any others
  (`LLKHF_INJECTED`), so that password managers and on-screen keyboards work. Only what Outpost
  itself types carries a mark and is left alone, so that a session on one computer does not
  go around in circles.
- **A click on an icon whose panel is already open by hovering pins it** instead of closing it.
- **Esc closes a panel and is not sent to the device.** Without an open panel it goes there as before.
- **Explorer is only asked from a thread of the kind it answers.** Otherwise it does not say
  which window a folder is shown in, and every drop would have counted as Nowhere.
- **A folder on a network drive counts as Nowhere.** The service writes the files as the system
  account, which does not have the drives of whoever is signed in.
- **A drop on an item counts only if it is certain which one it is:** the one at the place that
  Explorer gives, if it also has the name that is shown there, or else the only one of that name among the
  first 1,000. Otherwise it is Nowhere and the folder is asked for.
- **A click could get lost** right after a panel closed or the pointer came from another window, a fault
  that was there before: where the pointer was, was decided when the window was last drawn. It is
  now decided when the click is made.
- **A file could fail after a lost connection,** a fault that R2 had: whoever was sending it before
  could still slip one piece into the new connection, and the other side then took the file for
  broken and said that it had failed. A test in CI failed once because of it. Each start of a transfer now has a turn
  of its own, and nobody with an older one sends any more.
- **The viewer has a new option, `--drop FILE`,** for tests: it takes the file as if it had been
  dropped on the middle of the picture. A test cannot drag anything out of a folder.
- **Steps 4 to 7 are one commit,** not four: they change the same places of the viewer.
- **The device's log says why a drop goes nowhere,** each time, but not which folder it was.
- **Tests that take the mouse run one at a time,** and CI's Windows 11 runner first closes the window in
  which Windows asks for an account. Both had made tests fail for reasons of their own.

## 15. Report

### Why typing did nothing

**Proven.** The viewer's window library asks Windows for raw keyboard input by itself. While a
program does that and is in front, Windows does not call that same program's keyboard hook, and the
hook is how keys reach the device. So it never worked, on any computer. The mouse does not come
through a hook, which is why it did. The viewer now asks for no raw input. A test on CI holds both
halves side by side: with raw input the hook gets no key, without it all of them.

None of the suspicions of section 3.1 was the cause, but a second fault was found on the way: when a
transfer ended while its question about an existing file was still open, keys stayed local. Whether
keys are the device's is now decided in one place, each time anything has happened.

### Why Block Guest Input did not block

**Likely, not proven.** The suspicion of section 3.2 is refuted: Windows does refuse a second block
from the same thread, and on CI's runners a block that was looked after the old way held for 6
seconds. What remains is what `BlockInput` does not cover.
[Others report](https://www.autoitscript.com/forum/topic/210499-unable-to-block-users-from-interaction-using-mouse-with-blockinput-option-from-laptop-mousepadinspiron-14-5410-2-in-1-moved)
that on a laptop the touchpad goes on working under it, and the device here is a laptop. No such
touchpad was at hand to see it.

The second layer drops input of any mouse, touchpad or keyboard that reaches Windows as such. Two
things are open until they were tried on the laptop:

- **The touchpad.** If the pointer still moves with the switch on, the cause is another one. The
  device's log then says whether its own input was seen: look for "somebody uses this device's own
  keyboard or mouse: it is stopped" in `C:\ProgramData\Outpost`, and send it.
- **A touch screen.** Hooks do not see fingers as such, so for them there is only Windows' own block.
  CI has no touch screen, and what it does with made-up touches says nothing about real ones.

### What tests show and what they cannot

- **Typing** is tested on CI with the viewer's real window, on Windows Server 2025: with a panel
  open and after it closed, in a popped-out monitor, after a lost connection, in full screen, after a
  drop and after a question about an existing file was answered. The keys are read from what the device
  was told to press, not from a text field: on one computer, whatever the device typed would go into
  the viewer's own window. That typed keys reach a text field is a test of its own.
- **Drops** are tested on both Windows versions with File Explorer itself: the desktop, a folder on it, an
  open folder's window, a folder and an archive in it, This PC, the taskbar and another program. Three of them
  are also asked by the system account, as which the helper runs on a device. With the installed agent, on
  Windows Server 2025, a file dropped onto an open folder's window arrives in that folder. No test drags
  with a mouse from one computer to the other.
- **The viewer's memory** was 83 MB at most in its window on CI, where 400 MB are allowed.
- **Block Guest Input** stayed set through 6 seconds of looking, on Windows Server 2025 and on
  Windows 11, while the technician's input worked and others' did not. That it was lifted is noticed
  within a second. CI has no mouse, touchpad or touch screen of its own: other threads play the
  person at the device, and `BlockInput(0)` plays Ctrl+Alt+Del.

### R2's measurements again

`just measure-files` with a file of 2 GB, on 30 December 2026 on the computer of the reports before.
The version before R2A and this one ran in turns, three times each; these are the medians of the
three.

| | Before: total delay | Now: total delay |
|---|---|---|
| No transfer | 0.94 / 1.51 ms | 0.94 / 1.59 ms |
| 2 GB to the device | 2.44 / 3.40 ms | 2.25 / 3.14 ms |
| 2 GB from it | 2.41 / 3.13 ms | 2.77 / 3.51 ms |

Pictures stayed at 60 a second in every run. The differences are within what one version varies by
itself. Now and then a large file took far longer, down to 36 MB/s, with the old version as well as
with the new one; why was not looked into.

### What only the user can check

On two computers, once there is a release. CI has shown the parts, but not a person at each end.

1. **Typing** in Notepad and in a browser's search box: letters, Enter, Backspace, the arrows,
   Ctrl+C and Ctrl+V, Alt+Tab, the Windows key. Again after each panel was opened and closed, after a transfer,
   a drop, full screen on and off, popping out a monitor, and a reconnect.
2. **Block Guest Input** on for a full minute: the device's keyboard, touchpad, mouse and, if it has one,
   touch screen do nothing, and the technician still works. Ctrl+Alt+Del on the device ends it and the switch
   shows that it is off. Ending the session ends it as well.
3. **Hover:** an icon opens its panel when the pointer rests on it, and it closes after the pointer left.
4. **View:** Full Screen and Statistics are to the right of Share My Desktop.
5. **Transfers:** the card shows how far one is, with the File Transfer panel closed.
6. **Drops** on the desktop, on an open folder's window, and on another program, which opens the
   folder window.

If keys still do not arrive, both ends' logs are needed. `docs/INSTALL.md` says how to switch them on and
where they are. They say that there was a key, never which.

These were assumptions of section 13 and are easy to change: the 300 ms before a panel opens, and that a
click pins it; the card at the bottom right, in the main window only; a drop on a folder's icon goes into that
folder, on any other icon to the desktop; on the lock screen the folder window opens.
