;;; moth-ts-font.el --- Native Font Lock for Moth -*- lexical-binding: t; -*-

;;; Commentary:
;; Map the shared syntax roles to native faces and clip each guest capture
;; to the authored pieces of its own parser body.

;;; Code:

(require 'json)
(require 'rx)
(require 'treesit nil t)

(declare-function moth-ts--content-range-vector "moth-ts-guests" (parser))
(declare-function moth-ts--first-overlapping-range "moth-ts-guests" (ranges start))
(declare-function moth-ts--generic-listing-p "moth-ts-guests" (node))

(defconst moth-ts--role-faces
  '((font-lock-comment-face comment)
    (font-lock-doc-face comment.documentation markup.link.label text.reference)
    (font-lock-doc-markup-face markup.heading markup.list text.title)
    (font-lock-warning-face error tag.error comment.todo)
    (font-lock-keyword-face conditional keyword keyword.conditional keyword.exception
                            keyword.import keyword.repeat keyword.return keyword.type
                            storageclass type.qualifier)
    (font-lock-preprocessor-face keyword.directive module module.builtin)
    (font-lock-operator-face keyword.operator operator)
    (font-lock-bracket-face punctuation.bracket)
    (font-lock-delimiter-face delimiter punctuation.delimiter)
    (font-lock-misc-punctuation-face punctuation.special)
    (font-lock-string-face character string string.special string.special.path)
    (font-lock-escape-face escape string.escape)
    (font-lock-number-face float number number.float)
    (font-lock-constant-face boolean constant constant.builtin constant.enum label)
    (font-lock-type-face constructor type type.builtin type.definition type.parameter type.trait)
    (font-lock-function-name-face function function.method tag)
    (font-lock-function-call-face function.call function.method.call)
    (font-lock-builtin-face function.builtin function.macro function.special variable.builtin)
    (font-lock-variable-name-face parameter variable variable.parameter)
    (font-lock-property-name-face attribute property string.special.key)
    (font-lock-property-use-face field variable.member)
    (bold markup.strong text.strong)
    (italic markup.italic text.emphasis)
    (fixed-pitch markup.raw text.literal)
    (link markup.link.url text.uri)))

(defun moth-ts--fontify (face node override start end)
  (let ((start (max start (treesit-node-start node)))
        (end (min end (treesit-node-end node))))
    (when (< start end)
      (let ((parser (treesit-node-parser node)))
        (if (eq parser treesit-primary-parser)
            (treesit-fontify-with-override start end face override)
          ;; A guest node may span holes. Even some included ranges are anchors,
          ;; so clip to the independently projected authored content.
          (let* ((ranges (moth-ts--content-range-vector parser))
                 (index (moth-ts--first-overlapping-range ranges start))
                 (count (length ranges)))
            (while (and (< index count) (< (car (aref ranges index)) end))
              (let ((range (aref ranges index)))
                (treesit-fontify-with-override
                 (max start (car range)) (min end (cdr range)) face override))
              (setq index (1+ index)))))))))

(defconst moth-ts--capture-names
  (let ((captures (make-hash-table :test #'equal)))
    (dolist (mapping moth-ts--role-faces)
      (dolist (role (cdr mapping))
        (let* ((face (car mapping))
               (name (concat "moth-ts--fontify-" (symbol-name role))))
          (fset (intern name)
                (lambda (node override start end &rest _)
                  ;; Unquoted template text is neutral; a guest owns its faces.
                  (unless (and (eq role 'string)
                               (equal (treesit-node-type node) "template_text"))
                    ;; Keep fallback faces below specific roles regardless of
                    ;; the capture order Emacs returns for the same node.
                    (moth-ts--fontify face node
                                      (if (memq role '(variable string property variable.member
                                                               function.call))
                                          'append override)
                                      start end))))
          (puthash (concat "@" (symbol-name role)) (concat "@" name) captures))))
    captures))

(defun moth-ts--not-project-p (node)
  (not (equal (treesit-node-text node t) "@project")))

(defun moth-ts--not-css-custom-value-p (node)
  (not (string-prefix-p "--" (treesit-node-text node t))))

(defconst moth-ts--query-tokens
  (rx-let ((quoted (seq "\"" (* (or (not (any "\"\\")) (seq "\\" anything))) "\""))
           (capture (seq "@" (+ (any "a-zA-Z0-9_.-"))))
           (gap (+ (any " \t\r\n"))))
    (rx (or
         ;; The pinned JS/TS queries require a locals pass for these two
         ;; builtin classifications. Omit the whole pattern without it.
         (group
          "((identifier)" gap (or "@variable.builtin" "@function.builtin") gap
          "(" (or "#match?" "#eq?") gap capture gap quoted ")" gap
          "(#is-not? local))")
         (seq "(" (group (or "#match?" "#not-match?" "#not-eq?")) gap
              (group capture) gap (group quoted) ")")
         (group capture)
         quoted (seq ";" (* nonl))))))

(defun moth-ts--emacs-regexp (pattern)
  ;; Only the shared queries' concrete regexp dialect differences: absolute
  ;; anchors, bare groups and alternation, and ASCII digits inside two classes.
  (replace-regexp-in-string
   (rx (or "^" "$" "(" ")" "|" "\\d"))
   (lambda (syntax)
     (pcase syntax
       ("^" "\\`")
       ("$" "\\'")
       ("\\d" "0-9")
       (_ (concat "\\" syntax))))
   pattern t t))

(defun moth-ts--capture-name (capture)
  (or (gethash capture moth-ts--capture-names)
      ;; `none', `embedded', `text' and `spell' have no syntax face here.
      (concat "@moth-ts--unfontified-" (substring capture 1))))

(defun moth-ts--adapt-query (query)
  (let ((case-fold-search nil))
    (replace-regexp-in-string
     moth-ts--query-tokens
     (lambda (token)
       (let ((predicate (match-string 2 token))
             (capture (match-string 3 token))
             (value (match-string 4 token)))
         (cond
          ((match-string 1 token) "")
          ((match-string 5 token) (moth-ts--capture-name token))
          (predicate
           (let ((capture (moth-ts--capture-name capture))
                 (value (json-parse-string value)))
             (pcase (list predicate value)
               (`("#match?" ,pattern)
                (format "(#match? %s %s)" capture
                        (json-serialize (moth-ts--emacs-regexp pattern))))
               ('("#not-eq?" "@project")
                (format "(#pred? moth-ts--not-project-p %s)" capture))
               ('("#not-match?" "^--")
                (format "(#pred? moth-ts--not-css-custom-value-p %s)" capture))
               (_ (error "Unsupported Moth query predicate: %s" token)))))
          (t token))))
     query t t)))

