;;; openui.el --- OpenUI Lang major mode and host integration -*- lexical-binding: t; -*-

;; Copyright (C) 2026 kui contributors
;; SPDX-License-Identifier: MIT

;; Author: kui contributors
;; Version: 0.1.0
;; Package-Requires: ((emacs "27.1"))
;; Keywords: languages, tools, kui, openui
;; URL: https://github.com/zeyadhost/kui

;;; Commentary:

;; OpenUI Lang is a data-oriented UI language used by kui.  This package
;; provides a self-contained GNU Emacs major mode for .oui files, including
;; syntax highlighting, indentation, imenu/outline support, validation, a
;; terminal preview through the repository's Lua host, and an image preview
;; through the repository's libretro host.
;;
;; The host commands are represented as Lisp data and are executed with
;; `call-process', never through a shell.  Custom command templates may use
;; %f for the current source file, %o for the command output directory, and
;; %r for the kui repository root.
;;
;; See openui-emacs/README.md in the kui repository for installation and
;; configuration examples.

;;; Code:

(require 'cl-lib)
(require 'imenu)
(require 'outline)
(require 'prog-mode)
(require 'image nil t)

(defgroup openui nil
  "OpenUI Lang editing and preview support."
  :group 'languages
  :prefix "openui-")

(defcustom openui-indent-offset 2
  "Number of columns used for one OpenUI indentation level."
  :type 'integer
  :safe #'integerp
  :group 'openui)

(defcustom openui-repository-root nil
  "Root of the kui repository used by OpenUI commands.
When nil, the root is discovered from the current `.oui' file or from the
location of this library.  Set this when openui.el is installed outside a
kui checkout."
  :type '(choice (const :tag "Discover automatically" nil) directory)
  :group 'openui)

