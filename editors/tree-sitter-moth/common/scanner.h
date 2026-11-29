#include "tree_sitter/parser.h"

#define JOIN_(a, b) a##b
#define JOIN(a, b) JOIN_(a, b)
#define SCANNER(suffix) JOIN(SCANNER_PREFIX, _external_scanner_##suffix)

// Keep the order in sync with codeExternals in lexical.js and MON's extra slot.
enum { FIELD_SEPARATOR, MAP_SEPARATOR, CHAR_ESCAPE_QUOTE, PAYLOAD_OPEN };

// Unicode White_Space is also Rust char::is_whitespace; it excludes U+FEFF.
static bool is_whitespace(int32_t ch) {
    return (ch >= '\t' && ch <= '\r') || ch == ' ' || ch == 0x85 ||
           ch == 0xa0 || ch == 0x1680 || (ch >= 0x2000 && ch <= 0x200a) ||
           ch == 0x2028 || ch == 0x2029 || ch == 0x202f || ch == 0x205f ||
           ch == 0x3000;
}

void *SCANNER(create)(void) { return NULL; }
void SCANNER(destroy)(void *payload) { (void)payload; }
unsigned SCANNER(serialize)(void *payload, char *buffer) {
    (void)payload;
    (void)buffer;
    return 0;
}
void SCANNER(deserialize)(void *payload, const char *buffer, unsigned length) {
    (void)payload;
    (void)buffer;
    (void)length;
}

bool SCANNER(scan)(void *payload, TSLexer *lexer, const bool *valid_symbols) {
    (void)payload;
    const bool field = valid_symbols[FIELD_SEPARATOR];
    const bool map = valid_symbols[MAP_SEPARATOR];
    const bool quote = valid_symbols[CHAR_ESCAPE_QUOTE];
#ifdef SCAN_PAYLOAD_OPEN
    // Only error recovery enables all externals together. Let the ordinary
    // lexer recognize an anonymous record opener there.
    const bool payload_open = valid_symbols[PAYLOAD_OPEN] && !(field && map && quote);
#else
    const bool payload_open = false;
#endif
    if (!field && !map && !quote && !payload_open) return false;

    // Comments are ordinary extras. After a comment the scanner sees its line
    // ending, which can start a map separator's gap but not a field's gap.
    bool horizontal = true;
    bool gap = false;
    while (is_whitespace(lexer->lookahead)) {
        if (lexer->lookahead == '\r' || lexer->lookahead == '\n') {
            if (!map && !quote) return false;
            horizontal = false;
        }
        gap = true;
        lexer->advance(lexer, true);
    }

    // Do not commit malformed raw Char to the compound escape production.
    // Mark only the quote; the escape and its closing quote are grammar tokens.
    if (quote && lexer->lookahead == '\'') {
        lexer->advance(lexer, false);
        lexer->mark_end(lexer);
        if (lexer->lookahead != '\\') return false;
        lexer->advance(lexer, false);
        lexer->result_symbol = CHAR_ESCAPE_QUOTE;
        return true;
    }

    // Only commit horizontal trivia when a payload actually follows. Skipped
    // trivia is not part of the opener's range; line endings block this token.
    if (payload_open && horizontal && lexer->lookahead == '(') {
        lexer->advance(lexer, false);
        lexer->mark_end(lexer);
        lexer->result_symbol = PAYLOAD_OPEN;
        return true;
    }
    if (!gap || (!map && !(field && horizontal)) || lexer->lookahead != '=') return false;

    // Mark '=' as the whole token, then include the full following whitespace
    // code point in the lookahead range so edits to any of its bytes relex '='.
    lexer->advance(lexer, false);
    lexer->mark_end(lexer);
    if (!is_whitespace(lexer->lookahead)) return false;
    lexer->advance(lexer, false);

    lexer->result_symbol = field && horizontal ? FIELD_SEPARATOR : MAP_SEPARATOR;
    return true;
}
