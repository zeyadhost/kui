# openui-emacs

GNU Emacs support for kui OpenUI Lang (`.oui`) files.

The package is intentionally self-contained: `openui.el` is the only Emacs Lisp
file needed at runtime and it has no dependency outside GNU Emacs.  Host
integration uses the existing tooling in a kui checkout when validation or
rendering is requested.

## Features

- `openui-mode`, derived from `prog-mode`, for `.oui` files.
- Syntax highlighting for:
  - statement targets and `$state` variables;
  - kui components such as `Window`, `Column`, `Row`, `Card`, `Text`,
    `TextField`, `Input`, `Button`, `Slider`, `Toggle`, `Table`, `Query`,
    `Mutation`, and kernel/desktop dialect forms such as `KernelPatch`,
    `TaskbarWidget`, `DesktopTheme`, `DesktopApp`, `SystemChange`, and
    `FileViewer`;
  - evaluator functions including `@Upper`, `@Lower`, `@Len`, `@Round`,
    `@Join`, `@Contains`, and upstream spec functions such as `@Count`,
    `@First`, `@Sum`, `@Filter`, and `@Each`;
  - actions including `@Set`, `@Reset`, `@Run`, `@Syscall`, `@ToAssistant`,
    `@OpenUrl`, and kui desktop actions;
  - strings, numbers (including hexadecimal numbers), `true`, `false`,
    `null`, and `//` or `#` line comments.
- Indentation for nested arrays, objects, calls, closing delimiters, and
  operator continuations.
- Imenu entries for statements and state variables; a simple outline regexp
  is installed for outline-aware tools.
- Commands for validation, terminal rendering, and PNG preview:

  | Key     | Command          | Default backend |
  |---------|------------------|-----------------|
  | `C-c C-c` | `openui-validate` | `target/debug/examples/openui-check` |
  | `C-c C-r` | `openui-run`      | `openui-lua/run.lua --ascii` |
  | `C-c C-p` | `openui-preview`  | `openui-libretro/host.py` |

`openui-mode` is compatible with standard GNU Emacs 27.1 or newer.  No
compatibility with mg/MicroEmacs is claimed: mg does not provide the Emacs
Lisp runtime required by this package.

## Installation

The package is not distributed as a MELPA package.  Load it directly from a
kui checkout:

```elisp
(add-to-list 'load-path "/path/to/kui/openui-emacs")
(require 'openui)
```

`.oui` files are associated with `openui-mode` automatically after the
`require`.

If `openui.el` is copied outside the kui checkout, also tell the commands
where the checkout is:

```elisp
(setq openui-repository-root "/path/to/kui")
```

Syntax highlighting, indentation, imenu, and outline support do not require a
kui checkout.  Validation and rendering do.

## Building the optional host tools

From the root of the kui checkout:

```sh
cargo build --locked -p openui-core --example openui-check
cargo build --locked -p openui-libretro
```

The validator is looked up in this order:

1. `openui-checker-executable`, when customized;
2. `target/debug/examples/openui-check`;
3. `target/release/examples/openui-check`.

The libretro core is looked up in `target/debug` and then `target/release`
unless `openui-libretro-core-directory` is customized.

`openui-run` needs a Lua executable.  It prefers `lua5.4` and then `lua`; use
`openui-lua-executable` to choose one explicitly.

## Usage

Open a `.oui` file, or open the included sample:

```text
openui-emacs/examples/openui-emacs-demo.oui
```

Then:

- `M-x openui-validate` (`C-c C-c`) validates the exact buffer contents.
  Unmodified buffers use their visited file directly.  Modified or unvisited
  buffers are first written to a temporary UTF-8 `.oui` file, so validation
  does not require saving.  On failure, stdout and stderr are collected in
  `*OpenUI errors*`; when a host reports `name @byte N`, point is moved to
  the corresponding source position when it can be mapped.
- `M-x openui-run` (`C-c C-r`) renders the buffer with the Lua terminal host
  in ASCII mode and displays `*OpenUI run output*`.
- `M-x openui-preview` (`C-c C-p`) renders PNG frames with the libretro host
  and displays the first frame in Emacs when PNG display support is
  available.  Frames are written in a randomly named per-session temporary
  directory unless `openui-preview-directory` is set.

## Configuration

Useful settings:

```elisp
(setq openui-indent-offset 2)
(setq openui-lua-executable "lua5.4")
(setq openui-python-executable "python3")
(setq openui-preview-frames 1)
(setq openui-preview-open-image t)
```

Custom validation, run, and preview commands are lists of strings, not
shell command lines:

```elisp
(setq openui-validate-command
      '("lua" "%r/openui-lua/run.lua" "%f" "--ascii"))

(setq openui-run-command
      '("lua" "%r/openui-lua/run.lua" "%f" "--ascii"))

(setq openui-preview-command
      '("python3" "%r/openui-libretro/host.py" "%r/target/debug" "%f"
        "--frames" "3" "--out" "%o"))
```

Substitutions:

- `%f` — the source file passed to the host;
- `%o` — the output directory managed by the command;
- `%r` — the kui repository root.

If `%f` is absent, the source file is appended as the final argument.  The
list elements are passed to `call-process` as separate argv strings.  Emacs
never concatenates them into a shell command, so spaces and shell
metacharacters in file names remain ordinary argument text.

Options that select executables or commands are intentionally not marked as
safe file-local variables.  Emacs therefore asks before a `.oui` file can
supply them through its local-variable section.

## Tests and static checks

Run the package checks from the kui repository root:

```sh
openui-emacs/tests/run-tests.sh
```

The runner always performs reader-level static checks.  When GNU Emacs is
installed it also runs the ERT suite; set `EMACS=/path/to/emacs` when the
binary is not named `emacs`.  The direct commands are:

```sh
python3 openui-emacs/tests/check_elisp.py openui-emacs/openui.el
python3 openui-emacs/tests/check_elisp.py openui-emacs/tests/openui-tests.el
emacs -Q --batch -L openui-emacs \
  -l openui-emacs/tests/openui-tests.el \
  -f ert-run-tests-batch-and-exit
```

Useful host smoke tests:

```sh
target/debug/examples/openui-check openui-emacs/examples/openui-emacs-demo.oui
lua openui-lua/run.lua openui-emacs/examples/openui-emacs-demo.oui --ascii
python3 openui-libretro/host.py target/debug \
  openui-emacs/examples/openui-emacs-demo.oui \
  --frames 1 --out /tmp/openui-emacs-preview-smoke
```

## Limitations

- The Lua host implements a bounded terminal subset of OpenUI.  It does not
  execute kernel effects or streaming extensions, and it rejects some kui-only
  components even when those files are valid for the Rust evaluator.
- `openui-check` validates complete programs and the restricted desktop
  command dialects known to `openui-core`; it does not execute mutations,
  queries, or kernel patches.
- The libretro host evaluates programs with sampled host data.  Not every
  desktop/bridge example is meaningful outside the desktop bridge; a file can
  validate successfully and still fail to render in the offline host.
- Error positions are reported by hosts as byte offsets.  They are mapped as
  UTF-8 byte offsets; OpenUI source files should therefore use UTF-8 for the
  most accurate jump.
- The PNG preview is a fixed-size libretro frame, not an interactive desktop.
- Development verification used a locally extracted GNU Emacs 31.1.  The
  package targets Emacs 27.1+ and avoids newer Emacs Lisp APIs, but no Emacs
  27.1 binary was available for a direct compatibility run.
