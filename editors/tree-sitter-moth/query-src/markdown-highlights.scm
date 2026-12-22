; Capture authored leaves only. Inline wrappers can contain projected Moth anchors.
(heading_marker) @markup.heading
(heading [(heading_text) (text)] @markup.heading)
(list_marker) @markup.list

(strong [(strong_delimiter) (emphasis_text)] @markup.strong)
(italic [(italic_delimiter) (emphasis_text)] @markup.italic)
(strong_italic [(strong_italic_delimiter) (emphasis_text)] @markup.strong @markup.italic)

[(code_delimiter) (code_text)] @markup.raw
(link_target) @markup.link.url
(link_label) @markup.link.label
(section_id) @label
