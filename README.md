<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

kui is an experimental x86-64 Rust kernel. It renders OpenUI Lang directly in a framebuffer desktop and can keep generated tools on the desktop state disk.

Download the bootable ISO from [GitHub Releases](https://github.com/zeyadhost/kui/releases). Limine offers the default Compact desktop and a Classic entry.

## Run from source

Install Rust, QEMU, xorriso, Python 3, GNU binutils, and a C compiler. OVMF is optional for UEFI.

```sh
rustup target add x86_64-unknown-none
make demo
```

Press **F3** or choose **Start → Terminal** for the native shell. Try `ls /bin`, `echo "hello kui" | uppercase`, or `sleep 30 &` followed by `jobs` and `fg PID`. Ctrl+C stops the foreground job. Type `help` for more commands. The shell runs as a separate Ring-3 executable, `/bin/sh`. It works without the bridge.

For file viewers, run `python3 scripts/make-data.py build/data.iso` once, then `KUI_DATA_DISK=build/data.iso make demo`. Choose **Start → Open file...**, select a file and approve the read-only grant. Reuse the same image with `KUI_DATA_DISK=build/data.iso ./scripts/run.sh --no-bridge` and reopen the viewer from **Start → Apps**. Regenerating the image changes its identity.

In Terminal, try `cat /data/server.log | words`, `lines < /data/metrics.csv > /tmp/count`, then `cat /tmp/count`. Redirection writes only to the session’s RAM directory. Closing Terminal ends its jobs and clears that directory. To run a trusted static x86-64 ELF from the data image, use its path, such as `/data/say.elf hello`. Programs must use kui’s Linux syscall subset. Foreground programs can read edited lines from the terminal and stream output. Try `cat | uppercase`, type a line, press Enter, then press Ctrl+D on an empty line to send EOF. Background jobs get EOF on standard input unless redirected. The terminal supports canonical input and window size queries. Raw mode and full-screen terminal applications are unsupported.

With the data image attached, type `/linux /data/server.log` in Run. The bundled Linux ELF previews the beginning and end of that file offline. The path is a read-only grant for that launch. A program supplied via `KUI_LINUX_ELF` receives the same path in `argv[1]`. To include a local file, create a separate image with `python3 scripts/make-data.py build/extra.iso --include notes.txt` and set `KUI_DATA_DISK=build/extra.iso`.

In Run, `/linux /data/server.log | words` counts words and `/linux /data/metrics.csv | lines` counts newline characters, including the CSV header. These two commands use the bundled reader and text utility offline. The reader opens the file and the utility reads only from its stdin pipe. Run `make check-kernel` to exercise blocking, peer exit and pipe transfers in QEMU.

Start → Examples has demos that run without an API key. For live prompts, set `OPENUI_API_KEY` on the host and run `make run`. The host bridge uses the key to contact OpenUI Gateway over HTTPS and talks to the guest over COM1. Start → Gateway setup shows the connection state. The VM state disk defaults to `${XDG_DATA_HOME:-$HOME/.local/share}/kui/widgets.img`. Set `KUI_WIDGET_DISK` to use a different image.

Use `./scripts/run.sh --no-bridge` to run saved tools offline. On physical hardware, live prompts require a host bridge connected to COM1. Input, battery, and network support depend on the hardware.

`make check` runs the repository checks. `make check-shell` tests the Terminal in QEMU with ImageMagick 7. [Contributor instructions](AGENTS.md) For icon regeneration use `make icons` with librsvg and ImageMagick. For the Compact font source and tool versions see [source.json](assets/fonts/compact-ui/source.json) and [pack-ui-font.py](scripts/pack-ui-font.py).

## Processes and memory

Try these in Terminal with the bridge off.

```sh
dyncheck
supervise /bin/echo recovered
supervise /bin/dyncheck | uppercase
```

`dyncheck` runs a position-independent executable linked against `libkui-demo.so`. The userspace interpreter `/lib/ld-kui.so` resolves symbols and applies eager x86-64 RELA relocations. The kernel maps up to seven named boot libraries and a total of 256 ELF pages including the interpreter. This ABI supports freestanding programs. It lacks libc startup, symbol versions, library TLS, constructors and lazy binding.

`supervise` runs a noninteractive command with up to three attempts. It forks, redirects the child's stdout and stderr through a pipe, calls `execve` and collects its status with `wait4`. A missing executable returns 127 immediately. The self-test ISO deliberately faults the first attempt and checks the replacement's output. The desktop ISO runs the command normally.

| Facility | Implemented behavior |
| --- | --- |
| Processes | Copy-on-write fork, parent and thread IDs, wait for one or any child, nonblocking wait, exit status, group exit and orphan cleanup. Exec accepts a bundled program or the explicitly granted file, up to eight arguments and eight environment strings. |
| Scheduling | Timer preemption and bounded time slices weighted by nice value or batch/idle policy. Secondary CPUs share framebuffer comparisons and run bounded native Ring-3 counter and heartbeat tasks. Linux programs, threads and the desktop stay on the boot CPU. |
| Memory | Up to 2 MiB of anonymous memory per address space. Private pages allocate on first write. Shared pages survive fork. Anonymous mappings support protection changes and private pages support MADV_DONTNEED. A frame reserve protects kernel allocations. There is no swap. |
| Threads | The supported clone flags share memory and signal dispositions. Threads have separate stacks, FS-based TLS, x87 and SSE state, private futex wait/wake and clear-on-exit TIDs. Descriptor tables are copied. AVX and a full pthread runtime are unsupported. |
| IPC | Reference-counted pipes, dup/dup2/dup3, close-on-exec, local stream, datagram and sequenced-packet socket pairs. Private System V queues support typed send/receive and removal. Each process can hold eight queues of up to 16 messages of 1 KiB each. |
| Signals | Simple handlers with a userspace restorer, interruptible waits, default termination and ignore. Delivery is limited to the same thread group and direct children. Nested delivery, masks, process-group job control and full POSIX signal frames are unsupported. |

Run `make check-kernel` to boot the test ISO on one and four CPUs. Use `KUI_TCG=1 make check-kernel` for software emulation. After building the test ISO, `KUI_NO_ACPI=1 python3 scripts/check-kernel.py` exercises the single-CPU PIC fallback. The standard boots check that the timer uses the I/O APIC. The [Linux compatibility issue](https://github.com/zeyadhost/kui/issues/2) tracks remaining executable support.

## Licenses

The kernel and the kui logo use [MIT](LICENSE). Papirus artwork uses [GPL-3.0](assets/icons/papirus/LICENSE) and its [source catalog](assets/icons/catalog.tsv) lists the original icons. Inter glyph atlases use the [SIL Open Font License 1.1](assets/fonts/compact-ui/OFL.txt).
