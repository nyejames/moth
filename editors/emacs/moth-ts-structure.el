;;; moth-ts-structure.el --- Native CST editing for Moth -*- lexical-binding: t; -*-

(require 'rx)
(require 'treesit)

(defcustom moth-ts-indent-offset 4
  "Number of columns to indent inside a Moth or MON form."
  :type 'natnum
  :safe #'natnump
  :group 'moth-ts)
(make-variable-buffer-local 'moth-ts-indent-offset)

(defconst moth-ts--expression-lists
  '("arguments" "construction" "grouped_expression" "record"))
(defconst moth-ts--source-lists
  (append '("callback_signature" "catch_body" "closure_expression" "collection_type"
            "fixed_collection_type" "map_type" "option_pattern" "pattern_payload"
            "statement_block" "type_body")
          moth-ts--expression-lists))
(defconst moth-ts--mon-lists '("arguments" "map" "record" "sequence"))
(defconst moth-ts--source-indent-forms
  (append '("function_definition" "trait_declaration" "match_expression"
            "select_statement" "match_arm" "when_arm" "match_else_arm")
          moth-ts--source-lists))

(defconst moth-ts--source-definitions
  (rx string-start (or "function_definition" "custom_type_declaration"
                      "generic_declaration" "trait_declaration" "type_alias")
      string-end))
(defconst moth-ts--opaque-indent-nodes
  '("template_file" "template_body" "template_text" "listing_body" "ERROR"))

(defun moth-ts--formatter-name (node)
  (when-let* ((head (treesit-node-child-by-field-name node "head"))
              (formatter (treesit-node-child-by-field-name head "formatter")))
    (treesit-node-text formatter t)))

(defun moth-ts--definition-name (node)
  (when-let* ((name (treesit-node-child-by-field-name node "name")))
    (treesit-node-text name t)))

(defun moth-ts--top-level-binding-p (node)
  (let ((parent (treesit-node-parent node)))
    (when (equal (treesit-node-type parent) "annotated_declaration")
      (setq parent (treesit-node-parent parent)))
    (equal (treesit-node-type parent) "source_file")))

(defun moth-ts--list-types (language)
  (pcase language
    ('moth-ts-moth moth-ts--source-lists)
    ('moth-ts-mtf moth-ts--expression-lists)
    ('moth-ts-mon moth-ts--mon-lists)))

(defun moth-ts--indent-rule (node parent bol)
  "Return the native indentation anchor and offset for NODE at BOL."
  (let* ((language (treesit-parser-language treesit-primary-parser))
         (containers (if (eq language 'moth-ts-moth)
                         moth-ts--source-indent-forms
                       (moth-ts--list-types language)))
         (type (treesit-node-type node))
         (form parent))
    ;; A literal opener has its whitespace outside the literal.  A
    ;; containing string node encountered below instead means interior text.
    (unless (member type moth-ts--opaque-indent-nodes)
      (catch 'indent
        (while form
          (let ((kind (treesit-node-type form)))
            (when (or (member kind moth-ts--opaque-indent-nodes)
                      (member kind '("string" "character")))
              (throw 'indent nil))
            ;; Whitespace after a template colon belongs to the body, even
            ;; on the line with its closing bracket or after a recovery.
            (when (equal kind "construction")
              (when-let* ((separator (treesit-node-child-by-field-name form "separator")))
                (when (>= bol (treesit-node-end separator))
                  (throw 'indent nil))))
            (cond
             ((member kind containers)
              (throw 'indent
                     (cons (save-excursion
                             (goto-char (treesit-node-start form))
                             (back-to-indentation)
                             (point))
                           (if (and (treesit-node-eq form parent)
                                    (or (member type '("}" "]" ")" "else_clause"))
                                        (and (equal type ":")
                                             (equal kind "function_definition"))
                                        (and (equal type "|")
                                             (> bol (treesit-node-start form)))))
                               0
                             moth-ts-indent-offset))))
             ((member kind '("source_file" "document"))
              (throw 'indent (cons (point-min) 0)))))
          (setq form (treesit-node-parent form)))
        nil))))

(defvar moth-ts--tab-bounds nil
  "Accessible positions before native TAB widens the buffer.")

(defun moth-ts-indent-for-tab (&optional arg)
  "Indent like native TAB, preserving the accessible indentation bounds."
  (interactive "P")
  (let ((moth-ts--tab-bounds (when (buffer-narrowed-p)
                               (cons (point-min) (point-max)))))
    (indent-for-tab-command arg)))

(defun moth-ts--indent-line ()
  "Indent the current line with its full CST context."
  (let ((bounds (or moth-ts--tab-bounds
                    (when (buffer-narrowed-p) (cons (point-min) (point-max))))))
    (save-restriction
      (widen)
      (when (or (null bounds)
                (and (>= (line-beginning-position) (car bounds))
                     (<= (save-excursion (back-to-indentation) (point)) (cdr bounds))))
        (treesit-indent)))))

(defun moth-ts--indent-region (beg end)
  "Indent the requested region with its full CST context."
  (save-restriction
    (widen)
    (save-excursion
      (goto-char beg)
      (unless (bolp)
        (forward-line 1)
        (setq beg (point)))
      (goto-char end)
      (unless (bolp)
        (let ((line-start (line-beginning-position)))
          (back-to-indentation)
          (when (> (point) end)
            (setq end line-start)))))
    (when (< beg end)
      (treesit-indent-region beg end))))

(defun moth-ts-mark-node ()
  "Select the smallest Moth or MON CST node at point.
With an active region, expand it to the smallest strictly enclosing node.
Guest text is selected using its host CST boundaries."
  (interactive)
  (unless treesit-primary-parser
    (user-error "No Moth or MON parser is active"))
  (let* ((beg (if (use-region-p) (region-beginning) (point)))
         (end (if (use-region-p) (region-end) beg))
         (node (treesit-node-on beg end treesit-primary-parser t)))
    (while (and node
                (= (treesit-node-start node) beg)
                (= (treesit-node-end node) end))
      (setq node (treesit-node-parent node)))
    (unless node
      (user-error "No enclosing syntax node"))
    (goto-char (treesit-node-start node))
    (push-mark (treesit-node-end node) t t)))

(defun moth-ts--setup-structure (language)
  (setq-local treesit-simple-indent-rules `((,language moth-ts--indent-rule)))
  (setq-local treesit-thing-settings
              `((,language
                 (list ,(concat "\\`" (regexp-opt (moth-ts--list-types language)) "\\'"))
                 (text ,(rx string-start (or "template_text" "listing_body"
                                             "comment" "string" "character") string-end)))))
  (pcase language
    ('moth-ts-moth
     (setq-local treesit-defun-type-regexp moth-ts--source-definitions
                 treesit-defun-name-function #'moth-ts--definition-name
                 treesit-simple-imenu-settings
                 `(("Functions" ,(rx string-start "function_definition" string-end)
                    nil nil)
                   ("Types" ,(rx string-start (or "custom_type_declaration" "generic_declaration"
                                                  "trait_declaration" "type_alias") string-end)
                    nil nil)
                   ("Bindings" ,(rx string-start "binding" string-end)
                    moth-ts--top-level-binding-p nil))))
    ('moth-ts-mtf
     (setq-local treesit-simple-imenu-settings
                 `(("Formatters" ,(rx string-start "construction" string-end)
                    moth-ts--formatter-name moth-ts--formatter-name))))
    ('moth-ts-mon
     (setq-local treesit-simple-imenu-settings
                 `(("Fields" ,(rx string-start "record_field" string-end)
                    nil moth-ts--definition-name))))))

(provide 'moth-ts-structure)
;;; moth-ts-structure.el ends here
