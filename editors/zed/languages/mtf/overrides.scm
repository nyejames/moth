[(string) (character)] @string
(comment) @comment.inclusive

; Brackets remain structural in raw text. Other punctuation is literal.
[(template_text) (listing_body) (note_body)] @raw.inclusive
(construction separator: ":" @raw.inclusive)
