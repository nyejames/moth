; Use only the pinned block parser's inline companion, never its fenced,
; HTML or front-matter injections. Zed passes the entire inline node.
((inline) @injection.content @injection.host
  (#set! injection.language "Moth Guest markdown-inline"))
