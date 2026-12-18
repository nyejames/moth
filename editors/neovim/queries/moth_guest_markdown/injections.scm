; Only the pinned inline companion. Native child exclusion masks block
; continuations, and no fenced, HTML or front-matter injection is enabled.
((inline) @injection.content
 (#moth-guest! "moth_guest_markdown_inline" @injection.content))
