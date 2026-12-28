# Manage files on PC

Press **F3** and enter `files -g` to open your home folder. Add a path to open a different folder, for example `files -g /tmp`.

## Navigate and edit

| Action | Controls |
| --- | --- |
| Open or preview | Double-click or press **Enter** |
| Change folders | Click part of the path, or press **Ctrl+L** and type a path |
| Back, forward, up | **Alt+Left**, **Alt+Right**, **Backspace** |
| Filter, sort, refresh | **Ctrl+F**, click a column heading, **Ctrl+R** |
| Details, icons, preview pane | **1**, **2**, **P** |
| New folder, new text file | **M**, **Ctrl+N** |
| Rename, properties | **F2**, **Alt+Enter** |
| Cut, copy, paste | **Ctrl+X**, **Ctrl+C**, **Ctrl+V** |
| Delete a file or empty folder | **Delete**, then confirm |
| Close | **Q** |

To paste into an empty folder, use **Edit → Paste** or right-click the background. To transfer files between volumes, use **Copy here**. The original stays in place. Copies can include folders and regular files. Links and devices are unsupported.

Run `files` without `-g` to stay in Terminal. Press **/** to search, **S** to sort, **I** for permissions and **Q** to quit.

## Keep files across boots

Run `mount` in Terminal to check what backs `/home`. When you boot just the ISO, home lives in RAM. The [source launcher](build.md) creates a persistent 4 MiB home at `${XDG_DATA_HOME:-$HOME/.local/share}/kui/home.img`. Set `KUI_HOME_DISK` to another image or `off` before you launch it. Files in `/tmp` always disappear at reboot.

Back up older home images before upgrading. The kernel reads v1 and v2 images. On commit it writes v2 for slots up to 8 MiB and v3 for larger slots. Older kernels may be unable to read the new generation. A nearly full v1 disk may need free space for the new metadata.

On a 512-byte-sector NVMe drive, kui recognizes a dedicated GPT partition with a [home image marker](../scripts/make-home.py) in its first sector. A blank 4 MiB image from `scripts/make-home.py` at the start of an otherwise zeroed 16 MiB partition gives kui the full 16 MiB. Keep the image off the whole system disk. Both GPT copies must agree and exactly one NVMe home may be tagged. Before each write batch kui checks the namespace size, partition tables and marker again. A mismatch stops I/O until reboot.

## Mount and recover a home volume

For removable home storage, attach a tagged USB drive on an xHCI root port with an empty RAM home, then use `mount /home`. Run `umount /home` before unplugging it. Mount refuses to replace a populated RAM home.

If media disappears, use `recover /home/draft /tmp/rescue` for each still-readable file. Recovery requires a new destination, free RAM and all source pages. It cannot fetch uncached pages from a missing disk.

To inspect a home image offline, stop the VM and run `python3 scripts/recover-home.py path/to/home.img`. Add `--extract recovered` to copy the newest intact snapshot into a new private directory or `--generation N` to select an older valid snapshot. The tool opens the image read-only and omits guest privileges on extracted files. It recreates validated hard links inside the destination and saves each symbolic link as a regular file containing its target text.

## Links and bind mounts

Both writable directories support hard links to owned regular files, symbolic links and second-resolution access, modification and change times. Try `ln notes backup`, `ln -s notes shortcut` and `readlink shortcut`. Hard links stay on one volume and share contents and permissions. The kernel follows up to 40 symbolic links and supports local executable scripts with a single ELF interpreter such as `#!/bin/sh`.

Use `mount --bind /home/docs /tmp/view` with an existing source and an empty, session-owned target. List bindings with `mount` and remove one with `umount /tmp/view`. Open descriptors retain their backing files. The limit is 16 directory bindings. They last until reboot.

## Read files from the host

For file viewers, run `python3 scripts/make-data.py build/data.iso` once, then `KUI_DATA_DISK=build/data.iso make demo`. Choose **Start → Open file...**, select a file and approve the read-only grant. In **Log search**, combine a search with **Errors only**. In **CSV table**, filter the rows by typing a value such as `west`.

Reuse the same image with `KUI_DATA_DISK=build/data.iso ./scripts/run.sh --no-bridge` and reopen the viewer from **Start → Apps**. Regenerating the image changes its identity.

Try `cat /data/server.log | words` or `lines < /data/metrics.csv > /tmp/count`.

With the data image attached, type `/linux /data/server.log` in Run. The bundled Linux ELF previews the beginning and end of that file offline. The path is a read-only grant for that launch. A program supplied via `KUI_LINUX_ELF` receives the same path in `argv[1]`.

To include a local file, create a separate image with `python3 scripts/make-data.py build/extra.iso --include notes.txt` and set `KUI_DATA_DISK=build/extra.iso`.

In Run, `/linux /data/server.log | words` counts words and `/linux /data/metrics.csv | lines` counts newline characters, including the CSV header. These two commands use the bundled reader and text utility offline. The reader opens the file and the utility reads only from its stdin pipe. Run `make check-kernel` to exercise blocking, peer exit and pipe transfers in QEMU.

## Storage limits

| Storage | Behavior and limits |
| --- | --- |
| Home | IDE, AHCI, NVMe, VirtIO block and xHCI USB mass storage with 512-byte sectors. Two independent commit slots with flush barriers. Each slot reuses unchanged 4 KiB blocks, checksums each block and stores partial blocks inline with the catalog. Up to 128 MiB per slot depending on volume size. Mount validates pages for rollback. Reads fetch requested pages from disk and cache at most one 4 KiB page per file. Edits retain dirty pages until sync. Sparse extensions read as zeros. KUIHOME1 and KUIHOME2 remain readable. Volumes above the old limit switch to KUIHOME3 on commit. |
| Writable files | Up to 1,024 entries across home and scratch, 64 names per regular file, 16 MiB per file and 2 MiB of scratch storage. Paths are limited to 255 bytes with 64-byte components. |
| ISO9660 | `--include` accepts files or nested directories. The image supports 64 entries, 1 MiB per file and 4 MiB total. New images carry the KUI-DATA application ID. Set `KUI_DATA_BUS=virtio` to use a read-only block device, or use the default ATAPI transport, which also accepts legacy images with the kui-data serial. |
| FAT32 | Set `KUI_IMPORT_DISK` to an image with a FAT32 volume labeled `KUIIMPORT`. It can occupy the entire disk, a primary MBR FAT32 partition or a GPT partition (up to 256 standard 128-byte entries). The launcher attaches it as read-only VirtIO at `/media`. Import preserves valid VFAT long names within the component limit, falling back to lowercase short names. Limits are 64 entries, 1 MiB per file and 4 MiB total. |
