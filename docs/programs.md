# Build a program inside kui

Boot the PC ISO and press **F3**. These commands run inside the guest. Use a [persistent home](files.md) if you want to keep your work.

The SDK includes musl headers, startup objects and a static library. [scripts/kui-cc.sh](../scripts/kui-cc.sh) builds the same ABI on the host. Local packages are single x86-64 ELF files stored in `/home/bin`. Only install programs you trust. They get the session's filesystem and network permissions. Built-in commands take precedence.

## Compile and install a C program

In Terminal, run these commands **inside kui**. In the editor, press Ctrl+S to save and Ctrl+Q to return to the shell.

```sh
cd /home
cp /usr/src/hello.c hello.c
edit hello.c
tcc -static -o hello hello.c
./hello
pkg install hello greet
pkg list
greet
pkg remove greet
```

Local exec resolves additional shared libraries in `/home/lib`, including versioned names like `libdemo.so.1`. Bundled libraries take precedence. The limited kui interpreter supports its own relocation and symbol format.

## Draw a window

Run `paint` for a userspace graphics example. Choose a color on the top strip, draw with the left button, erase with the right, press S to save `/home/sketch.ppm`, and Q to quit.

The application submits a 256 × 144 XRGB8888 surface using [kui.h](../userspace/kui.h). The kernel retains window state and scanout while `kui-wm` chooses the pointer target and visible regions. The guest includes the source at `/usr/src/paint.c`.

Use `kui_window` with IDs 0 through 3 to present buffers up to 640 × 480. A new size replaces the old buffer. Use `kui_viewport` to track desktop resizing, `kui_input_for` or `kui_poll_window` (which also carries mouse-wheel deltas) for each window, `kui_window_title` for a short desktop/taskbar title and `kui_close` to withdraw it. Run `paint check` to exercise the API.

## Run a program from a data image

A program launched directly from `/data` has restricted access. The interactive file browser can read the entire imported image. The viewer picker retains its separate file grants.

## Check a package before installation

For a local package catalog use `pkg bundle INDEX SHA256 NAME` from the directory containing the binaries. Each line in INDEX is a filename, its SHA-256 and up to eight dependency names separated by spaces. The catalog has a 16 KiB limit and holds up to 64 entries. Obtain its digest independently.

The installer resolves dependencies first and verifies each file as it copies it. Publication is atomic per file. An earlier dependency stays installed if a later file fails. Plain `pkg install FILE NAME` is for trusted local builds.

Use `pkg signed INDEX SIGNATURE PUBLIC_POINT NAME` for a signed local catalog. The signature must be a DER-encoded ECDSA signature over the exact catalog bytes with SHA-256 and P-256. Supply the trusted public point independently as a 65-byte uncompressed binary file. The installer checks the signature before parsing any entries. `make check-package` tests both a good catalog and a modified copy using a disposable test signer.

To install a trusted binary from a local HTTP server, enter `login` and use `wget http://10.0.2.2:8000/example` in `/home` with QEMU user networking.

Verify the digest against a value obtained independently, for example `pkg install example hello EXPECTED_SHA256`. Replace the placeholder with the trusted 64-digit hex digest. The bundled wget supports HTTP over IPv4. Use `fetch` for HTTPS. The installed program runs as `hello` after reboot when home is persistent.
