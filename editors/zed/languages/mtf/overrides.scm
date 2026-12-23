[(string) (character)] @string
[(comment) (head_comment)] @comment.inclusive

; Brackets remain structural in raw text. Other punctuation is literal.
[(template_text) (listing_body)] @raw.inclusive
(construction separator: ":" @raw.inclusive)
