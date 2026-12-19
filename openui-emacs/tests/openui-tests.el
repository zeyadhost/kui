;;; openui-tests.el --- ERT tests for openui.el -*- lexical-binding: t; -*-

;; Copyright (C) 2026 kui contributors
;; SPDX-License-Identifier: MIT

;;; Commentary:

;; Run from the repository root with:
;;
;;   emacs -Q --batch -L openui-emacs \
;;     -l openui-emacs/tests/openui-tests.el \
;;     -f ert-run-tests-batch-and-exit

;;; Code:

(require 'ert)
(require 'imenu)
(add-to-list 'load-path
             (expand-file-name ".."
                               (file-name-directory
                                (or load-file-name buffer-file-name default-directory))))
(require 'openui)

(defun openui-test--ppss-at-end (text)
  "Return the parse state at the end of TEXT in `openui-mode'."
  (with-temp-buffer
    (openui-mode)
    (insert text)
    (syntax-ppss (point-max))))


(defun openui-test--sample-file ()
  "Return the demo `.oui' file in this repository."
  (expand-file-name "openui-emacs/examples/openui-emacs-demo.oui" (openui--library-root)))

(defmacro openui-test--with-sample-buffer (&rest body)
  "Visit the demo file in a temporary current buffer and evaluate BODY."
  (declare (indent 0))
  `(let ((buffer (find-file-noselect (openui-test--sample-file))))
     (unwind-protect
         (with-current-buffer buffer
           ,@body)
       (kill-buffer buffer))))

(ert-deftest openui-syntax-line-comments ()
  (should (nth 4 (openui-test--ppss-at-end "root = Text(\"x\") // comment")))
  (should (nth 4 (openui-test--ppss-at-end "root = Text(\"x\") # comment")))
  (should-not (nth 4 (openui-test--ppss-at-end "root = Text(1 / 2)"))))

(ert-deftest openui-syntax-strings ()
  (with-temp-buffer
    (openui-mode)
    (insert "root = Text(\"abc\") // comment")
    (goto-char (point-min))
    (search-forward "bc")
    (should (nth 3 (syntax-ppss))))
  (with-temp-buffer
    (openui-mode)
    (insert "root = Text('single quoted')")
    (goto-char (point-min))
    (search-forward "quoted")
    (should (nth 3 (syntax-ppss)))))

(ert-deftest openui-indent-nested-delimiters ()
  (let ((input (concat "root = Window(\"Demo\", 640, 480, [\n"
                       "Column([\n"
                       "Text(\"hello\")\n"
                       "])\n"
                       "])\n"))
        (expected (concat "root = Window(\"Demo\", 640, 480, [\n"
                          "  Column([\n"
                          "    Text(\"hello\")\n"
                          "  ])\n"
                          "])\n")))
    (with-temp-buffer
      (openui-mode)
      (insert input)
      (indent-region (point-min) (point-max))
      (should (equal (buffer-string) expected)))))

(ert-deftest openui-indent-operator-continuation ()
  (with-temp-buffer
    (openui-mode)
    (insert "title = \"one\" +\n\"two\"\n")
    (indent-region (point-min) (point-max))
    (should (equal (buffer-string) "title = \"one\" +\n  \"two\"\n"))))

(ert-deftest openui-font-lock-regexps ()
  (should (string-match openui--component-regexp "Window("))
  (should (equal (match-string 1 "Window(") "Window"))
  (should-not (string-match openui--component-regexp "NotAWindow("))
  (should (string-match openui--pure-function-regexp "@Upper(\"x\")"))
  (should (string-match openui--action-regexp "@Syscall(\"audio.play\")"))
  (should (string-match openui--at-regexp "@CustomExtension()"))
  (should (string-match openui--number-regexp "port = 0x61"))
  (should (equal (match-string 1 "port = 0x61") "0x61")))


(ert-deftest openui-font-lock-applies-faces ()
  (with-temp-buffer
    (openui-mode)
    (insert "root = Window(\"x\")\n// comment\n$count = 1\n")
    (font-lock-ensure)
    (goto-char (point-min))
    (should (eq (get-text-property (point) 'face)
                'font-lock-variable-name-face))
    (search-forward "Window")
    (backward-char)
    (should (eq (get-text-property (point) 'face) 'font-lock-type-face))
    (search-forward "\"x\"")
    (backward-char 2)
    (should (eq (get-text-property (point) 'face) 'font-lock-string-face))
    (forward-line 1)
    (should (memq (get-text-property (point) 'face)
                  '(font-lock-comment-face font-lock-comment-delimiter-face)))))

(ert-deftest openui-imenu-regexps ()
  (let ((statement (assoc "Statements" openui--imenu-expression))
        (variable (assoc "Variables" openui--imenu-expression)))
    (should statement)
    (should variable)
    (should (string-match (nth 1 statement) "root = Text(\"x\")"))
    (should (equal (match-string 1 "root = Text(\"x\")") "root"))
    (should (string-match (nth 1 variable) "$count = 0"))
    (should (equal (match-string 1 "$count = 0") "$count"))))

(ert-deftest openui-imenu-builds-index ()
  (with-temp-buffer
    (openui-mode)
    (insert "$count = 1\nroot = Text(\"x\")\n")
    (let* ((index (imenu--make-index-alist))
           (statements (cdr (assoc "Statements" index)))
           (variables (cdr (assoc "Variables" index))))
      (should (assoc "root" statements))
      (should (assoc "$count" variables)))))

(ert-deftest openui-command-expansion-keeps-arguments-separate ()
  (let ((expanded (openui--expand-command
                   '("tool" "--in" "%f" "--out=%o" "%r")
                   "/tmp/a; touch injected.oui" "/tmp/out dir" "/repo")))
    (should (equal expanded
                   '("tool" "--in" "/tmp/a; touch injected.oui"
                     "--out=/tmp/out dir" "/repo"))))
  (should (equal (openui--expand-command '("tool" "--quiet") "file name.oui" "out" nil)
                 '("tool" "--quiet" "file name.oui")))
  (should-error (openui--expand-command "tool" "file.oui" "out" nil)
                :type 'user-error)
  (should-error (openui--expand-command '("tool" "%r") "file.oui" "out" nil)
                :type 'user-error))

(ert-deftest openui-source-file-writes-unvisited-buffer ()
  (with-temp-buffer
    (insert "root = Text(\"x\")")
    (let ((seen nil))
      (openui--with-source-file file
        (setq seen file)
        (should (file-exists-p file))
        (with-temp-buffer
          (insert-file-contents file)
          (should (equal (buffer-string) "root = Text(\"x\")"))))
      (should-not (file-exists-p seen)))))

(ert-deftest openui-custom-command-placeholders-work ()
  (when (or (executable-find "lua5.4") (executable-find "lua"))
    (let ((openui-validate-command
           '("lua" "%r/openui-lua/run.lua" "%f" "--ascii")))
      (openui-test--with-sample-buffer
        (openui-validate)))))

(ert-deftest openui-run-command-collects-stdout ()
  (let ((echo (executable-find "echo")))
    (when echo
      (let ((result (openui--run-command "test" (list echo "hello world"))))
        (should (= 0 (car result)))
        (should (string-match-p "hello world"
                                (openui--buffer-text (nth 1 result))))))))

(ert-deftest openui-run-command-separates-stderr ()
  (let ((python (executable-find "python3")))
    (when python
      (let ((result (openui--run-command
                     "test" (list python "-c"
                                  "import sys; print('out'); print('err', file=sys.stderr)"))))
        (should (= 0 (car result)))
        (should (string-match-p "out" (openui--buffer-text (nth 1 result))))
        (should (string-match-p "err" (openui--buffer-text (nth 2 result))))))))

(ert-deftest openui-invalid-repository-root-is-an-error ()
  (let ((openui-repository-root "/definitely/missing/kui"))
    (should-error (openui--find-repository-root) :type 'user-error)))

(ert-deftest openui-execution-options-are-not-safe-file-locals ()
  (should-not (safe-local-variable-p 'openui-validate-command '("true")))
  (should-not (safe-local-variable-p 'openui-run-command '("true")))
  (should-not (safe-local-variable-p 'openui-preview-command '("true")))
  (should-not (safe-local-variable-p 'openui-repository-root "/tmp")))

(ert-deftest openui-mode-keys-and-auto-mode ()
  (with-temp-buffer
    (openui-mode)
    (should (eq (key-binding (kbd "C-c C-c")) 'openui-validate))
    (should (eq (key-binding (kbd "C-c C-r")) 'openui-run))
    (should (eq (key-binding (kbd "C-c C-p")) 'openui-preview)))
  (should (eq (cdr (assoc "\\.oui\\'" auto-mode-alist)) 'openui-mode)))


(ert-deftest openui-validate-sample-when-checker-is-built ()
  (let* ((root (openui--library-root))
         (checker (and root (expand-file-name "target/debug/examples/openui-check" root))))
    (when (and checker (file-executable-p checker))
      (openui-test--with-sample-buffer
        (openui-validate)))))

(ert-deftest openui-run-sample-when-lua-is-available ()
  (when (or (executable-find "lua5.4") (executable-find "lua"))
    (openui-test--with-sample-buffer
      (openui-run)
      (with-current-buffer "*OpenUI run output*"
        (should (string-match-p "OpenUI Emacs demo" (buffer-string)))))))

(ert-deftest openui-preview-sample-when-libretro-is-built ()
  (let* ((root (openui--library-root))
         (core (and root (expand-file-name "target/debug/libopenui_libretro.so" root))))
    (when (and core (file-exists-p core))
      (openui-test--with-sample-buffer
        (openui-preview)
        (should (file-exists-p (expand-file-name
                                "frames/frame-000.png"
                                (openui--preview-base-directory))))))))

(ert-deftest openui-library-finds-repository-root ()
  (let ((root (openui--library-root)))
    (should root)
    (should (file-exists-p (expand-file-name "openui-lua/run.lua" root)))))

;;; openui-tests.el ends here
