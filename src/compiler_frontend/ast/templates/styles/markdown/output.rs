//! Buffered markdown formatter output assembly.
//!
//! WHAT: batches text while preserving opaque formatter anchors as separate pieces.
//! WHY: inline and block renderers need one flush point so anchors never get flattened
//! into escaped text.

use super::*;

#[derive(Debug, Default)]
pub(super) struct MarkdownOutputBuilder {
    pieces: Vec<FormatterOutputPiece>,
    text_buffer: String,
    discard: bool,
}

impl MarkdownOutputBuilder {
    pub(super) fn new(discard: bool) -> Self {
        Self {
            discard,
            ..Self::default()
        }
    }

    pub(super) fn is_discarding(&self) -> bool {
        self.discard
    }

    pub(super) fn push_raw(&mut self, text: &str) {
        if !self.discard {
            self.text_buffer.push_str(text);
        }
    }

    pub(super) fn push_escaped_char(&mut self, ch: char) {
        if self.discard {
            return;
        }
        match ch {
            '<' => self.text_buffer.push_str("&lt;"),
            '>' => self.text_buffer.push_str("&gt;"),
            '&' => self.text_buffer.push_str("&amp;"),
            '"' => self.text_buffer.push_str("&quot;"),
            '\'' => self.text_buffer.push_str("&#39;"),
            _ => self.text_buffer.push(ch),
        }
    }

    pub(super) fn push_escaped_text(&mut self, text: &str) {
        if self.discard {
            return;
        }
        for ch in text.chars() {
            self.push_escaped_char(ch);
        }
    }

    /// Removes trailing horizontal whitespace from the current text run.
    ///
    /// Section markers are zero-width, so deleting one beside a block separator must not
    /// leave a doubled or edge whitespace run behind.
    pub(super) fn trim_trailing_horizontal_whitespace(&mut self) {
        while let Some(character) = self.text_buffer.chars().next_back() {
            if matches!(character, ' ' | '\t') {
                self.text_buffer.pop();
            } else {
                break;
            }
        }
    }

    pub(super) fn push_opaque(&mut self, anchor: FormatterOpaquePiece) {
        if self.discard {
            return;
        }
        self.flush_text();
        self.pieces.push(FormatterOutputPiece::Opaque(anchor));
    }
    /// Preserves a formatter-generated site-root anchor through whitespace and TIR adaptation.
    pub(super) fn push_site_root(&mut self) {
        if self.discard {
            return;
        }
        self.flush_text();
        self.pieces
            .push(FormatterOutputPiece::Opaque(FormatterOpaquePiece {
                id: FormatterAnchorId(0),
                kind: FormatterOpaqueKind::SiteRoot,
            }));
    }

    pub(super) fn push_generated_link(&mut self, link: FormatterGeneratedLink) {
        if self.discard {
            return;
        }
        self.flush_text();
        self.pieces.push(FormatterOutputPiece::GeneratedLink(link));
    }

    pub(super) fn append_pieces(&mut self, pieces: Vec<FormatterOutputPiece>) {
        if self.discard {
            return;
        }
        for piece in pieces {
            match piece {
                FormatterOutputPiece::Text(text) => self.text_buffer.push_str(&text),
                FormatterOutputPiece::Opaque(anchor) => self.push_opaque(anchor),
                FormatterOutputPiece::GeneratedLink(link) => self.push_generated_link(link),
            }
        }
    }

    pub(super) fn finish(mut self) -> Vec<FormatterOutputPiece> {
        self.flush_text();
        self.pieces
    }

    pub(super) fn flush_text(&mut self) {
        if self.text_buffer.is_empty() {
            return;
        }

        self.pieces.push(FormatterOutputPiece::Text(std::mem::take(
            &mut self.text_buffer,
        )));
    }
}
