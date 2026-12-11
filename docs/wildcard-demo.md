# Wildcard demo

The Wildcard criteria are originality, a real demo, and audience reaction. Start
with an action the audience can see and repeat. [Burn The Chat rules](https://www.burnthechat.com/#panel-rules)

## 1. Run a Linux binary from a generated native panel

**Opening shot.** Show the same ELF running in a Linux terminal and through a kui
button. Give it new input with the bridge already stopped. The panel displays the
new PID, command, exit code, and stdout. Then show the prompt and **Keep** that put
it there.

```sh
make iso
printf '%s' 'kui runs real linux programs' | build/iso_root/boot/linux-text.elf uppercase
```

1. Run kui with a live gateway and ask “Make a Linux text panel with Uppercase and Word count.”
2. Show the returned `DesktopApp("linux-tool", ...)` statement beside the preview and choose **Keep**.
3. Stop the host bridge while QEMU stays open. Enter `kui runs real linux programs`, then click **Uppercase** and **Count words**. Use a second phrase suggested by a viewer.
4. Boot from the same desktop state disk with `./scripts/run.sh --no-bridge`. Open the installed panel from **Start → Apps** and try another input.

The terminal command and kui use the same file from the ISO build. For a local
rehearsal, `/linux tools` under `make demo` supplies a canned OpenUI reply.

## 2. Crash a process and restart the desktop around it

Open the protected Stopwatch beside Event Recorder. Click **Test crash** to
trigger a Ring 3 invalid opcode. Event Recorder highlights the fault and recovery
as kui starts a new PID from the last elapsed-time report. Press **F5** and reopen
both windows to show that the process and event history survived the shell
restart. Install the recovery rule before cutting the bridge.

## 3. Build a live kernel scope

A follow-on demo could feed timer ticks and Ethernet packet counts to a
generated KuiVm canvas. Put the driver's counter next to the trace so the
audience can correlate traffic with the display. Add a visible fuel-limit
result before presenting this as a demo.

Gemini 4 Neon contributed the ordering and staging of these demos.
