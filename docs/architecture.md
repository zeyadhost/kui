# How the PC and Xbox builds fit together

Both builds compile the common source directly. A change there takes effect after rebuilding each target. The [PC host](../kernel/src/os/mod.rs) and [Xbox host](../kernel/src/arch/xenon/shell.rs) supply different services. Xbox runs six [bundled PowerPC programs](xbox360.md#native-user-mode) with private address spaces, pipelines and background jobs. Its shell and OpenUI VM still run in the kernel. Linux executables require the PC build.

## Shared code

| Concern | Common code | Host responsibilities |
| --- | --- | --- |
| Windows, focus and input | [Window manager](../kernel/src/ui/wm.rs), [events and HID keys](../kernel/src/input.rs) | Compositing, device queues and client size limits |
| Desktop and apps | [Taskbar](../kernel/src/ui/desktop.rs), [Start](../kernel/src/ui/launcher.rs), [Run](../kernel/src/ui/run.rs), [built-in views](../kernel/src/ui/builtins.rs), [OpenUI renderer](../kernel/src/ui/renderer.rs) | Installed commands, services, telemetry and app dispatch |
| Background work and memory | [VM scheduler](../kernel/src/vm_tasks.rs), [heap](../kernel/src/heap.rs) | Clock, interrupt masking, memory map and native process support |
| Terminal I/O | [PTYs](../kernel/src/pty.rs), [pipes](../kernel/src/pipe.rs), [stream loops](../userspace/stream.h) | Executable formats, system call numbers and process scheduling |
| Media and networking | [FAT32 reader](../kernel/src/storage/fat32.rs), [Ethernet](../kernel/src/net/eth.rs), [IPv4](../kernel/src/net/ipv4_wire.rs), [TCP](../kernel/src/net/segment.rs) | Device transport, write permissions, network queues and connection policy |

## PC desktop

The restartable Ring 3 `kui-wm` service selects the active and pointed window, handles drag and resize constraints, and computes visible regions for overlapping windows. The kernel keeps client state, draws the chrome and widgets, and handles final scanout. It draws directly at startup and if a frame cannot use the service. Killing `kui-wm` leaves clients open and the next frame starts a replacement.

## PC process model

The dynamic ABI supports freestanding programs. Static executables can use musl. The loader runs preinit, dependency constructors and executable constructors after relocation. Library TLS and lazy binding remain unsupported.

| Facility | Implemented behavior |
| --- | --- |
| Processes | Copy-on-write fork, parent and thread IDs, wait for one or any child, nonblocking wait, exit status, group exit and orphan cleanup. Exec accepts a bundled program, a permitted local executable or the explicitly granted file, up to 32 arguments and 32 environment strings of 255 bytes each, subject to a shared 4 KiB initial stack frame. |
| Scheduling | Timer preemption and bounded time slices weighted by nice value or batch/idle policy. Secondary CPUs run preemptible Ring-3 slices of Linux processes, threads and native workers using bounded work queues with stealing. Workers answer getpid, getppid and gettid from pinned task metadata. The boot CPU joins each batch before handling other calls and faults. |
| Memory | Up to 128 MiB of anonymous memory per address space. Private pages allocate on first write. Shared pages survive fork. Anonymous mappings support protection changes and private pages support MADV_DONTNEED. A frame reserve protects kernel allocations. There is no swap. |
| Threads | The supported clone flags share memory and signal dispositions. Threads have separate stacks, FS-based TLS (including static ELF TLS initialization), x87 and SSE state, private futex wait/wake and clear-on-exit TIDs. musl pthread creation, joining, TLS, mutexes and shared descriptors are exercised in the guest. CLONE_FILES mutations propagate to sibling tables under the scheduler lock. On AVX-capable CPUs with standard XSAVE layout, context switches and signal returns also preserve the upper halves of YMM registers. AVX-512 and a full pthread runtime are unsupported. |
| IPC | 64 descriptors per table, local scatter/gather I/O, reference-counted pipes, dup/dup2/dup3, per-descriptor close-on-exec, shared append and nonblocking status with fcntl, local stream, datagram and sequenced-packet socket pairs. Private System V queues support typed send/receive and removal. Each process can hold eight queues of up to 16 messages of 1 KiB each. |
| Signals | Simple handlers with a userspace restorer, interruptible waits, default termination and ignore. Stop and continue work across process groups within a terminal job. Ordinary signals target the same thread group or direct children. Signal masks, pending queries and up to eight nested handlers are supported. Full POSIX signal frames remain unsupported. |

## Desktop design

[DESIGN.md](../DESIGN.md) specifies the Compact palette and geometry. The [shared controls](../kernel/src/gfx/controls.rs) draw widgets. [Classic](../kernel/src/gfx/win95.rs) supplies the older frame and caption controls. See [third-party licenses](licenses.md) for artwork and font sources.
