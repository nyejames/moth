;;; moth-ts-guests.el --- Native guest ranges for Moth -*- lexical-binding: t; -*-

(require 'cl-lib)
(require 'font-lock)
(require 'seq)
(require 'subr-x)
(require 'treesit)
(require 'moth-ts-assets)

(declare-function moth-ts--fontify-parsers "moth-ts-font" (parsers start end &optional loudly))

(cl-defstruct (moth-ts--guest (:constructor moth-ts--make-guest))
  parser start end included content overlays parsed children inline-dirty)

(defvar-local moth-ts--guest-entries nil)
(defvar-local moth-ts--touched-guests nil)
(defvar-local moth-ts--guest-tick nil)
(defvar-local moth-ts--updating-guests nil)
(defvar moth-ts--guest-queries (make-hash-table :test #'eq))

(defun moth-ts--guest-delimiter-p (node type)
  (and node (equal (treesit-node-type node) type)
       (not (treesit-node-check node 'missing))))

(defun moth-ts--guest-range (node)
  (let ((start (treesit-node-start node)) (end (treesit-node-end node)))
    (when (< start end) (cons start end))))

(defun moth-ts--clean-guest-head-p (construction boundary head)
  ;; Recovery in the body or at its close cannot choose a formatter, but
  ;; an ERROR or missing node before the separator can change that choice.
  (and (or (not head)
           (and (moth-ts--guest-delimiter-p head "construction_head")
                (not (treesit-node-check head 'has-error))))
       (or (not (treesit-node-check construction 'has-error))
           (catch 'boundary
             (let ((child (treesit-node-child construction 0)))
               (while child
                 (when (treesit-node-eq child boundary) (throw 'boundary t))
                 (when (or (treesit-node-check child 'missing)
                           (treesit-node-check child 'has-error))
                   (throw 'boundary nil))
                 (setq child (treesit-node-next-sibling child))))))))

(defun moth-ts--markdown-expression-close (construction)
  (catch 'opaque
    (let ((pending (list construction)) first-close)
      (while pending
        (let* ((node (pop pending))
               (open (treesit-node-child-by-field-name node "open"))
               (close (treesit-node-child-by-field-name node "close"))
               (head (treesit-node-child-by-field-name node "head"))
               has-expression)
          (unless (and (moth-ts--guest-delimiter-p open "[")
                       (moth-ts--guest-delimiter-p close "]")
                       (not (treesit-node-child-by-field-name node "separator"))
                       (not (treesit-node-child-by-field-name node "body"))
                       head (moth-ts--clean-guest-head-p node close head))
            (throw 'opaque nil))
          (unless first-close (setq first-close close))
          (dolist (child (treesit-node-children head t))
            (unless (treesit-node-check child 'extra)
              (let ((type (treesit-node-type child)) (value child))
                (when (or (string-suffix-p "_directive" type)
                          (member type '("if_header" "loop_header")))
                  (throw 'opaque nil))
                ;; Only grouping and head-only constructions can transparently
                ;; wrap a child template. Don't infer a call's return value.
                (while (and value (equal (treesit-node-type value) "grouped_expression"))
                  (setq value (treesit-node-child-by-field-name value "value")))
                (unless value (throw 'opaque nil))
                (when (equal (treesit-node-type value) "construction")
                  (push value pending))
                (setq has-expression t))))
          (unless has-expression (throw 'opaque nil))))
      first-close)))

(defun moth-ts--plain-doc-operand-p (operand)
  (let ((owner (treesit-node-parent operand)))
    (while (and owner (equal (treesit-node-type owner) "grouped_expression")
                (treesit-node-eq operand (treesit-node-child-by-field-name owner "value")))
      (setq operand owner
            owner (treesit-node-parent operand)))
    (and owner (equal (treesit-node-type owner) "documentation")
         (treesit-node-eq operand (treesit-node-child-by-field-name owner "operand")))))

(defun moth-ts--body-guest-language (body construction implicit-markdown)
  (when (and construction (equal (treesit-node-type construction) "construction")
             (treesit-node-eq body (treesit-node-child-by-field-name construction "body")))
    (let ((open (treesit-node-child-by-field-name construction "open"))
          (separator (treesit-node-child-by-field-name construction "separator"))
          (head (treesit-node-child-by-field-name construction "head")))
      (when (and (moth-ts--guest-delimiter-p open "[")
                 (moth-ts--guest-delimiter-p separator ":")
                 (moth-ts--clean-guest-head-p construction separator head))
        (let ((formatter (when head (treesit-node-child-by-field-name head "formatter"))))
          (cond
           ((equal (treesit-node-type body) "listing_body")
            ;; Plain listings need no parser. The pinned alias table matches
            ;; authored spelling without evaluating the operand.
            (when (and formatter (equal (treesit-node-type formatter) "code_directive"))
              (let ((operand (treesit-node-child-by-field-name formatter "operand")))
                (cond
                 ((not operand) 'generic)
                 ((equal (treesit-node-type operand) "string")
                  (moth-ts--listing-language (substring (treesit-node-text operand t) 1 -1)))))))
           (formatter
            (pcase (treesit-node-type (treesit-node-child formatter 0))
              ("$html" 'moth-guest-html)
              ("$css" 'moth-guest-css)
              ("$md" 'moth-guest-moth-markdown)))
           ;; Supplied guards and fresh children change composition, not formatting.
           ((and (not (and head
                           (cl-some (lambda (child)
                                      (let ((type (treesit-node-type child)))
                                        (and (string-suffix-p "_directive" type)
                                             (not (member type '("supplied_directive" "fresh_directive"))))))
                                    (treesit-node-children head t))))
                 (or implicit-markdown (moth-ts--plain-doc-operand-p construction)))
            'moth-guest-moth-markdown)))))))

(defun moth-ts--generic-listing-p (body)
  "Return non-nil for an authored `$code' BODY with no operand."
  (eq (moth-ts--body-guest-language body (treesit-node-parent body) nil) 'generic))

(defun moth-ts--markdown-opaque-open (error-node)
  (let* ((first (treesit-node-child error-node 0))
         (open (if (and first (equal (treesit-node-type first) "construction"))
                   (treesit-node-child-by-field-name first "open")
                 first)))
    (when (and open (= (treesit-node-start open) (treesit-node-start error-node)))
      open)))

(defun moth-ts--body-guest-ranges (body language)
  ;; Included ranges can bridge a host hole in the guest tree, but only
  ;; authored direct text owns paint and language-at. Markdown also sees the
  ;; original [] for an expression or [ for an opaque child, never its head.
  (let ((markdown (eq language 'moth-guest-moth-markdown)) included content)
    (if (equal (treesit-node-type body) "listing_body")
        (when-let* ((range (moth-ts--guest-range body)))
          (setq content (list range)))
      (catch 'unsafe-suffix
        (let ((child (treesit-node-child body 0 t)))
          (while child
            (let ((type (treesit-node-type child)))
              (cond
               ((moth-ts--guest-delimiter-p child "template_text")
                (when-let* ((range (moth-ts--guest-range child)))
                  (push range content)
                  (when markdown (push range included))))
               (markdown
                (let ((open (cond
                             ((equal type "construction")
                              (treesit-node-child-by-field-name child "open"))
                             ((equal type "ERROR") (moth-ts--markdown-opaque-open child)))))
                  ;; Never join the two sides of recovery that has no authored
                  ;; bracket. Keep only the safe prefix of this body.
                  (unless (moth-ts--guest-delimiter-p open "[")
                    (throw 'unsafe-suffix nil))
                  (push (moth-ts--guest-range open) included)
                  (when (equal type "construction")
                    (when-let* ((close (moth-ts--markdown-expression-close child)))
                      (push (moth-ts--guest-range close) included)))))))
            (setq child (treesit-node-next-sibling child t))))))
    (setq content (nreverse content))
    (cons (if markdown (nreverse included) content) content)))

(defun moth-ts--markdown-inline-ranges (inline)
  ;; Named children are block continuation prefixes. Preserve authored
  ;; punctuation for the companion but leave those prefixes to the block.
  (let ((start (treesit-node-start inline)) (end (treesit-node-end inline)) ranges)
    (dolist (child (treesit-node-children inline t))
      (let ((prefix-start (treesit-node-start child)))
        (when (< start prefix-start) (push (cons start prefix-start) ranges)))
      (setq start (treesit-node-end child)))
    (when (< start end) (push (cons start end) ranges))
    (nreverse ranges)))

(defun moth-ts--guest-query (language)
  (or (gethash language moth-ts--guest-queries)
      (puthash language
               (treesit-query-compile
                language
                (pcase language
                  ('moth-ts-mtf "(template_file) @body (template_body) @body (listing_body) @body")
                  ('moth-ts-moth "(template_body) @body (listing_body) @body")
                  ('moth-guest-markdown "(inline) @inline")))
               moth-ts--guest-queries)))

(defun moth-ts--flush-guest-overlay (overlay)
  (let ((start (overlay-start overlay)) (end (overlay-end overlay)))
    (when (< start end) (font-lock-flush start end))))

(defun moth-ts--clear-guest-overlays (entry &optional flush)
  (dolist (overlay (moth-ts--guest-overlays entry))
    (when flush (moth-ts--flush-guest-overlay overlay))
    (delete-overlay overlay))
  (setf (moth-ts--guest-overlays entry) nil))

(defun moth-ts--delete-guest (entry &optional flush)
  (moth-ts--clear-guest-overlays entry flush)
  (treesit-parser-delete (moth-ts--guest-parser entry))
  (when (moth-ts--guest-start entry)
    (set-marker (moth-ts--guest-start entry) nil)
    (set-marker (moth-ts--guest-end entry) nil)))

(defun moth-ts--first-overlapping-range (ranges start)
  "Find the first element of sorted RANGES ending after START."
  (let ((lo 0) (hi (length ranges)))
    (while (< lo hi)
      (let ((middle (+ lo (/ (- hi lo) 2))))
        (if (<= (cdr (aref ranges middle)) start)
            (setq lo (1+ middle))
          (setq hi middle))))
    lo))

(defun moth-ts--guest-reparsed (ranges parser)
  ;; A template_text node can retain its host shape while a guest token
  ;; changes beyond the edited line. Reuse the native changed regions.
  (unless (buffer-narrowed-p)
    (when-let* ((entry (and moth-ts--guest-entries (gethash parser moth-ts--guest-entries))))
      (when (moth-ts--guest-parsed entry)
        (let* ((content (moth-ts--guest-content entry))
               (limit (length content)))
          (dolist (changed ranges)
            (let ((i (moth-ts--first-overlapping-range content (car changed))))
              (while (and (< i limit) (< (car (aref content i)) (cdr changed)))
                (let ((part (aref content i)))
                  (font-lock-flush (max (car changed) (car part))
                                   (min (cdr changed) (cdr part))))
                (setq i (1+ i)))))))
      ;; Emacs reports the whole buffer for a parser's first parse.
      (setf (moth-ts--guest-parsed entry) t))))

(defun moth-ts--reusable-guests (entries)
  (let ((reusable (make-hash-table :test #'equal)))
    (dolist (entry entries)
      (let* ((start (moth-ts--guest-start entry))
             (end (moth-ts--guest-end entry))
             (key (list (treesit-parser-language (moth-ts--guest-parser entry))
                        (when start (marker-position start))
                        (when end (marker-position end)))))
        (puthash key (when (eq (gethash key reusable 'absent) 'absent) entry) reusable)))
    reusable))

(defun moth-ts--restore-guest-ranges (entry)
  (let ((parser (moth-ts--guest-parser entry))
        (included (moth-ts--guest-included entry)))
    (unless (equal included (treesit-parser-included-ranges parser))
      ;; Emacs can clip its copy in place on a narrowed parse. Neither the
      ;; full projection nor its authored content belongs to the C parser.
      (treesit-parser-set-included-ranges parser (copy-tree included)))))

(defun moth-ts--sync-guest-overlays (entry content host-parser)
  (let ((parser (moth-ts--guest-parser entry))
        (old (moth-ts--guest-overlays entry))
        overlays)
    (seq-doseq (range content)
      (let* ((start (car range)) (end (cdr range))
             (overlay (pop old)))
        (if overlay
            (unless (and (eql start (overlay-start overlay))
                         (eql end (overlay-end overlay)))
              (moth-ts--flush-guest-overlay overlay)
              (move-overlay overlay start end)
              (font-lock-flush start end))
          (setq overlay (make-overlay start end nil t nil))
          (overlay-put overlay 'treesit-parser parser)
          (overlay-put overlay 'treesit-parser-local-p t)
          (overlay-put overlay 'treesit-host-parser host-parser)
          (when moth-ts--guest-tick (font-lock-flush start end)))
        ;; No native timestamp: this module owns the parser and all of its
        ;; overlays, not the host's per-overlay local-parser collector.
        (push overlay overlays)))
    (dolist (overlay old)
      (moth-ts--flush-guest-overlay overlay)
      (delete-overlay overlay))
    (setf (moth-ts--guest-overlays entry) (nreverse overlays))))

(defun moth-ts--carry-markdown-inlines (entry delta next)
  (dolist (child (moth-ts--guest-children entry))
    (puthash (moth-ts--guest-parser child) child next)
    (cond
     ((moth-ts--guest-inline-dirty entry)
      (moth-ts--clear-guest-overlays child t)
      (setf (moth-ts--guest-content child) nil))
     ((/= delta 0)
      (let ((ranges (mapcar (lambda (r) (cons (+ delta (car r)) (+ delta (cdr r))))
                            (moth-ts--guest-included child))))
        (setf (moth-ts--guest-included child) ranges
              (moth-ts--guest-content child) (vconcat ranges))
        (moth-ts--restore-guest-ranges child))))))

(defun moth-ts--same-shifted-projection-p (previous included)
  ;; An edit before an unrelated body shifts all its intervals together.
  ;; Do not reparse that body just because its absolute positions moved.
  (let ((delta (- (caar included) (caar previous))))
    (while (and previous included
                (= (+ delta (caar previous)) (caar included))
                (= (+ delta (cdar previous)) (cdar included)))
      (setq previous (cdr previous)
            included (cdr included)))
    (and (null previous) (null included))))

(defun moth-ts--update-guest (language start end included content host reusable next)
  (let* ((key (list language start end))
         (old (gethash key reusable))
         (entry
          (or old
              (when-let* ((parser (moth-ts--create-parser language t 'embedded)))
                (treesit-parser-add-notifier parser #'moth-ts--guest-reparsed)
                (treesit-parser-set-embed-level parser (if (eq host treesit-primary-parser) 1 2))
                ;; Identity follows the owner's bracket envelope, not the
                ;; first/last included chunk, which can change at an insert.
                (moth-ts--make-guest :parser parser
                                     :start (when start (copy-marker start t))
                                     :end (when end (copy-marker end))
                                     :inline-dirty (eq language 'moth-guest-markdown))))))
    (when entry
      (remhash key reusable)
      (puthash (moth-ts--guest-parser entry) entry next)
      (let ((previous (moth-ts--guest-included entry))
            (content (vconcat content)))
        (when (moth-ts--guest-children entry)
          ;; A changed host separator can move a listing boundary even
          ;; without a direct edit to its previous authored text.
          (let ((overlay (car (moth-ts--guest-overlays entry)))
                (range (car included)))
            (unless (and (= (car range) (overlay-start overlay))
                         (= (cdr range) (overlay-end overlay)))
              (setf (moth-ts--guest-inline-dirty entry) t)))
          (moth-ts--carry-markdown-inlines entry (- (caar included) (caar previous)) next))
        (setf (moth-ts--guest-included entry) included
              (moth-ts--guest-content entry) content)
        (moth-ts--sync-guest-overlays entry content host)
        (unless (equal previous included)
          (moth-ts--restore-guest-ranges entry)
          ;; Marker ranges are not authored overlays. Changing [] into [
          ;; can invalidate faces without a direct edit to guest text.
          (when (and (moth-ts--guest-parsed entry)
                     (not (moth-ts--same-shifted-projection-p previous included)))
            (puthash (moth-ts--guest-parser entry) t moth-ts--touched-guests))))
      entry)))

(defun moth-ts--refresh-markdown-inlines (entry)
  ;; Only a requested Standard Markdown block needs its native inline query.
  ;; Before-change marks touched listings dirty; edits wholly outside a
  ;; listing just shift its cached children with their native overlays.
  (when (moth-ts--guest-inline-dirty entry)
    (let* ((parser (moth-ts--guest-parser entry))
           (old (moth-ts--guest-children entry))
           (reusable (moth-ts--reusable-guests old))
           (inlines (treesit-query-capture parser (moth-ts--guest-query 'moth-guest-markdown)))
           children)
      (dolist (child old) (remhash (moth-ts--guest-parser child) moth-ts--guest-entries))
      (dolist (capture inlines)
        (let ((inline (cdr capture)))
          (when-let* ((ranges (moth-ts--markdown-inline-ranges inline))
                      (child (moth-ts--update-guest 'moth-guest-markdown-inline
                                                   (treesit-node-start inline) (treesit-node-end inline)
                                                   ranges ranges parser reusable moth-ts--guest-entries)))
            (push child children))))
      (dolist (child old)
        (unless (gethash (moth-ts--guest-parser child) moth-ts--guest-entries)
          (moth-ts--delete-guest child t)))
      (setf (moth-ts--guest-inline-dirty entry) nil
            (moth-ts--guest-children entry) (nreverse children)))))

(defun moth-ts--before-guest-change (start end)
  (save-restriction
    (widen)
    ;; Include insertion points on an authored boundary; the host layout
    ;; will determine whether the inserted text belongs to that guest.
    (dolist (overlay (overlays-in (max (point-min) (1- start)) (min (point-max) (1+ end))))
      (when-let* ((parser (overlay-get overlay 'treesit-parser))
                  (entry (gethash parser moth-ts--guest-entries))
                  ((if (= start end)
                       (<= (overlay-start overlay) start (overlay-end overlay))
                     (and (< (overlay-start overlay) end) (< start (overlay-end overlay))))))
        (when (eq (treesit-parser-language parser) 'moth-guest-markdown)
          (setf (moth-ts--guest-inline-dirty entry) t))
        (when (moth-ts--guest-parsed entry)
          (puthash parser t moth-ts--touched-guests))))))

(defun moth-ts--guest-pre-redisplay (&rest _)
  ;; JIT can skip a previously painted line before requesting any work.
  ;; Reparse touched guests first so their native notifier can clear the
  ;; flag on dependent lines, even if the edited line is not visible.
  (when (and moth-ts--guest-tick (not moth-ts--updating-guests))
    (save-restriction
      (widen)
      (moth-ts--update-guests)
      (when (> (hash-table-count moth-ts--touched-guests) 0)
        (let ((pending moth-ts--touched-guests)
              (moth-ts--updating-guests t))
          (setq moth-ts--touched-guests (make-hash-table :test #'eq))
          (maphash (lambda (parser _)
                     (when-let* ((entry (gethash parser moth-ts--guest-entries))
                                 ((moth-ts--guest-content entry)))
                       (moth-ts--restore-guest-ranges entry)
                       (treesit-parser-root-node parser)))
                   pending))))))

(defun moth-ts--collect-guests (reusable next)
  (let* ((language (treesit-parser-language treesit-primary-parser))
         (implicit-markdown (eq language 'moth-ts-mtf))
         (root (treesit-parser-root-node treesit-primary-parser)))
    (dolist (capture (treesit-query-capture root (moth-ts--guest-query language)))
      (let* ((body (cdr capture))
             (file-body (equal (treesit-node-type body) "template_file"))
             (owner (unless file-body (treesit-node-parent body)))
             (guest-language (if file-body 'moth-guest-moth-markdown
                               (moth-ts--body-guest-language body owner implicit-markdown))))
        (when (and guest-language (not (eq guest-language 'generic)))
          (pcase-let ((`(,included . ,content) (moth-ts--body-guest-ranges body guest-language)))
            (when included
              (moth-ts--update-guest guest-language
                                     (when owner (treesit-node-start owner))
                                     (when owner (treesit-node-end owner))
                                     included content treesit-primary-parser reusable next))))))))

(defun moth-ts--update-guests (&optional _start _end)
  "Refresh the independent guest parsers once per character edit."
  (when (and moth-ts--guest-entries treesit-primary-parser
             (not moth-ts--updating-guests)
             (not (eq moth-ts--guest-tick (buffer-chars-modified-tick))))
    ;; A change to a bracket can change an owner outside the requested region.
    ;; Make one native host query, not a host parse or query for each body.
    (save-restriction
      (widen)
      (let* ((moth-ts--updating-guests t)
             (previous moth-ts--guest-entries)
             (next (make-hash-table :test #'eq))
             (tick (buffer-chars-modified-tick)))
        (unwind-protect
            (progn
              (moth-ts--collect-guests
               (moth-ts--reusable-guests (hash-table-values previous)) next)
              (setq moth-ts--guest-entries next
                    moth-ts--guest-tick tick))
          (if (eq moth-ts--guest-entries next)
              (maphash (lambda (parser entry)
                         ;; A host changed region can stop at the head.
                         ;; Retire and refontify these exact old intervals.
                         (unless (gethash parser next) (moth-ts--delete-guest entry t)))
                       previous)
            (maphash (lambda (parser entry)
                       (unless (gethash parser previous) (moth-ts--delete-guest entry)))
                     next)))))))

(defun moth-ts--content-range-vector (parser)
  "Return the ordered authored interval index for the selected guest PARSER."
  (when-let* ((entry (and moth-ts--guest-entries (gethash parser moth-ts--guest-entries))))
    (moth-ts--guest-content entry)))

(defun moth-ts--content-ranges (parser)
  "Return PARSER's authored guest intervals in buffer character positions."
  (moth-ts--update-guests)
  (when-let* ((entry (and moth-ts--guest-entries (gethash parser moth-ts--guest-entries)))
              (content (moth-ts--guest-content entry)))
    (unless (buffer-narrowed-p) (moth-ts--restore-guest-ranges entry))
    (append content nil)))

(defun moth-ts--language-at (pos)
  "Return the native parser language owning the character at POS."
  (let ((narrowed (buffer-narrowed-p)))
    (save-restriction
      (widen)
      (moth-ts--update-guests)
      (when-let* ((block (car (treesit-local-parsers-at pos 'moth-guest-markdown)))
                  (entry (gethash block moth-ts--guest-entries)))
        (moth-ts--restore-guest-ranges entry)
        (moth-ts--refresh-markdown-inlines entry))
      (when-let* ((parser (car (treesit-parsers-at pos))))
        (unless narrowed
          (when-let* ((entry (gethash parser moth-ts--guest-entries)))
            (moth-ts--restore-guest-ranges entry)))
        (treesit-parser-language parser)))))

(defun moth-ts--fontify-with-guests (start end &optional loudly)
  ;; Root only the distinct parsers actually covering this Font Lock chunk.
  ;; Native parser reads under narrowing can clip even after widening again.
  (save-restriction
    (widen)
    (moth-ts--update-guests)
    (dolist (parser (delete-dups (treesit-local-parsers-on start end 'moth-guest-markdown)))
      (when-let* ((entry (gethash parser moth-ts--guest-entries)))
        (moth-ts--restore-guest-ranges entry)
        (moth-ts--refresh-markdown-inlines entry)))
    (let (bodies inlines)
      (dolist (parser (delete-dups (treesit-local-parsers-on start end)))
        (when-let* ((entry (gethash parser moth-ts--guest-entries)))
          (moth-ts--restore-guest-ranges entry)
          (if (eq (treesit-parser-language parser) 'moth-guest-markdown-inline)
              (push parser inlines)
            (push parser bodies))))
      (moth-ts--fontify-parsers (cons treesit-primary-parser (nconc bodies inlines)) start end loudly))))

(defun moth-ts--enable-guests ()
  "Install the native guest hooks after `treesit-major-mode-setup'."
  (unless moth-ts--guest-entries
    (setq moth-ts--guest-entries (make-hash-table :test #'eq)
          moth-ts--touched-guests (make-hash-table :test #'eq)))
  (setq-local treesit-range-settings (treesit-range-rules #'moth-ts--update-guests))
  (setq-local treesit-language-at-point-function #'moth-ts--language-at)
  (add-hook 'before-change-functions #'moth-ts--before-guest-change nil t)
  (add-hook 'pre-redisplay-functions #'moth-ts--guest-pre-redisplay 10 t)
  (setq-local font-lock-defaults
              (cl-substitute '(font-lock-fontify-syntactically-function . moth-ts--fontify-with-guests)
                             '(font-lock-fontify-syntactically-function . treesit-font-lock-fontify-region)
                             font-lock-defaults :test #'equal)))

(defun moth-ts--disable-guests ()
  "Delete the guest parsers and clear buffer-local guest state."
  (remove-hook 'before-change-functions #'moth-ts--before-guest-change t)
  (remove-hook 'pre-redisplay-functions #'moth-ts--guest-pre-redisplay t)
  (when moth-ts--guest-entries
    (maphash (lambda (_parser entry) (moth-ts--delete-guest entry)) moth-ts--guest-entries)
    (setq moth-ts--guest-entries nil
          moth-ts--touched-guests nil
          moth-ts--guest-tick nil))
  (when (eq treesit-language-at-point-function #'moth-ts--language-at)
    (setq-local treesit-language-at-point-function nil))
  (setq-local treesit-range-settings
              (cl-remove #'moth-ts--update-guests treesit-range-settings :key #'car :test #'eq)))

(provide 'moth-ts-guests)
;;; moth-ts-guests.el ends here
