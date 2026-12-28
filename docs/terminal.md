# Use Terminal on PC

Press **F3** or open **Start → Terminal**. Try a pipeline, then start a background job.

```sh
echo "hello kui" | uppercase
seq 100 | more
sleep 30 &
jobs
```

In `more`, press **Space** for another page, **Enter** for one line or **q** to quit. Use **Up** and **Down** to recall commands. The wheel, scrollbar and **Page Up** or **Page Down** let you read up to 2,048 lines of output.

## Control a job

Use **Ctrl+C** to interrupt, **Ctrl+Z** to suspend and **Ctrl+D** on an empty line to end input. Find the process ID with `jobs`. Replace `PID` in `bg PID` to resume in the background or `fg PID` to bring the job back to the foreground.

You can join up to 16 commands with pipes. Use `>` to replace a file or `>>` to append.

Type `login` to enter an interactive BusyBox ash login shell in the current local account. It inherits `PATH=/bin:/home/bin`, supports shell scripts, pipelines, redirection and job control, and returns to the native prompt on `exit`. Try `sleep 30 &`, `jobs`, `fg`, Ctrl+Z, `fg` and Ctrl+C. The ash login mode does not authenticate users.

## Edit a file

Run `mg /home/notes`. Press **Ctrl+X** then **Ctrl+S** to save, **Ctrl+X** then **Ctrl+C** to quit. Press **Esc** then **X** for extended commands. The terminal command `emacs` also starts mg. Use **Start → GNU Emacs** for the graphical application.

## Ask Wat about a failed command

If you [configured a provider](gateway.md), Wat may incur a charge. **What is sent** shows the command family, exit status, recognized diagnostic and action. Arguments, paths, source and raw output stay local. Without a provider, Wat shows an offline sample.

Try this with a folder that does not exist yet.

```sh
cd /home/sketch
wat
```

Click **Review fix** to check the proposed path. **Approve and run** creates the directory and retries the command. **Esc** cancels. Return to Terminal and type `pwd` to check your location.

Wat can create a missing folder under `/home` or `/tmp` for a simple `cd` or `ls`. It can also suggest corrections for a few misspelled commands. Other errors get an explanation only.

## Run Python

Run `python3` for the interactive interpreter or `python3 -c "print(2**20)"` for a single expression. To save a script, enter `cat > /home/demo.py` in Terminal, then type these lines.

```python
import json, pathlib
pathlib.Path('/home/data.json').write_text(json.dumps({'kui': True}))
print(json.loads(pathlib.Path('/home/data.json').read_text()))
```

Press **Ctrl+D** on a new line, then run `python3 /home/demo.py`. The bundled [CPython build](../scripts/build-python.sh) has a limited standard library. It omits pip, TLS, SQLite, Tkinter and dynamically loaded extension modules.

## Check resource use

| Command | Exact behavior and limits |
| --- | --- |
| `df [-hkmb] [PATH...]` | With no path, reports `/home` and `/tmp`. Sizes come from the kernel's byte-granular capacity accounting: up to 2 MiB scratch in RAM, and the active home slot size for persistent or RAM home. Other paths print `no free-space accounting` and set a nonzero status. `-k` (default), `-m`, `-b` and `-h` select units. Human units are rounded to integers. There is no filesystem type selection or inode listing. |
| `free [-hkmb]` | Prints total, currently allocated and unallocated bytes in usable physical RAM, plus a zero swap row. kui has no swap and does not report Linux-style cache or shared-memory columns. Human units are rounded to integers. |
| `uptime` | Prints time since boot and the number of live Linux tasks. It does not print load averages because the kernel does not calculate them. |
| `timeout [-s SIGNAL] [-k SECS] SECS COMMAND...` | Runs the command and returns its status. If time expires, sends the signal (TERM by default), reaps the command and returns 124. `-k` follows with SIGKILL after another duration. Decimal durations accept `s`, `m`, `h` and `d` suffixes. Signals target the exec'd command process, not detached grandchildren. There is no `--preserve-status` or long-option form besides `--help`. |

## Local permissions

The desktop runs programs as kui (UID 1000). Prefix a pipeline with `guest` to run it as UID 1001. Use `runas 1042 COMMAND` to select a numeric identity from 1001 through 65534. Use `give 1042 /tmp/file` to transfer a session-owned file. These commands assume a trusted local operator. There is no login service or authentication.

For more commands, run `ls /bin`. See [Files](files.md) for storage and [Write a program](programs.md) for the C compiler and package installer.
