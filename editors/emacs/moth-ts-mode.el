;;; moth-ts-mode.el --- Major modes for Moth, Moth templates and MON -*- lexical-binding: t; -*-

(require 'moth-ts-assets)

(declare-function moth-ts--setup-structure "moth-ts-structure" (language))
(declare-function moth-ts--indent-line "moth-ts-structure" ())
(declare-function moth-ts--indent-region "moth-ts-structure" (beg end))
(declare-function moth-ts-indent-for-tab "moth-ts-structure" (&optional arg))
(declare-function moth-ts--enable-guests "moth-ts-guests" ())
(declare-function moth-ts--disable-guests "moth-ts-guests" ())

(defvar-local moth-ts--owned-root nil
  "Root parser owned by this major mode.")

(defun moth-ts--delete-root ()
  (when-let* ((parser moth-ts--owned-root))
    (setq moth-ts--owned-root nil)
    (when (eq treesit-primary-parser parser)
      (setq treesit-primary-parser nil))
    (when (memq parser (treesit-parser-list nil nil t))
      (treesit-parser-delete parser))))

(defun moth-ts--conservative-comments ()
  ;; Native line-comment commands can span into template text, even when
  ;; point starts in a source expression.  Users can opt in with a mode hook.
  (unless comment-start
    (user-error "Moth comment commands are disabled in mixed source and text")))

(defun moth-ts--native-setup ()
  ;; The pinned native setup deletes every visible overlay while cleaning
  ;; up old parsers.  Hide overlays it does not own, retaining their identity.
  (let ((overlays (mapcar (lambda (overlay)
                           (list overlay (overlay-start overlay) (overlay-end overlay)))
                         (overlays-in (point-min) (point-max)))))
    (unwind-protect
        (progn
          (dolist (entry overlays)
            (delete-overlay (car entry)))
          (treesit-major-mode-setup))
      (save-restriction
        (widen)
        (dolist (entry overlays)
          (apply #'move-overlay entry))))))

(defun moth-ts--setup (language)
  (when-let* ((parser (moth-ts--create-parser language t)))
    (setq-local treesit-primary-parser parser
                moth-ts--owned-root parser)
    (add-hook 'change-major-mode-hook #'moth-ts--delete-root 0 t)
    (add-hook 'kill-buffer-hook #'moth-ts--delete-root 0 t)
    (require 'moth-ts-structure)
    (moth-ts--setup-structure language)
    (moth-ts--configure-font-lock language)
    ;; Native remaps are defaults.  Keep the shared major-mode map live
    ;; and ahead of those defaults, including changes made by mode hooks.
    (let ((parent (current-local-map))
          (fallback (make-sparse-keymap)))
      (use-local-map fallback)
      (moth-ts--native-setup)
      (keymap-set fallback "<remap> <indent-for-tab-command>" #'moth-ts-indent-for-tab)
      (use-local-map (make-composed-keymap (list parent fallback))))
    (setq-local indent-line-function #'moth-ts--indent-line
                indent-region-function #'moth-ts--indent-region)
    (unless (eq language 'moth-ts-mon)
      (require 'moth-ts-guests)
      (moth-ts--enable-guests)
      (add-hook 'change-major-mode-hook #'moth-ts--disable-guests -10 t)
      (add-hook 'kill-buffer-hook #'moth-ts--disable-guests -10 t))))

;;;###autoload
(define-derived-mode moth-ts-mode prog-mode "Moth"
  "Major mode for Moth source files."
  (setq-local comment-start nil
              comment-setup-function #'moth-ts--conservative-comments)
  (moth-ts--setup 'moth-ts-moth))

;;;###autoload
(define-derived-mode moth-template-ts-mode text-mode "Moth Template"
  "Major mode for Moth template files."
  (setq-local comment-start nil
              comment-setup-function #'moth-ts--conservative-comments)
  (moth-ts--setup 'moth-ts-mtf))

(defvar mon-ts-mode-syntax-table
  (let ((table (make-syntax-table)))
    (modify-syntax-entry ?_ "w" table)
    (modify-syntax-entry ?' "\"" table)
    (modify-syntax-entry ?- ". 12" table)
    (modify-syntax-entry ?\n ">" table)
    (modify-syntax-entry ?\r ">" table)
    table))

;;;###autoload
(define-derived-mode mon-ts-mode prog-mode "MON"
  "Major mode for MON data files."
  (setq-local comment-start "-- "
              comment-end ""
              comment-start-skip "--[ \t]*")
  (moth-ts--setup 'moth-ts-mon))

;;;###autoload
(progn
  (add-to-list 'auto-mode-alist '("\\.moth\\'" . moth-ts-mode) t)
  (add-to-list 'auto-mode-alist '("\\.mtf\\'" . moth-template-ts-mode) t)
  (add-to-list 'auto-mode-alist '("\\.mon\\'" . mon-ts-mode) t))

(provide 'moth-ts-mode)
;;; moth-ts-mode.el ends here