(defcustom openui-checker-executable nil
  "The openui-check executable used by `openui-validate'.
A bare executable name is looked up in the variable `exec-path'.
A relative path is interpreted below `openui-repository-root'.
When nil, the repository's target/debug and target/release examples are
tried in order."
  :type '(choice (const :tag "Repository example" nil) string)
  :group 'openui)

(defcustom openui-lua-executable nil
  "Lua executable used by `openui-run'.
When nil, lua5.4 is preferred and lua is used as a fallback."
  :type '(choice (const :tag "lua5.4 or lua" nil) string)
  :group 'openui)

(defcustom openui-python-executable "python3"
  "Python executable used by `openui-preview'."
  :type 'string
  :group 'openui)

(defcustom openui-lua-host "openui-lua/run.lua"
  "Path to the kui OpenUI Lua host, relative to the repository root."
  :type 'string
  :group 'openui)

(defcustom openui-libretro-host "openui-libretro/host.py"
  "Path to the kui OpenUI libretro host script, relative to the root."
  :type 'string
  :group 'openui)

(defcustom openui-libretro-core-directory nil
  "Directory containing the built OpenUI libretro core.
A relative directory is interpreted below `openui-repository-root'.  When
nil, target/debug and target/release are tried in order."
  :type '(choice (const :tag "target/debug or target/release" nil) directory)
  :group 'openui)

(defcustom openui-preview-frames 1
  "Number of frames requested by the default `openui-preview' command."
  :type 'integer
  :safe #'integerp
  :group 'openui)

(defcustom openui-preview-directory nil
  "Base directory for generated preview PNG files.
A relative directory is interpreted below the variable
`temporary-file-directory'.  When nil, a randomly named per-session
temporary directory is used instead."
  :type '(choice (const :tag "Temporary directory" nil) directory)
  :group 'openui)

(defcustom openui-preview-open-image t
  "Whether `openui-preview' displays the first rendered PNG in Emacs."
  :type 'boolean
  :safe #'booleanp
  :group 'openui)

(defcustom openui-validate-command nil
  "Optional replacement command for `openui-validate'.
The value is a nonempty list of strings.  Substitutions: %f is the source
file, %o the validation output directory, and %r the repository root.  If
%f is absent, the file is appended.  The command is executed without a
shell, so quoting in these strings is data rather than shell syntax."
  :type '(choice (const :tag "Use openui-check" nil) (repeat string))
  :group 'openui)

(defcustom openui-run-command nil
  "Optional replacement command for `openui-run'.
The value is a nonempty list of strings.  Substitutions: %f is the source
file, %o the terminal-renderer output directory, and %r the repository root.
If %f is absent, the file is appended.  The command is executed without a
shell, so quoting in these strings is data rather than shell syntax."
  :type '(choice (const :tag "Use the Lua host" nil) (repeat string))
  :group 'openui)

(defcustom openui-preview-command nil
  "Optional replacement command for `openui-preview'.
The value is a nonempty list of strings.  Substitutions: %f is the source
file, %o the preview output directory, and %r the repository root.  If %f
is absent, the file is appended.  The command is executed without a
shell, so quoting in these strings is data rather than shell syntax."
  :type '(choice (const :tag "Use the libretro host" nil) (repeat string))
  :group 'openui)

(defun openui--string-list-p (value)
  "Return non-nil when VALUE is a nonempty list containing only strings."
  (and (consp value) (cl-every #'stringp value)))

;;; Syntax highlighting

(defconst openui--components
  '("Action" "Badge" "BarChart" "Button" "Buttons" "Callout" "Canvas"
    "Card" "CardHeader" "Col" "Column" "Csv" "DesktopApp" "DesktopSetup"
    "DesktopTheme" "Divider" "ErrorsOnly" "Fader" "FileViewer" "Form"
    "FormControl" "FsWrite" "GroupBox" "HardwareDriver" "Header" "Input"
    "KernelModule" "KernelPatch" "KernelTask" "Lines" "LogView" "Mixer"
    "Mutation" "NetworkWatch" "Progress" "Query" "Row" "Search" "Slider"
    "Sparkline" "Stack" "Stat" "Stopwatch" "Switch" "SyscallDef"
    "SystemChange" "Table" "TabItem" "Tabs" "TaskbarWidget" "Text"
    "TextContent" "TextField"
    "Theme" "Toggle" "UndoWidget" "Window")
  "OpenUI component, query, mutation, and host dialect names.")

(defconst openui--pure-functions
  '("Abs" "Avg" "Ceil" "Contains" "Count" "Each" "Filter" "First" "Floor"
    "Join" "Last" "Len" "Lower" "Max" "Min" "Round" "Sort" "Sum" "Upper")
  "Pure OpenUI evaluator functions.")

(defconst openui--actions
  '("CloseWindow" "InstallApp" "NativeStopwatch" "OpenUrl" "PinApp" "Reset"
    "Run" "RunLinuxText" "Set" "Syscall" "TestStopwatchFault" "ToAssistant")
  "OpenUI side-effecting actions.")

(defconst openui--component-regexp
  (concat (regexp-opt openui--components 'symbols) "\\s-*(")
  "Regexp matching the beginning of a known OpenUI constructor call.")

(defconst openui--pure-function-regexp
  (concat "@" (regexp-opt openui--pure-functions 'symbols))
  "Regexp matching pure OpenUI evaluator functions.")

(defconst openui--action-regexp
  (concat "@" (regexp-opt openui--actions 'symbols))
  "Regexp matching OpenUI action names.")

(defconst openui--at-regexp
  "@[A-Za-z_][A-Za-z0-9_]*"
  "Regexp matching any other evaluator or action-like OpenUI name.")

(defconst openui--statement-regexp
  "^\\s-*\\(\\$?[A-Za-z_][A-Za-z0-9_]*\\)\\s-*="
  "Regexp matching the target of an OpenUI assignment statement.")

(defconst openui--variable-regexp
  "\\$[A-Za-z_][A-Za-z0-9_]*"
  "Regexp matching an OpenUI state variable reference.")

(defconst openui--constant-regexp
  (regexp-opt '("false" "null" "true") 'symbols)
  "Regexp matching OpenUI constants.")

(defconst openui--number-regexp
  "\\(?:[^A-Za-z0-9_.$]\\|^\\)\\(0x[0-9A-Fa-f]+\\|[0-9]+\\(?:\\.[0-9]+\\)?\\)"
  "Regexp matching decimal and hexadecimal OpenUI numbers.")

(defvar openui--font-lock-keywords
  `((,openui--statement-regexp 1 font-lock-variable-name-face)
    (,openui--component-regexp 1 font-lock-type-face)
    (,openui--pure-function-regexp 0 font-lock-builtin-face)
    (,openui--action-regexp 0 font-lock-keyword-face)
    (,openui--at-regexp 0 font-lock-function-name-face)
    (,openui--variable-regexp 0 font-lock-variable-name-face)
    (,openui--constant-regexp 0 font-lock-constant-face)
    (,openui--number-regexp 1 font-lock-constant-face))
  "Search-based font-lock rules for `openui-mode'.")

(defvar openui-mode-syntax-table
  (let ((table (make-syntax-table)))
    ;; OpenUI identifiers are alphanumeric/underscore names; `$' belongs to
    ;; state variables.  Both quote characters start strings and the escape
    ;; character is the backslash.
    (modify-syntax-entry ?_ "w" table)
    (modify-syntax-entry ?$ "w" table)
    (modify-syntax-entry ?\" "\"" table)
    (modify-syntax-entry ?' "\"" table)
    (modify-syntax-entry ?\\ "\\" table)
    ;; Hash comments and C++-style line comments end at a newline.  Lisp
    ;; syntax style `b' makes `comment-end-skip' work for both forms.
    (modify-syntax-entry ?# "< b" table)
    (modify-syntax-entry ?/ ". 124b" table)
    (modify-syntax-entry ?\n "> b" table)
    ;; Keep delimiters explicit even if a user's inherited table is unusual.
    (modify-syntax-entry ?\( "()" table)
    (modify-syntax-entry ?\) ")(" table)
    (modify-syntax-entry ?\[ "(]" table)
    (modify-syntax-entry ?\] ")[" table)
    (modify-syntax-entry ?\{ "(}" table)
    (modify-syntax-entry ?\} "){" table)
    table)
  "Syntax table for `openui-mode'.")

;;; Indentation and navigation

(defun openui--indentation-at (position)
  "Return the indentation column of the line containing POSITION."
  (save-excursion
    (goto-char position)
    (back-to-indentation)
    (current-column)))

(defun openui--comment-prefix-p ()
  "Return non-nil when point is at the start of an OpenUI comment."
  (or (eq (char-after) ?#)
      (and (eq (char-after) ?/)
           (eq (char-after (1+ (point))) ?/))))

(defun openui--continued-expression-p ()
  "Return non-nil when the previous code line ends in an operator."
  (save-excursion
    (catch 'continued
      (while (= (forward-line -1) 0)
        (back-to-indentation)
        (unless (or (eolp) (openui--comment-prefix-p))
          (end-of-line)
          (skip-chars-backward " \t")
          (throw 'continued
                 (looking-back "\\(?:&&\\|||\\|==\\|!=\\|>=\\|<=\\|[-+*/%?:=]\\)"
                               (line-beginning-position)))))
      nil)))

(defun openui-indent-line ()
  "Indent the current OpenUI line.
Lines inside an unclosed delimiter align to the opening delimiter's level
plus `openui-indent-offset'.  Closing delimiters align with the line that
contains their opener.  Continuations after an operator receive one level.
Complete statements remain flush left."
  (let* ((line-position (save-excursion (back-to-indentation) (point)))
         (state (syntax-ppss line-position))
         (opening-position (nth 1 state))
         (closing (save-excursion
                    (back-to-indentation)
                    (memq (char-after) '(41 93 125))))
         (target
          (cond
           ((and opening-position closing)
            (openui--indentation-at opening-position))
           (opening-position
            (+ (openui--indentation-at opening-position) openui-indent-offset))
           ((save-excursion
              (back-to-indentation)
              (memq (char-after) '(58 63)))
            openui-indent-offset)
           ((openui--continued-expression-p)
            openui-indent-offset)
           (t 0))))
    (indent-line-to target)))

(defvar openui--imenu-expression
  '(("Variables" "^\\s-*\\(\\$[A-Za-z_][A-Za-z0-9_]*\\)\\s-*=" 1)
    ("Statements" "^\\s-*\\([A-Za-z_][A-Za-z0-9_]*\\)\\s-*=" 1))
  "Imenu expressions for OpenUI statements and state variables.")

;;; Files, paths, and process execution

(defun openui--library-root ()
  "Return the kui root when this library is inside openui-emacs/."
  (let ((library (locate-library "openui")))
    (when library
      (let* ((directory (file-name-directory library))
             (root (expand-file-name ".." directory)))
        (when (file-exists-p (expand-file-name "openui-lua/run.lua" root))
          (file-truename root))))))

(defun openui--dominating-repository-root (start)
  "Return a normalized kui root dominating START, or nil."
  (let ((directory (and start
                        (locate-dominating-file start "openui-lua/run.lua"))))
    (when directory
      ;; `locate-dominating-file' may abbreviate the result to a leading "~".
      ;; Commands are execve arguments rather than shell text, so that form
      ;; must be expanded here instead of being left for a shell to expand.
      (file-truename (expand-file-name directory)))))

(defun openui--find-repository-root ()
  "Find the kui repository root for the current buffer, or return nil.
An explicitly configured but missing root is a user error rather than being
ignored silently."
  (cond
   (openui-repository-root
    (let ((root (expand-file-name openui-repository-root)))
      (if (file-directory-p root)
          (file-truename root)
        (user-error "OpenUI repository root does not exist: %s" openui-repository-root))))
   ((and buffer-file-name
         (openui--dominating-repository-root (file-name-directory buffer-file-name))))
   ((and default-directory
         (openui--dominating-repository-root default-directory)))
   ((openui--library-root))))

(defun openui--require-repository-root ()
  "Return the kui repository root or raise a clear user error."
  (or (openui--find-repository-root)
      (user-error "OpenUI kui repository root not found; set `openui-repository-root'")))

(defun openui--program-or-path (value root)
  "Return VALUE unchanged when bare, or expand it below ROOT when a path."
  (if (string-match-p "/" value)
      (expand-file-name value root)
    value))

(defun openui--resolve-program (program)
  "Resolve PROGRAM as an executable path or through the variable `exec-path'."
  (if (string-match-p "/" program)
      (let ((expanded (expand-file-name program)))
        (if (file-executable-p expanded)
            expanded
          (user-error "OpenUI executable is not executable: %s" expanded)))
    (or (executable-find program)
        (user-error "OpenUI executable not found on `exec-path': %s" program))))

(defun openui--checker-executable ()
  "Return the openui-check executable used by `openui-validate'."
  (let* ((root (openui--require-repository-root))
         (debug (expand-file-name "target/debug/examples/openui-check" root))
         (release (expand-file-name "target/release/examples/openui-check" root)))
    (cond
     (openui-checker-executable
      (openui--resolve-program
       (openui--program-or-path openui-checker-executable root)))
     ((file-executable-p debug) debug)
     ((file-executable-p release) release)
     (t (user-error
         (concat "OpenUI checker not found; build it with: cargo build --locked "
                 "-p openui-core --example openui-check"))))))

(defun openui--lua-program ()
  "Return the Lua executable used by `openui-run'."
  (openui--resolve-program
   (cond
    (openui-lua-executable openui-lua-executable)
    ((executable-find "lua5.4") "lua5.4")
    ((executable-find "lua") "lua")
    (t (user-error "Lua not found; install lua5.4 or set `openui-lua-executable'")))))

(defun openui--python-program ()
  "Return the Python executable used by `openui-preview'."
  (openui--resolve-program openui-python-executable))

(defun openui--repository-file (path description)
  "Return repository PATH after checking that it exists.
DESCRIPTION names the file in a user-facing error."
  (let* ((root (openui--require-repository-root))
         (expanded (expand-file-name path root)))
    (unless (file-exists-p expanded)
      (user-error "OpenUI %s not found: %s" description expanded))
    expanded))

(defun openui--lua-host ()
  "Return the Lua host script used by `openui-run'."
  (openui--repository-file openui-lua-host "Lua host"))

(defun openui--libretro-host ()
  "Return the libretro host script used by `openui-preview'."
  (openui--repository-file openui-libretro-host "libretro host"))

(defun openui--libretro-library-name ()
  "Return the platform file name of the OpenUI libretro core."
  (cond
   ((eq system-type 'windows-nt) "openui_libretro.dll")
   ((eq system-type 'darwin) "libopenui_libretro.dylib")
   (t "libopenui_libretro.so")))

(defun openui--libretro-core-directory ()
  "Return a directory containing the built OpenUI libretro core."
  (let* ((root (openui--require-repository-root))
         (library (openui--libretro-library-name))
         (debug-directory (expand-file-name "target/debug" root))
         (release-directory (expand-file-name "target/release" root)))
    (cond
     (openui-libretro-core-directory
      (let ((directory (expand-file-name openui-libretro-core-directory root)))
        (if (file-exists-p (expand-file-name library directory))
            directory
          (user-error "OpenUI libretro core not found in %s" directory))))
     ((file-exists-p (expand-file-name library debug-directory)) debug-directory)
     ((file-exists-p (expand-file-name library release-directory)) release-directory)
     (t (user-error
         (concat "OpenUI libretro core not found; build it with: "
                 "cargo build --locked -p openui-libretro"))))))

(defvar openui--session-preview-directory nil
  "Per-session temporary directory generated for OpenUI previews.")

(defun openui--preview-base-directory ()
  "Return the base directory used for generated preview output.
The default is a randomly named directory created securely once per Emacs
session.  A customized `openui-preview-directory' is used verbatim after
expansion instead."
  (if openui-preview-directory
      (expand-file-name openui-preview-directory temporary-file-directory)
    (or openui--session-preview-directory
        (setq openui--session-preview-directory
              (make-temp-file
               (expand-file-name "openui-emacs-preview-" temporary-file-directory)
               t)))))

(defun openui--preview-output-directory ()
  "Return the output directory used by `openui-preview'."
  (expand-file-name "frames" (openui--preview-base-directory)))

(defun openui--validate-output-directory ()
  "Return the output directory available to custom validation commands."
  (expand-file-name "validate" (openui--preview-base-directory)))

(defun openui--run-output-directory ()
  "Return the output directory available to custom run commands."
  (expand-file-name "run" (openui--preview-base-directory)))

(defun openui--substitute-command (part file output-directory root)
  "Expand %f, %o, and %r in PART as literal process arguments.
FILE, OUTPUT-DIRECTORY, and ROOT supply those values."
  (when (and (string-match-p "%r" part) (not root))
    (user-error "OpenUI command uses %%r, but no kui repository root was found"))
  (replace-regexp-in-string
   "%[for]"
   (lambda (match)
     (cond
      ((string= match "%f") file)
      ((string= match "%o") output-directory)
      (t (or root ""))))
   part nil t))

(defun openui--expand-command (template file output-directory root)
  "Expand custom command TEMPLATE for FILE and OUTPUT-DIRECTORY.
ROOT replaces %r when present."
  (unless (openui--string-list-p template)
    (user-error "OpenUI command must be a nonempty list of strings"))
  (let ((saw-file nil)
        (command nil))
    (dolist (part template)
      (when (string-match-p "%f" part)
        (setq saw-file t))
      (push (openui--substitute-command part file output-directory root) command))
    (setq command (nreverse command))
    (if saw-file command (append command (list file)))))

(defun openui--clear-buffer (buffer)
  "Erase BUFFER and make it writable."
  (with-current-buffer buffer
    (let ((inhibit-read-only t))
      (erase-buffer)
      (setq buffer-read-only nil)))
  buffer)

(defun openui--finish-output-buffer (buffer)
  "Move BUFFER to its beginning and make it read-only."
  (with-current-buffer buffer
    (goto-char (point-min))
    (setq buffer-read-only t))
  buffer)

(defun openui--run-command (name command)
  "Run COMMAND synchronously without a shell and collect its output.
NAME labels the output buffers.  Return (STATUS OUTPUT-BUFFER
STDERR-BUFFER EXPANDED-COMMAND).  COMMAND is a list of strings, so spaces
and metacharacters in paths are process data rather than shell syntax."
  (unless (openui--string-list-p command)
    (user-error "OpenUI command for %s is not a nonempty list of strings" name))
  (let* ((program (openui--resolve-program (car command)))
         (output-buffer (openui--clear-buffer
                         (get-buffer-create (format "*OpenUI %s output*" name))))
         (stderr-buffer (openui--clear-buffer
                         (get-buffer-create (format "*OpenUI %s stderr*" name))))
         (stderr-file (make-temp-file "openui-stderr-"))
         (status nil))
    (unwind-protect
        (progn
          (let ((coding-system-for-read 'utf-8)
                (coding-system-for-write 'utf-8))
            (setq status
                  (apply #'call-process program nil
                         (list output-buffer stderr-file) nil
                         (cdr command))))
          (when (file-exists-p stderr-file)
            (with-current-buffer stderr-buffer
              (let ((coding-system-for-read 'utf-8-unix))
                (insert-file-contents stderr-file)))))
      (ignore-errors (delete-file stderr-file)))
    (openui--finish-output-buffer output-buffer)
    (openui--finish-output-buffer stderr-buffer)
    (list status output-buffer stderr-buffer (cons program (cdr command)))))

(defun openui--buffer-text (buffer)
  "Return the full text of BUFFER."
  (with-current-buffer buffer
    (buffer-string)))

(defun openui--shell-quoted-command (command)
  "Return COMMAND rendered only for display, with shell-style quoting."
  (mapconcat #'shell-quote-argument command " "))

(defun openui--diagnostic-coding-system ()
  "Return the encoding of the source bytes passed to the last host command."
  (if (and buffer-file-name
           (not (buffer-modified-p))
           (file-exists-p buffer-file-name))
      buffer-file-coding-system
    'utf-8-unix))

(defun openui--maybe-goto-diagnostic (text)
  "Move to a byte offset in TEXT when hosts report one as `@byte N'."
  (when (string-match "@byte \\([0-9]+\\)" text)
    (let* ((offset (string-to-number (match-string 1 text)))
           (coding (openui--diagnostic-coding-system))
           (position
            (or (and (fboundp 'filepos-to-bufferpos)
                     (ignore-errors
                       (filepos-to-bufferpos offset 'exact coding)))
                (byte-to-position (1+ offset)))))
      (when position
        (goto-char position)))))

(defun openui--show-error (status output-buffer stderr-buffer command context)
  "Populate and display `*OpenUI errors*' for a failed command.
STATUS, OUTPUT-BUFFER, STDERR-BUFFER, COMMAND, and CONTEXT describe the
failure.  Signal a concise `user-error' after preparing the detailed
buffer."
  (let ((error-buffer (openui--clear-buffer (get-buffer-create "*OpenUI errors*")))
        (stdout (openui--buffer-text output-buffer))
        (stderr (openui--buffer-text stderr-buffer)))
    (with-current-buffer error-buffer
      (insert (format "%s failed with exit status %s\n\n" context status))
      (insert "+ " (openui--shell-quoted-command command) "\n\n")
      (unless (zerop (length stderr))
        (insert "stderr:\n" stderr)
        (unless (string-suffix-p "\n" stderr)
          (insert "\n"))
        (insert "\n"))
      (unless (zerop (length stdout))
        (insert "stdout:\n" stdout)
        (unless (string-suffix-p "\n" stdout)
          (insert "\n"))))
    (openui--finish-output-buffer error-buffer)
    (display-buffer error-buffer)
    (openui--maybe-goto-diagnostic (concat stderr stdout))
    (user-error "%s failed with exit status %s; see *OpenUI errors*" context status)))

(defun openui--current-source-file ()
  "Return (FILE TEMPORARY-P) for the current buffer's exact contents."
  (if (and buffer-file-name
           (not (buffer-modified-p))
           (file-exists-p buffer-file-name))
      (list (expand-file-name buffer-file-name) nil)
    (list (make-temp-file "openui-" nil ".oui") t)))

(defmacro openui--with-source-file (variable &rest body)
  "Bind VARIABLE to a file with the buffer contents and evaluate BODY.
When the visited file is unmodified the original path is used.  Modified or
unvisited buffers are written to a temporary UTF-8 file which is deleted
after BODY exits."
  (declare (indent 1) (debug (symbolp body)))
  (let ((source-var (make-symbol "source"))
        (temporary-var (make-symbol "temporary-p")))
    `(let* ((,source-var (openui--current-source-file))
            (,variable (car ,source-var))
            (,temporary-var (cadr ,source-var)))
       (unwind-protect
           (progn
             (when ,temporary-var
               (let ((coding-system-for-write 'utf-8-unix))
                 (write-region nil nil ,variable nil 'silent)))
             ,@body)
         (when ,temporary-var
           (ignore-errors (delete-file ,variable)))))))

;;; Commands

(defun openui--validate-command (file output-directory root)
  "Build the validation command for FILE.
OUTPUT-DIRECTORY and ROOT are available to custom command templates."
  (if openui-validate-command
      (openui--expand-command openui-validate-command file output-directory root)
    (list (openui--checker-executable) file)))

(defun openui--build-run-command (file output-directory root)
  "Build the terminal-renderer command for FILE.
OUTPUT-DIRECTORY and ROOT are available to custom command templates."
  (if openui-run-command
      (openui--expand-command openui-run-command file output-directory root)
    (list (openui--lua-program) (openui--lua-host) file "--ascii")))

;;;###autoload
(defun openui-validate ()
  "Validate the current OpenUI buffer.
The default validator is the repository's openui-check Rust example.  On
failure, stderr/stdout are collected in `*OpenUI errors*' and point moves
to a reported byte offset when the host provides one."
  (interactive)
  (openui--with-source-file file
    (let* ((root (openui--find-repository-root))
           (output-directory (openui--validate-output-directory))
           (command (openui--validate-command file output-directory root))
           (result nil)
           (status nil))
      (make-directory output-directory t)
      (setq result (openui--run-command "validate" command)
            status (car result))
      (if (and (integerp status) (zerop status))
          (message "OpenUI validation passed")
        (openui--show-error status (nth 1 result) (nth 2 result) (nth 3 result)
                            "OpenUI validation")))))

;;;###autoload
(defun openui-run ()
  "Render the current OpenUI buffer with the repository's Lua host.
The Lua host covers the general evaluator subset; kernel effects and
streaming extensions are not executed.  Terminal output is displayed in
`*OpenUI run output*'."
  (interactive)
  (openui--with-source-file file
    (let* ((root (openui--find-repository-root))
           (output-directory (openui--run-output-directory))
           (command (openui--build-run-command file output-directory root))
           (result nil)
           (status nil))
      (make-directory output-directory t)
      (setq result (openui--run-command "run" command)
            status (car result))
      (if (and (integerp status) (zerop status))
          (display-buffer (nth 1 result))
        (openui--show-error status (nth 1 result) (nth 2 result) (nth 3 result)
                            "OpenUI run")))))

(defun openui--libretro-preview-command (file output-directory)
  "Build the default libretro preview command for FILE.
OUTPUT-DIRECTORY receives the generated PNG frames."
  (list (openui--python-program)
        (openui--libretro-host)
        (openui--libretro-core-directory)
        file
        "--frames" (number-to-string openui-preview-frames)
        "--out" output-directory))

(defun openui--preview-command (file output-directory root)
  "Build the preview command for FILE and OUTPUT-DIRECTORY.
ROOT replaces %r in custom command templates."
  (if openui-preview-command
      (openui--expand-command openui-preview-command file output-directory root)
    (openui--libretro-preview-command file output-directory)))

(defun openui--first-preview-frame (directory)
  "Return the first PNG frame in DIRECTORY, or nil."
  (car (sort (directory-files directory t "\\.png\\'") #'string-lessp)))

(defun openui--preview-image-available-p ()
  "Return non-nil when Emacs can display PNG images in this session."
  (and openui-preview-open-image
       (display-images-p)
       (fboundp 'image-type-available-p)
       (image-type-available-p 'png)))

(defun openui--display-preview-image (frame output-directory)
  "Display FRAME, or leave a path-bearing fallback in `*OpenUI preview*'.
OUTPUT-DIRECTORY is shown in the fallback text."
  (let ((buffer (openui--clear-buffer (get-buffer-create "*OpenUI preview*"))))
    (with-current-buffer buffer
      (if (openui--preview-image-available-p)
          (insert-image (create-image frame 'png nil)
                        (format "OpenUI preview frame %s" frame))
        (insert (format "OpenUI preview frames are in %s\nFirst frame: %s\n"
                        output-directory frame)))
      (goto-char (point-min))
      (setq buffer-read-only t))
    (when openui-preview-open-image
      (display-buffer buffer))
    (message "OpenUI preview frame: %s" frame)))

;;;###autoload
(defun openui-preview ()
  "Render the current OpenUI buffer as PNG frames and display one frame.
The default renderer is the repository's libretro host.  Host programs in
the OpenUI language do not necessarily accept every desktop example; when a
file cannot be evaluated, its complete host output is placed in `*OpenUI
errors*'.  PNG output is written below a randomly named per-session
temporary directory unless `openui-preview-directory' is customized."
  (interactive)
  (openui--with-source-file file
    (let* ((root (openui--find-repository-root))
           (output-directory (openui--preview-output-directory))
           (command (openui--preview-command file output-directory root))
           (result nil)
           (status nil)
           (frame nil))
      (make-directory output-directory t)
      (setq result (openui--run-command "preview" command)
            status (car result))
      (if (and (integerp status) (zerop status))
          (progn
            (setq frame (openui--first-preview-frame output-directory))
            (if frame
                (openui--display-preview-image frame output-directory)
              (user-error "OpenUI preview produced no PNG frames in %s" output-directory)))
        (openui--show-error status (nth 1 result) (nth 2 result) (nth 3 result)
                            "OpenUI preview")))))

;;; Mode definition

(defvar openui-mode-map
  (let ((map (make-sparse-keymap)))
    (define-key map (kbd "C-c C-c") #'openui-validate)
    (define-key map (kbd "C-c C-r") #'openui-run)
    (define-key map (kbd "C-c C-p") #'openui-preview)
    map)
  "Keymap for `openui-mode'.")

;;;###autoload
(define-derived-mode openui-mode prog-mode "OpenUI"
  "Major mode for kui OpenUI Lang (`.oui') files.

\\{openui-mode-map}"
  :syntax-table openui-mode-syntax-table
  :group 'openui
  (setq-local font-lock-defaults '(openui--font-lock-keywords))
  (setq-local comment-start "// ")
  (setq-local comment-end "")
  (setq-local comment-start-skip "\\(?://+\\|#+\\)\\s-*")
  (setq-local comment-use-syntax t)
  (setq-local indent-line-function #'openui-indent-line)
  (setq-local imenu-generic-expression openui--imenu-expression)
  (setq-local outline-regexp "^\\s-*\\$?[A-Za-z_][A-Za-z0-9_]*\\s-*=")
  (setq-local outline-level (lambda () 1))
  (setq-local electric-indent-chars (append "()[]{}\n" electric-indent-chars)))

;;;###autoload
(add-to-list 'auto-mode-alist '("\\.oui\\'" . openui-mode))

(provide 'openui)
;;; openui.el ends here
