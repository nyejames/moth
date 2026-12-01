;;; moth-ts-assets.el --- Explicit native assets for Moth -*- lexical-binding: t; -*-

;;; Commentary:
;; Load only requested grammars from the verified installation projection.
;; Opening a buffer never installs or builds a parser.

;;; Code:

(require 'cl-lib)
(require 'json)
(require 'treesit nil t)
(require 'moth-ts-font)

(defgroup moth-ts nil
  "Native editing support for Moth, Moth templates and MON."
  :group 'languages)

(defcustom moth-ts-asset-directory (locate-user-emacs-file "moth-tree-sitter/")
  "Asset directory created by editors/emacs/scripts/install.cjs."
  :type 'directory
  :group 'moth-ts)

(defconst moth-ts--root-ids '((moth-ts-moth . moth) (moth-ts-mtf . mtf) (moth-ts-mon . mon)))
(defvar moth-ts--registries (make-hash-table :test #'equal))
(defvar moth-ts--compiled-settings (make-hash-table :test #'equal))
;; Each installation has a new directory, so a failed asset can be retried there.
(defvar moth-ts--failed-settings (make-hash-table :test #'equal))
(defvar moth-ts--asset-warnings (make-hash-table :test #'equal))
(defvar-local moth-ts--loaded-settings nil)

(defun moth-ts--asset-warning (key message)
  (unless (gethash key moth-ts--asset-warnings)
    (puthash key t moth-ts--asset-warnings)
    (display-warning 'moth-ts message :warning)))

(defun moth-ts--asset-directory ()
  "Return a consistent cache key for the configured asset directory."
  (file-name-as-directory (expand-file-name moth-ts-asset-directory)))

(defun moth-ts--registry (directory)
  (or (gethash directory moth-ts--registries)
      (with-temp-buffer
        (insert-file-contents (expand-file-name "registry.json" directory))
        (puthash directory (json-parse-buffer :object-type 'alist :array-type 'list)
                 moth-ts--registries))))

(defun moth-ts--listing-language (spelling)
  "Return a private guest language for a supported literal SPELLING, or nil."
  (cl-loop for (id . entry) in (moth-ts--registry (moth-ts--asset-directory))
           when (and (alist-get 'symbol entry) (member spelling (alist-get 'aliases entry)))
           return (intern (format "moth-guest-%s" id))))

(defun moth-ts--load-settings (language directory)
  (let* ((id (or (alist-get language moth-ts--root-ids)
                 (and (string-prefix-p "moth-guest-" (symbol-name language))
                      (intern (substring (symbol-name language) (length "moth-guest-"))))))
         (entry (alist-get id (moth-ts--registry directory)))
         (symbol (alist-get 'symbol entry))
         (abi (alist-get 'abi entry))
         (base (expand-file-name (format "native/tree-sitter-%s" id) directory))
         (suffix (pcase system-type ('darwin ".dylib") ('windows-nt ".dll") (_ ".so")))
         (query (expand-file-name (format "queries/%s.scm" id) directory))
         (key (list directory language)))
    (unless symbol (error "No native asset for %s in registry.json" language))
    (dolist (file (list (concat base suffix) query))
      (unless (and (file-regular-p file) (file-readable-p file))
        (error "Missing or unreadable asset %s" file)))
    ;; Use an absolute override instead of resolving a stock or user alias.
    ;; Install it only in the requesting buffer after validating the asset.
    (let* ((overrides (cons (list language base (concat "tree_sitter_" symbol))
                           (assq-delete-all language (copy-sequence treesit-load-name-override-list))))
           (settings
            (let* ((treesit-load-name-override-list overrides)
                   (available (treesit-language-available-p language t)))
              (unless (car available)
                (error "Native loader failed (%s); parser ABI %s, Emacs supports %s–%s"
                       (cadr available) abi
                       (treesit-library-abi-version t) (treesit-library-abi-version)))
              (let ((actual (treesit-language-abi-version language)))
                (unless (eql actual abi)
                  (error "Expected parser ABI %s, loaded ABI %s" abi actual)))
              (or (gethash key moth-ts--compiled-settings)
                  (puthash key (moth-ts--font-lock-rules language query) moth-ts--compiled-settings)))))
      (setq-local treesit-load-name-override-list overrides)
      settings)))

(defun moth-ts--create-parser (language &optional separate tag)
  "Create a native parser for LANGUAGE and TAG.
Do not reuse a parser if SEPARATE is non-nil."
  (cond
   ((not (and (version<= "31.1" emacs-version)
              (fboundp 'treesit-available-p) (treesit-available-p)
              (fboundp 'treesit-language-abi-version) (fboundp 'treesit-node-parser)))
    (moth-ts--asset-warning
     'unsupported
     (concat "Moth requires the native Tree-sitter APIs in GNU Emacs 31.1 or later. "
             "Use a Tree-sitter-enabled build; GNU Emacs 31.1 development fac653279dcb is tested."))
    nil)
   ((and (assq language moth-ts--root-ids)
         (save-restriction
           (widen)
           (> (1- (position-bytes (point-max))) treesit-max-buffer-size)))
    (moth-ts--asset-warning
     'oversize
     "Moth left this buffer editable without Tree-sitter because it exceeds treesit-max-buffer-size.")
    nil)
   (t
    (let* ((directory (moth-ts--asset-directory))
           (key (list directory language))
           (loaded (assq language moth-ts--loaded-settings)))
      (when (or loaded (not (gethash key moth-ts--failed-settings)))
        (condition-case cause
            (progn
              (unless loaded
                (let ((settings (moth-ts--load-settings language directory)))
                  (push (cons language settings) moth-ts--loaded-settings)
                  (unless (assq language moth-ts--root-ids)
                    (setq treesit-font-lock-settings
                          (append treesit-font-lock-settings (copy-tree settings)))
                    (treesit-font-lock-recompute-features nil nil language))))
              (treesit-parser-create language nil separate tag))
          (error
           ;; An error after loading settings may be specific to this buffer.
           (unless (assq language moth-ts--loaded-settings)
             (puthash key t moth-ts--failed-settings))
           (moth-ts--asset-warning
            key
            (format (concat "Cannot load the Moth %s parser: %s. "
                            "Run node editors/emacs/scripts/install.cjs <new-absolute-directory> "
                            "and set moth-ts-asset-directory to that directory.")
                    language (error-message-string cause)))
           nil)))))))

(defun moth-ts--configure-font-lock (root-language)
  "Set up native, buffer-local Font Lock for ROOT-LANGUAGE."
  (setq-local treesit-font-lock-feature-list '((syntax)))
  (setq-local treesit-font-lock-settings (copy-tree (alist-get root-language moth-ts--loaded-settings))))

(provide 'moth-ts-assets)
;;; moth-ts-assets.el ends here
