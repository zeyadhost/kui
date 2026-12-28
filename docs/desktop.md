# Explore the PC desktop

Open **Start → Run** to enter a command. The examples here work without an account. For the Xbox controls and commands, see [Xbox 360](xbox360.md).

## Change the speed of a running task

Enter `/pulse`. The first review explains what the timer measures. Press **Right** to review the schedule. Press **Enter** to accept both changes or **Esc** to discard them.

Watch **Runs** for a few seconds. Choose **Pause** and approve it. The count should hold steady. Choose **Resume**, then **10 Hz**, approving each change. The time between runs should drop to about a fifth of the original interval.

**Stop** removes the schedule for this session. To repeat the example from scratch, reboot.

## Try another example

Open **Start → Examples**.

| Example | What to try |
| --- | --- |
| Hardware | Compare heap usage with the graph in System. |
| Theme | Preview Fjord. Press **Enter** to keep it or **Esc** to revert. |
| Plasma | Pause the animation, adjust the phase step and resume. |
| Synth | Approve the speaker request, then play a note. Audio needs a supported device. |
| Linux Text Tools | Enter text and choose a transformation to see the output. |
| Stopwatch | Keep the app and start the timer. |

In **Run**, enter `/widget memory` to add a memory reading to the taskbar. Use `/widget undo` to restore the previous widget.

## Reopen a window

Enter `/resume` in **Run** to reopen the last completed OpenUI window with your edits. This makes no new model request. **Save** pins a shortcut until you shut down.

The next completed window replaces the saved one. Keep private data out of form fields. Their values are stored unencrypted in `/home/.kui-openui/latest`. To keep the window across boots, [set up a persistent home](files.md).

## Open an application

- Press **F3** for [Terminal](terminal.md). Run `files -g` to open [Files](files.md).
- Choose **Start → GNU Emacs** for the graphical editor. Run `mg` for the terminal editor.
- Run `paint` to draw. Use the left button to paint, the right button to erase, **S** to save to `/home/sketch.ppm` and **Q** to quit.
- Run `openui3d` to take apart the [desk fan](openui-3d.md).

## Check the clock

Open **System → Clock**. Leave **RTC is UTC** selected if the firmware clock shows UTC. Select **RTC is local** if it stores local time. The offset buttons change the desktop time until reboot and leave the firmware clock alone.

For a persistent setting, add `utc-offset=+2` to the Limine entry’s `cmdline:` for a UTC clock and a desktop two hours ahead. With local-time firmware use `rtc=local utc-offset=+2` instead. The default is `rtc=utc utc-offset=+00:00`. Signed offsets range from `-12:00` to `+14:00`, including `-03:30` and `+05:45`. Adjust manually for daylight saving. Invalid clock arguments reset both settings to UTC.

## Read boot messages

The console scrolls as messages arrive. From the desktop, press **F1** to see the newest boot messages. **Up** and **Down** move a page at a time while history is open. **Page Up** and **Page Down** also work. **Home** and **End** jump to the oldest and newest retained rows. **Esc** returns to the desktop.

## Play DOOM shareware

Choose **Start → Apps → DOOM shareware** or type `doom` in an idle Terminal. Press **Esc**, choose **New Game → Knee-Deep in the Dead**, then select a difficulty.

Quit through the menu or press **F10** and **Y** to return to Terminal. **Ctrl+C** stops the process immediately.

| Input | Action |
|---|---|
| Arrow keys | Move forward/back and turn |
| Ctrl | Fire |
| Space | Open doors, use switches or restart after death |
| Shift | Run while moving |
| Alt + Left/Right, or `,` / `.` | Strafe |
| 1–7 | Select weapon |
| Tab | Automap |
| Esc / Enter / Backspace | Menu open, select and back |
| F10, then Y | Quit |
| Mouse motion over the focused game client | Turn horizontally, move forward/back vertically |
| Left / right / middle mouse button | Fire / strafe modifier / move forward |

Keep the pointer inside the game window. Sound effects need an HD Audio device, available with [`make demo`](build.md). The game also works without audio.
