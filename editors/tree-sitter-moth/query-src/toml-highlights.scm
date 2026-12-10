; The upstream bare-key rule captures the entire pair. Keep the
; precise key role and leave uncaptured parts of the pair neutral.
(pair . [(bare_key) (quoted_key)] @property)
(pair . (dotted_key [(bare_key) (quoted_key)] @property))
(pair . (bare_key)) @none