(defun moth-ts--fontify-generic-listing (node override start end &rest _)
  (when (moth-ts--generic-listing-p node)
    (moth-ts--fontify 'fixed-pitch node override start end)))

(defun moth-ts--font-lock-rules (language query-file)
  (let ((query (with-temp-buffer
                 (insert-file-contents query-file)
                 (moth-ts--adapt-query (buffer-string)))))
    (when (memq language '(moth-ts-moth moth-ts-mtf))
      (setq query (concat query "
(construction
  head: (construction_head formatter: (code_directive !operand))
  body: (listing_body) @moth-ts--fontify-generic-listing)\n")))
    (treesit-font-lock-rules
     :language language :feature 'syntax :override 'prepend
     (treesit-query-compile language query t))))

(defun moth-ts--fontify-parsers (parsers start end &optional loudly)
  "Fontify START to END with native settings for the selected PARSERS."
  ;; The default native driver gets every parser's root before filtering by
  ;; language. The guest wrapper already knows which bodies touch this region.
  (when loudly (message "Fontifying region: %s-%s" start end))
  (font-lock-unfontify-region start end)
  (with-silent-modifications
    (dolist (parser parsers)
      (let ((language (treesit-parser-language parser)))
        (dolist (setting treesit-font-lock-settings)
          (when (and (eq language (treesit-font-lock-setting-language setting))
                     (eq t (treesit-font-lock-setting-enable setting)))
            (let ((override (treesit-font-lock-setting-override setting)))
              (dolist (capture (treesit-query-capture
                                parser (treesit-font-lock-setting-query setting) start end))
                (let ((handler (car capture))
                      (node (cdr capture)))
                  (cond
                   ((facep handler) (moth-ts--fontify handler node override start end))
                   ((functionp handler) (funcall handler node override start end)))))))))))
  `(jit-lock-bounds ,start . ,end))

(provide 'moth-ts-font)
;;; moth-ts-font.el ends here
