#include "tree_sitter/parser.h"
#include <string.h>

#define JOIN_(a, b) a##b
#define JOIN(a, b) JOIN_(a, b)
#define SCANNER(suffix) JOIN(SCANNER_PREFIX, _external_scanner_##suffix)

// Keep each root's external order in sync with lexical.js and the Moth
// grammar. MON stops at PAYLOAD_OPEN, MTF at SOURCE_CHAR_ESCAPE.
enum {
    FIELD_SEPARATOR, MAP_SEPARATOR, CHAR_ESCAPE_QUOTE, PAYLOAD_OPEN,
    BLOCK_OPEN, STATEMENT_BREAK,
    SUM_OPERATOR, PRODUCT_OPERATOR, ORDER_OPERATOR, POWER_OPERATOR,
    NEGATE, EXCLUSIVE, SITE_ROOT_URL, SELECTION_GAP, CAPTURE_OPEN, INLINE_GAP, PATH_MEMBER_DOT,
    DIRECTIVE_OPERAND_START, SLOT_KEY_START, SLOT_KEY_UNICODE_START,
    SOURCE_VARIANT_START, SOURCE_VARIANT_UNICODE_START, HEAD_END, COMMENT, INFERRED_VARIANT_SEPARATOR, SOURCE_CHAR_ESCAPE,
    CONST_TYPE_MARKER, MUTABLE_TYPE_MARKER, CONST_BINDING, MUTABLE_BINDING, BINDING_TYPE_GAP, BINDING_OPTIONAL,
    TYPE_COMMA, RETURN_ARROW, OPENER_LINE, DOC_COMMENT_OPEN, INVALID_DOCUMENTATION_COMMENT,
    ASSIGNMENT_OPERATOR, COMPARISON_BREAK, SUM_BREAK, CONTINUED_SUM_OPERATOR,
    INLINE_BRANCH_GAP, ARM_COLON,
    CASE_PATTERN_START, REQUIRED_ARM_COLON,
    ANNOTATION_GAP, ANNOTATION_BREAK, ANNOTATION_STOP, CONFIGURATION_BREAK, ANNOTATION_OPERAND_END,
    DEPENDENCY_START, DEPENDENCY_AS, DEPENDENCY_COMMA, DEPENDENCY_NAMESPACE_END,
    DEPENDENCY_CONTINUATION_COMMA,
    INVALID_DEPENDENCY_NAME, DEPENDENCY_RESERVED_PREFIX, RECEIVER_SELECTION_START,
};

// Unicode White_Space is also Rust char::is_whitespace; it excludes U+FEFF.
static bool is_whitespace(int32_t ch) {
    return (ch >= '\t' && ch <= '\r') || ch == ' ' || ch == 0x85 ||
           ch == 0xa0 || ch == 0x1680 || (ch >= 0x2000 && ch <= 0x200a) ||
           ch == 0x2028 || ch == 0x2029 || ch == 0x202f || ch == 0x205f ||
           ch == 0x3000;
}

static bool finish_token(TSLexer *lexer, int symbol) {
    lexer->advance(lexer, false);
    lexer->mark_end(lexer);
    lexer->result_symbol = symbol;
    return true;
}

// The full following whitespace scalar participates in incremental relexing,
// but never in the returned operator span.
static bool finish_spaced_operator(TSLexer *lexer, int symbol) {
    lexer->mark_end(lexer);
    if (!is_whitespace(lexer->lookahead)) return false;
    lexer->advance(lexer, false);
    lexer->result_symbol = symbol;
    return true;
}

#ifdef SCAN_MOTH_EXPRESSIONS
static bool is_line_ending(int32_t ch) {
    return ch == '\r' || ch == '\n';
}

static void advance_horizontal_whitespace(TSLexer *lexer) {
    while (is_whitespace(lexer->lookahead) && !is_line_ending(lexer->lookahead)) {
        lexer->advance(lexer, false);
    }
}

static bool possible_label_char(int32_t ch) {
    return ch == '_' || (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z') ||
           (ch >= '0' && ch <= '9') || (ch >= 0x80 && !is_whitespace(ch));
}

static bool possible_label_start(int32_t ch) {
    return possible_label_char(ch) && !(ch >= '0' && ch <= '9');
}

enum SourceWordClass {
    SOURCE_SYMBOL, SOURCE_RESERVED, SOURCE_RESERVED_PREFIX, SOURCE_AS, SOURCE_CONFIG_TYPE,
    SOURCE_CONFIG_ALIAS,
};

static enum SourceWordClass scan_source_word(TSLexer *lexer) {
    static const char *const input_types[] = {
        "Bool", "Char", "F16", "F32", "F64", "I8", "I16", "I32", "I64",
        "U8", "U16", "U32", "U64",
    };
    static const char *const words[] = {
        "Byte", "False", "None", "This", "True", "_", "and", "assert", "break", "by",
        "case", "cast", "catch", "continue", "copy", "else", "false", "from",
        "if", "in", "into", "is", "loop", "must", "none", "not", "of", "or",
        "return", "then", "this", "through", "to", "true", "when",
    };
    char word[sizeof("continue")];
    size_t length = 0;
    while (lexer->lookahead < 0x80 && possible_label_char(lexer->lookahead)) {
        const int32_t ch = lexer->lookahead;
        lexer->advance(lexer, false);
        if (length == sizeof(word) - 1) return SOURCE_SYMBOL;
        word[length++] = (char)ch;
    }
    word[length] = '\0';
    const bool non_ascii_tail = lexer->lookahead >= 0x80 && possible_label_char(lexer->lookahead);
    if (non_ascii_tail) lexer->advance(lexer, false);
    // `as` also separates an alias from its provider or selection.
    if (strcmp(word, "as") == 0) return non_ascii_tail ? SOURCE_RESERVED_PREFIX : SOURCE_AS;
    for (size_t i = 0; i < sizeof(words) / sizeof(words[0]); i++) {
        if (strcmp(word, words[i]) == 0) return non_ascii_tail ? SOURCE_RESERVED_PREFIX : SOURCE_RESERVED;
    }
    // String is an ordinary symbol whose exact spelling also names a text input.
    if (!non_ascii_tail && strcmp(word, "String") == 0) return SOURCE_CONFIG_ALIAS;
    for (size_t i = 0; i < sizeof(input_types) / sizeof(input_types[0]); i++) {
        if (strcmp(word, input_types[i]) == 0) return non_ascii_tail ? SOURCE_RESERVED_PREFIX : SOURCE_CONFIG_TYPE;
    }
    return SOURCE_SYMBOL;
}

#ifdef SCAN_MOTH_BINDINGS
static bool source_word_is_symbol(enum SourceWordClass word) {
    return word == SOURCE_SYMBOL || word == SOURCE_CONFIG_ALIAS || word == SOURCE_RESERVED_PREFIX;
}

static bool advance_source_name(TSLexer *lexer) {
    if (!possible_label_start(lexer->lookahead) || !source_word_is_symbol(scan_source_word(lexer))) return false;
    // The classifier only needs to look through a possibly reserved prefix.
    while (possible_label_char(lexer->lookahead)) lexer->advance(lexer, false);
    return true;
}

static bool match_word(TSLexer *lexer, const char *word) {
    while (*word && lexer->lookahead == *word) {
        lexer->advance(lexer, false);
        word++;
    }
    return !*word && !possible_label_char(lexer->lookahead);
}

static bool starts_branch_header(TSLexer *lexer) {
    const int32_t ch = lexer->lookahead;
    return (ch == 'c' && match_word(lexer, "case")) ||
           (ch == 'w' && match_word(lexer, "when")) ||
           (ch == 'e' && match_word(lexer, "else"));
}

static void advance_line_comment(TSLexer *lexer) {
    while (!lexer->eof(lexer) && !is_line_ending(lexer->lookahead)) lexer->advance(lexer, false);
}

static bool follows_line_initial_sum(TSLexer *lexer) {
    if (!is_whitespace(lexer->lookahead) || is_line_ending(lexer->lookahead)) {
        // An edit to the last byte can turn this scalar into whitespace.
        if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        return false;
    }
    advance_horizontal_whitespace(lexer);
    // Do not consume the statement break for a bare operator or one followed
    // only by a comment: an unrelated binding or arm may be on the next line.
    if (lexer->eof(lexer) || is_line_ending(lexer->lookahead)) return false;
    const bool minus = lexer->lookahead == '-';
    lexer->advance(lexer, false);
    if (!minus) return true;
    const bool comment = lexer->lookahead == '-';
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    return !comment;
}

static int line_initial_continuation(TSLexer *lexer, const bool *valid) {
    // Look through layout without owning it. The normal lexer retains
    // comment nodes and the returned token spans just the first break.
    for (;;) {
        while (is_whitespace(lexer->lookahead)) lexer->advance(lexer, false);
        if (lexer->lookahead != '-') break;
        lexer->advance(lexer, false);
        if (lexer->lookahead != '-') {
            return valid[SUM_BREAK] && follows_line_initial_sum(lexer) ? SUM_BREAK : STATEMENT_BREAK;
        }
        lexer->advance(lexer, false);
        // Documentation can span lines and starts a statement of its own.
        if (lexer->lookahead == '[') return STATEMENT_BREAK;
        advance_line_comment(lexer);
    }
    if (valid[SUM_BREAK] && lexer->lookahead == '+') {
        lexer->advance(lexer, false);
        return follows_line_initial_sum(lexer) ? SUM_BREAK : STATEMENT_BREAK;
    }
    if (valid[COMPARISON_BREAK] && lexer->lookahead == 'i' && match_word(lexer, "is")) {
        if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        return COMPARISON_BREAK;
    }
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    return STATEMENT_BREAK;
}
#endif

static void advance_line_ending(TSLexer *lexer) {
    const bool cr = lexer->lookahead == '\r';
    lexer->advance(lexer, false);
    if (cr && lexer->lookahead == '\n') lexer->advance(lexer, false);
}

#ifdef SCAN_MOTH_BINDINGS
// Only waive the initializer for the immediately adjacent contract shape.
static bool starts_configuration_target(TSLexer *lexer) {
    if (lexer->lookahead == '$') return true;
    if (!advance_source_name(lexer) || !is_whitespace(lexer->lookahead) ||
        is_line_ending(lexer->lookahead)) return false;
    advance_horizontal_whitespace(lexer);
    if (lexer->lookahead != '#') return false;
    lexer->advance(lexer, false);
    // Recognise the direct growable text spelling without admitting other bracket types.
    // The type grammar still owns the authored CST.
    if (lexer->lookahead == '[') {
        lexer->advance(lexer, false);
        advance_horizontal_whitespace(lexer);
        if (!match_word(lexer, "Char")) return false;
        advance_horizontal_whitespace(lexer);
        if (lexer->lookahead != ']') return false;
        lexer->advance(lexer, false);
    } else {
        const enum SourceWordClass type = scan_source_word(lexer);
        if (type != SOURCE_CONFIG_TYPE && type != SOURCE_CONFIG_ALIAS) return false;
    }
    bool gap = is_whitespace(lexer->lookahead);
    advance_horizontal_whitespace(lexer);
    if (lexer->lookahead == '?') {
        lexer->advance(lexer, false);
        gap = is_whitespace(lexer->lookahead);
        advance_horizontal_whitespace(lexer);
    }
    if (lexer->eof(lexer) || is_line_ending(lexer->lookahead)) return true;
    if (lexer->lookahead == '-') {
        lexer->advance(lexer, false);
        return lexer->lookahead == '-';
    }
    if (!gap || lexer->lookahead != '=') return false;
    lexer->advance(lexer, false);
    return is_whitespace(lexer->lookahead);
}

// The gate owns no bytes. Even on failure it must commit before the ordinary
// lexer can skip to a later comment and make that comment's newline attach.
static bool follows_annotation_break(TSLexer *lexer, bool configuration) {
    while (true) {
        advance_horizontal_whitespace(lexer);
        if (lexer->eof(lexer) || is_line_ending(lexer->lookahead) || lexer->lookahead == '}') {
            return false;
        }
        if (lexer->lookahead != '-') {
            return configuration ? starts_configuration_target(lexer) : !starts_branch_header(lexer);
        }
        lexer->advance(lexer, false);
        if (lexer->lookahead != '-') return !configuration;
        lexer->advance(lexer, false);
        // `--[` opens a documentation template, which joins the same run.
        if (lexer->lookahead == '[') return true;
        advance_line_comment(lexer);
        if (lexer->eof(lexer)) return false;
        advance_line_ending(lexer);
    }
}

static bool scan_annotation_break(TSLexer *lexer, const bool *valid) {
    lexer->mark_end(lexer);
    advance_line_ending(lexer);
    const bool configuration = valid[CONFIGURATION_BREAK];
    const int gate = configuration ? CONFIGURATION_BREAK : ANNOTATION_BREAK;
    const int symbol = follows_annotation_break(lexer, configuration) ? gate : ANNOTATION_STOP;
    if (valid[symbol]) {
        lexer->result_symbol = symbol;
        return true;
    }
    if (symbol == ANNOTATION_STOP && valid[STATEMENT_BREAK]) {
        // A blank line ends a standalone file documentation comment instead of failing attachment.
        lexer->mark_end(lexer);
        lexer->result_symbol = STATEMENT_BREAK;
        return true;
    }
    return false;
}
#endif

static bool scan_statement_break(TSLexer *lexer, const bool *valid, bool recovery) {
    advance_line_ending(lexer);
    lexer->mark_end(lexer);
#ifdef SCAN_MOTH_BINDINGS
    if (!recovery && (valid[COMPARISON_BREAK] || valid[SUM_BREAK])) {
        lexer->result_symbol = line_initial_continuation(lexer, valid);
        return true;
    }
#else
    (void)valid;
    (void)recovery;
#endif
    lexer->result_symbol = STATEMENT_BREAK;
    return true;
}

// Recovery only: the ordinary lexer still owns identifier validity.
static bool next_line_starts_binding(TSLexer *lexer) {
    advance_line_ending(lexer);
    advance_horizontal_whitespace(lexer);
    if (!possible_label_char(lexer->lookahead)) return false;
    do lexer->advance(lexer, false);
    while (possible_label_char(lexer->lookahead));
    if (!is_whitespace(lexer->lookahead) || is_line_ending(lexer->lookahead)) return false;
    advance_horizontal_whitespace(lexer);
    if (lexer->lookahead != '=') return false;
    lexer->advance(lexer, false);
    if (!is_whitespace(lexer->lookahead)) return false;
    lexer->advance(lexer, false);
    return true;
}

static bool scan_symbolic_operator(TSLexer *lexer, const bool *valid, bool horizontal) {
    const int32_t ch = lexer->lookahead;
    int symbol;
    switch (ch) {
        case '+': case '-': symbol = SUM_OPERATOR; break;
        case '*': case '/': case '%': symbol = PRODUCT_OPERATOR; break;
        case '<': case '>': symbol = ORDER_OPERATOR; break;
        case '^': symbol = POWER_OPERATOR; break;
        default: return false;
    }
#ifdef SCAN_MOTH_BINDINGS
    const bool assignment = horizontal && valid[ASSIGNMENT_OPERATOR] && symbol != ORDER_OPERATOR;
#else
    const bool assignment = false;
    (void)horizontal;
#endif
    if (!valid[symbol] && !assignment) return false;
    lexer->advance(lexer, false);
    if ((ch == '/' && lexer->lookahead == '/') ||
        (symbol == ORDER_OPERATOR && lexer->lookahead == '=')) {
        lexer->advance(lexer, false);
    }
    if (assignment && lexer->lookahead == '=') {
        lexer->advance(lexer, false);
        return finish_spaced_operator(lexer, ASSIGNMENT_OPERATOR);
    }
    if (!valid[symbol]) return false;
    // The missing right operand, not the authored operator, is the error at EOF.
    if (lexer->eof(lexer)) {
        lexer->mark_end(lexer);
        lexer->result_symbol = symbol;
        return true;
    }
    // In statement position, don't adopt the next binding's name as an
    // operand. Delimited expressions can still use it as part of a map key.
    if (!valid[STATEMENT_BREAK]) return finish_spaced_operator(lexer, symbol);
    lexer->mark_end(lexer);
    if (!is_whitespace(lexer->lookahead)) return false;
    advance_horizontal_whitespace(lexer);
    if (is_line_ending(lexer->lookahead) && next_line_starts_binding(lexer)) return false;
    lexer->result_symbol = symbol;
    return true;
}

static bool finish_attached_prefix(TSLexer *lexer, int symbol) {
    lexer->mark_end(lexer);
    const int32_t next = lexer->lookahead;
    if (!next || is_whitespace(next) || next == '-' || next == '=') return false;
    // The grammar owns signed numerals and the lone arrow of an empty map.
    if (symbol == NEGATE && (next == '>' || (next >= '0' && next <= '9'))) return false;
    lexer->advance(lexer, false);
    lexer->result_symbol = symbol;
    return true;
}

#ifdef SCAN_MOTH_BINDINGS
static bool scan_binding_marker(TSLexer *lexer, const bool *valid) {
    const bool constant = lexer->lookahead == '#';
    const int type = constant ? CONST_TYPE_MARKER : MUTABLE_TYPE_MARKER;
    const int assignment = constant ? CONST_BINDING : MUTABLE_BINDING;
    lexer->advance(lexer, false);
    if (valid[assignment] && lexer->lookahead == '=') {
        lexer->advance(lexer, false);
        return finish_spaced_operator(lexer, assignment);
    }
    return valid[type] && finish_attached_prefix(lexer, type);
}

static bool scan_binding_type_gap(TSLexer *lexer) {
    const int32_t ch = lexer->lookahead;
    if (!(ch == '[' || ch == '{' || ch == '_' || (ch >= 'A' && ch <= 'Z') ||
          (ch >= 'a' && ch <= 'z') || ch >= 0x80)) return false;
    lexer->mark_end(lexer);
    // `Name = (field Type)` and `name = (left or right)` start alike, and no type is a word operator.
    if ((ch == 'a' && match_word(lexer, "and")) || (ch == 'o' && match_word(lexer, "or")) ||
        (ch == 'i' && match_word(lexer, "is"))) return false;
    lexer->advance(lexer, false);
    lexer->result_symbol = BINDING_TYPE_GAP;
    return true;
}

static bool scan_type_comma(TSLexer *lexer) {
    lexer->advance(lexer, false);
    lexer->mark_end(lexer);
    // Do not commit a delimiter-free list to another item before an `=`.
    // On a trailing multi-bind comma this would consume the next statement.
    advance_horizontal_whitespace(lexer);
    if (lexer->lookahead == '=') return false;
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    lexer->result_symbol = TYPE_COMMA;
    return true;
}
#endif

static bool scan_site_root(TSLexer *lexer) {
    lexer->advance(lexer, false);
    if (lexer->lookahead != '/') return false;
    lexer->advance(lexer, false);
    lexer->mark_end(lexer);
    switch (lexer->lookahead) {
        case 0: break;
        case ':': case ']': case ')': case '}': case ',': case ';':
            lexer->advance(lexer, false);
            break;
        default:
            if (!is_whitespace(lexer->lookahead)) return false;
            lexer->advance(lexer, false);
    }
    lexer->result_symbol = SITE_ROOT_URL;
    return true;
}

// A zero-width decision leaves the next grammar token's range intact.
static bool scan_gap(TSLexer *lexer, int symbol) {
    const int32_t ch = lexer->lookahead;
    if (!ch) return false;
    lexer->mark_end(lexer);
    lexer->advance(lexer, false);
    if (ch == '-' && lexer->lookahead == '-') return false;
    lexer->result_symbol = symbol;
    return true;
}

#ifdef SCAN_MOTH_BINDINGS
static bool scan_dependency_separator(TSLexer *lexer, bool provider) {
    lexer->mark_end(lexer);
    const enum SourceWordClass word = scan_source_word(lexer);
    if (word != SOURCE_AS) {
        lexer->result_symbol = SELECTION_GAP;
        return provider;
    }
    lexer->mark_end(lexer);
    // Do not claim an unfinished alias: keep the following statement separate.
    if (!is_whitespace(lexer->lookahead)) return false;
    advance_horizontal_whitespace(lexer);
    if (!possible_label_start(lexer->lookahead)) return false;
    lexer->advance(lexer, false);
    lexer->result_symbol = DEPENDENCY_AS;
    return true;
}

// Retain comments and line breaks for the ordinary parser.
static bool scan_dependency_layout(TSLexer *lexer, bool *crossed_line) {
    for (;;) {
        while (is_whitespace(lexer->lookahead)) {
            if (crossed_line && is_line_ending(lexer->lookahead)) *crossed_line = true;
            lexer->advance(lexer, false);
        }
        if (lexer->lookahead != '-') return true;
        lexer->advance(lexer, false);
        if (lexer->lookahead != '-') return false;
        advance_line_comment(lexer);
    }
}

// Check an ambiguous run of names once, on its first continuing comma.
// An alias establishes the dependency interpretation and ends this run.
static bool starts_dependency_continuation(TSLexer *lexer) {
    for (;;) {
        if (!possible_label_start(lexer->lookahead)) return false;
        do lexer->advance(lexer, false);
        while (possible_label_char(lexer->lookahead));
        advance_horizontal_whitespace(lexer);
        if (lexer->lookahead == 'a') {
            if (!match_word(lexer, "as") || !is_whitespace(lexer->lookahead)) return false;
            advance_horizontal_whitespace(lexer);
            return possible_label_start(lexer->lookahead);
        }
        if (lexer->lookahead != ',') break;
        lexer->advance(lexer, false);
        if (!scan_dependency_layout(lexer, NULL)) return false;
        // Keep preceding selections if the tail comma is unfinished.
        if (lexer->eof(lexer) || lexer->lookahead == '@' || lexer->lookahead == '$') return true;
    }
    if (lexer->lookahead == '-') {
        lexer->advance(lexer, false);
        return lexer->lookahead == '-';
    }
    return is_line_ending(lexer->lookahead) || lexer->eof(lexer);
}

static bool scan_dependency_comma(TSLexer *lexer, const bool *valid) {
    lexer->advance(lexer, false);
    lexer->mark_end(lexer);
    bool crossed_line = false;
    if (!scan_dependency_layout(lexer, &crossed_line) || lexer->eof(lexer)) return false;
    int symbol = DEPENDENCY_COMMA;
    if (crossed_line && valid[DEPENDENCY_CONTINUATION_COMMA]) {
        if (!starts_dependency_continuation(lexer)) return false;
        symbol = DEPENDENCY_CONTINUATION_COMMA;
    } else if (crossed_line && !possible_label_start(lexer->lookahead)) {
        return false;
    }
    if (!valid[symbol]) return false;
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    lexer->result_symbol = symbol;
    return true;
}

// These keywords close an inline expression or start a return producer.
// Unlike INLINE_GAP, do not win over expression continuations.
static bool scan_inline_branch_gap(TSLexer *lexer, const char *keyword) {
    if (!match_word(lexer, keyword)) return false;
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    lexer->result_symbol = INLINE_BRANCH_GAP;
    return true;
}

// Do not give an empty arm the beginning of the next arm as its body.
// Comments and line breaks in this lookahead still belong to the parser.
static bool starts_arm_body(TSLexer *lexer) {
    bool line_start = false;
    for (;;) {
        while (is_whitespace(lexer->lookahead)) {
            line_start |= is_line_ending(lexer->lookahead);
            lexer->advance(lexer, false);
        }
        if (lexer->lookahead != '-') break;
        lexer->advance(lexer, false);
        if (lexer->lookahead != '-') return true;
        lexer->advance(lexer, false);
        // Documentation starts a body, unlike a `--[` beside the arm colon.
        if (line_start && lexer->lookahead == '[') return true;
        advance_line_comment(lexer);
    }
    return !lexer->eof(lexer) && lexer->lookahead != '}' && !starts_branch_header(lexer);
}

static bool finish_arm_colon(TSLexer *lexer, bool required) {
    lexer->mark_end(lexer);
    const bool complete = !required || starts_arm_body(lexer);
    if (!lexer->eof(lexer)) lexer->advance(lexer, false);
    if (!complete) return false;
    lexer->result_symbol = required ? REQUIRED_ARM_COLON : ARM_COLON;
    return true;
}

static bool scan_arm_colon(TSLexer *lexer, bool required) {
    lexer->advance(lexer, false);
    if (lexer->lookahead == ':') return false;
    return finish_arm_colon(lexer, required);
}
#endif

// Stop at the line ending or before the first `]` that closes no `[` of the comment.
static void advance_head_comment(TSLexer *lexer) {
    int depth = 0;
    while (!lexer->eof(lexer) && !is_line_ending(lexer->lookahead)) {
        const int32_t next = lexer->lookahead;
        if (next == '[') {
            depth++;
        } else if (next == ']') {
            if (depth == 0) break;
            depth--;
        }
        lexer->advance(lexer, false);
    }
}

// HEAD_END is never emitted. It is valid only where a template head or bracketed
// type can end, so a comment there must leave an unmatched `]` for it. Everywhere
// else the generated lexer runs a comment to the line ending.
// Caller has already consumed the opening `--`.
static bool finish_head_comment(TSLexer *lexer) {
    advance_head_comment(lexer);
    lexer->mark_end(lexer);
    lexer->result_symbol = COMMENT;
    return true;
}

#ifdef SCAN_MOTH_BINDINGS
enum { MAX_CONSTRUCTION_DEPTH = 64 };

// Consume a construction through its closing `]`, starting inside its head.
// Quotes, comments and a body colon follow the source lexer. With `enclosing`,
// start at unknown depth instead and only ask whether an unmatched `]` follows.
static bool advance_construction(TSLexer *lexer, bool enclosing, int depth) {
    if (depth == MAX_CONSTRUCTION_DEPTH) return false;
    int groups = 0;
    bool body = false;
    bool listing = false;
    int listing_brackets = 0;
    bool line_start = false;
    while (!lexer->eof(lexer)) {
        const int32_t ch = lexer->lookahead;
        lexer->advance(lexer, false);
        const bool starts_line = line_start;
        line_start = is_line_ending(ch) || (line_start && is_whitespace(ch));
        if (ch == ']') {
            if (listing_brackets == 0) return true;
            listing_brackets--;
        } else if (ch == '[') {
            if (body && listing) listing_brackets++;
            else if (!advance_construction(lexer, false, depth + 1)) return false;
        } else if (body) {
            continue;
        } else if (ch == '"' || ch == '`') {
            while (!lexer->eof(lexer) && lexer->lookahead != ch) {
                const bool escape = ch == '"' && lexer->lookahead == '\\';
                lexer->advance(lexer, false);
                if (escape && !lexer->eof(lexer)) lexer->advance(lexer, false);
            }
            if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        } else if (ch == '\'') {
            if (lexer->lookahead == '\\') lexer->advance(lexer, false);
            if (!lexer->eof(lexer)) lexer->advance(lexer, false);
            if (lexer->lookahead == '\'') lexer->advance(lexer, false);
        } else if (ch == '-' && lexer->lookahead == '-') {
            lexer->advance(lexer, false);
            // Later documentation can span lines, so step over it as a construction.
            if (!(enclosing && starts_line && lexer->lookahead == '[')) advance_head_comment(lexer);
        } else if (ch == '(' || ch == '{') {
            groups++;
        } else if (ch == ')' || ch == '}') {
            groups--;
        } else if (ch == '$' && lexer->lookahead == 'c') {
            listing |= match_word(lexer, "code");
        } else if (ch == ':') {
            if (lexer->lookahead == ':') lexer->advance(lexer, false);
            else body = !enclosing && groups == 0;
        }
    }
    return false;
}

// Caller has consumed `--` at the start of a line and stands on `[`. Inside a
// template head it is an ordinary comment, which the parser state cannot show
// within parentheses, so look for the head's closer.
static bool finish_invalid_documentation(TSLexer *lexer) {
    lexer->advance(lexer, false);
    if (!advance_construction(lexer, false, 0)) return false;
    lexer->mark_end(lexer);
    if (advance_construction(lexer, true, 0)) return false;
    lexer->result_symbol = INVALID_DOCUMENTATION_COMMENT;
    return true;
}

// Literal text admits the extra but no other scanner token.
static bool expects_code(const bool *valid) {
    for (int symbol = 0; symbol <= RECEIVER_SELECTION_START; symbol++) {
        if (valid[symbol] && symbol != COMMENT && symbol != INVALID_DOCUMENTATION_COMMENT) return true;
    }
    return false;
}
#endif

static bool scan_symbol_start(TSLexer *lexer, const bool *valid, int symbol, int unicode_symbol) {
    lexer->mark_end(lexer);
    switch (scan_source_word(lexer)) {
        case SOURCE_SYMBOL:
        case SOURCE_CONFIG_ALIAS:
            lexer->result_symbol = symbol;
            return valid[symbol];
        case SOURCE_RESERVED_PREFIX:
            // The grammar validates the non-ASCII continuation scalar.
            lexer->result_symbol = unicode_symbol;
            return valid[unicode_symbol];
        default:
            return false;
    }
}

static bool scan_moth_expression(TSLexer *lexer, const bool *valid, bool horizontal,
                                 bool line_start, bool gap, bool selection_gap) {
    const int32_t ch = lexer->lookahead;
#ifdef SCAN_MOTH_BINDINGS
    // After the break token, the operator may be at column zero.
    if (valid[CONTINUED_SUM_OPERATOR] && (ch == '+' || ch == '-')) {
        lexer->advance(lexer, false);
        return !is_line_ending(lexer->lookahead) && finish_spaced_operator(lexer, CONTINUED_SUM_OPERATOR);
    }
#endif
    if (ch == '-' && (valid[HEAD_END] || (gap && valid[MAP_SEPARATOR])
#ifdef SCAN_MOTH_BINDINGS
        || valid[DOC_COMMENT_OPEN] || line_start
#endif
    )) {
        lexer->advance(lexer, false);
        if (lexer->lookahead == '-') {
            lexer->advance(lexer, false);
            if (valid[HEAD_END]) return finish_head_comment(lexer);
#ifdef SCAN_MOTH_BINDINGS
            // The grammar admits documentation only between statements. Leave
            // its adjacent `[` to the ordinary construction.
            if (lexer->lookahead == '[' && valid[DOC_COMMENT_OPEN] && !valid[OPENER_LINE]) {
                lexer->mark_end(lexer);
                lexer->result_symbol = DOC_COMMENT_OPEN;
                return true;
            }
            if (lexer->lookahead == '[' && line_start && expects_code(valid)) {
                return finish_invalid_documentation(lexer);
            }
#endif
            return false;
        }
        if (gap && valid[MAP_SEPARATOR] && lexer->lookahead == '>') {
            lexer->advance(lexer, false);
            return finish_spaced_operator(lexer, MAP_SEPARATOR);
        }
#ifdef SCAN_MOTH_BINDINGS
        if (horizontal && lexer->lookahead == '>' && valid[RETURN_ARROW]) {
            return finish_token(lexer, RETURN_ARROW);
        }
#endif
        if (valid[NEGATE] && !(gap && valid[SUM_OPERATOR])) {
            return finish_attached_prefix(lexer, NEGATE);
        }
        if (gap && valid[SUM_OPERATOR]) {
            // Mirror scan_symbolic_operator for an already-consumed '-'.
            if (lexer->eof(lexer)) {
                lexer->mark_end(lexer);
                lexer->result_symbol = SUM_OPERATOR;
                return true;
            }
            if (!valid[STATEMENT_BREAK]) return finish_spaced_operator(lexer, SUM_OPERATOR);
            lexer->mark_end(lexer);
            if (!is_whitespace(lexer->lookahead)) return false;
            advance_horizontal_whitespace(lexer);
            if (is_line_ending(lexer->lookahead) && next_line_starts_binding(lexer)) return false;
            lexer->result_symbol = SUM_OPERATOR;
            return true;
        }
        return false;
    }
    if (gap && (valid[SLOT_KEY_START] || valid[SLOT_KEY_UNICODE_START])
        && possible_label_char(ch)) {
        return scan_symbol_start(lexer, valid, SLOT_KEY_START, SLOT_KEY_UNICODE_START);
    }
#ifdef SCAN_MOTH_BINDINGS
    if (valid[INVALID_DEPENDENCY_NAME] && possible_label_start(ch)) {
        lexer->mark_end(lexer);
        const enum SourceWordClass word = scan_source_word(lexer);
        if (word == SOURCE_SYMBOL || word == SOURCE_CONFIG_ALIAS) return false;
        // The generated identifier lexer, not this approximate probe, owns
        // whether the non-ASCII scalar belongs to a longer identifier.
        if (word == SOURCE_RESERVED_PREFIX) {
            lexer->result_symbol = DEPENDENCY_RESERVED_PREFIX;
            return valid[DEPENDENCY_RESERVED_PREFIX];
        }
        lexer->mark_end(lexer);
        if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        lexer->result_symbol = INVALID_DEPENDENCY_NAME;
        return true;
    }
#endif
    if (ch == '.' && gap && valid[PATH_MEMBER_DOT]) return finish_token(lexer, PATH_MEMBER_DOT);
    if (ch == ':' && valid[INFERRED_VARIANT_SEPARATOR]) {
#ifdef SCAN_MOTH_BINDINGS
        const bool arm_colon = horizontal && (valid[ARM_COLON] || valid[REQUIRED_ARM_COLON]);
#endif
        lexer->advance(lexer, false);
        if (lexer->lookahead == ':') {
            lexer->advance(lexer, false);
            lexer->mark_end(lexer);
            if (!possible_label_char(lexer->lookahead)) return false;
            // Include the inspected scalar so incremental relexing tracks edits to it.
            lexer->advance(lexer, false);
            lexer->result_symbol = INFERRED_VARIANT_SEPARATOR;
            return true;
        }
#ifdef SCAN_MOTH_BINDINGS
        return arm_colon && finish_arm_colon(lexer, valid[REQUIRED_ARM_COLON]);
#else
        return false;
#endif
    }
    if (horizontal) {
        if (ch == '{' && valid[BLOCK_OPEN]) return finish_token(lexer, BLOCK_OPEN);
        if (ch == '|' && valid[CAPTURE_OPEN]) return finish_token(lexer, CAPTURE_OPEN);
        if (!gap && (valid[SOURCE_VARIANT_START] || valid[SOURCE_VARIANT_UNICODE_START]) &&
            possible_label_char(ch)) {
            return scan_symbol_start(lexer, valid, SOURCE_VARIANT_START, SOURCE_VARIANT_UNICODE_START);
        }
#ifdef SCAN_MOTH_BINDINGS
        if (ch == '?' && valid[BINDING_OPTIONAL]) return finish_token(lexer, BINDING_OPTIONAL);
        if (gap && ch == '$' && valid[ANNOTATION_GAP]) return scan_gap(lexer, ANNOTATION_GAP);
        if (ch == ',' && valid[TYPE_COMMA]) return scan_type_comma(lexer);
        if (ch == '-' && valid[RETURN_ARROW]) {
            lexer->advance(lexer, false);
            return lexer->lookahead == '>' && finish_token(lexer, RETURN_ARROW);
        }
        if (ch == ':' && (valid[ARM_COLON] || valid[REQUIRED_ARM_COLON])) {
            return scan_arm_colon(lexer, valid[REQUIRED_ARM_COLON]);
        }
        // A contextual prefix such as `casework` or `whence` is not an arm marker.
        if (valid[CASE_PATTERN_START] && (gap || !possible_label_char(ch))) {
            return scan_gap(lexer, CASE_PATTERN_START);
        }
#endif
        const bool selection = gap && selection_gap && valid[SELECTION_GAP] && possible_label_start(ch);
#ifdef SCAN_MOTH_BINDINGS
        if (ch == ',' && (valid[DEPENDENCY_COMMA] || valid[DEPENDENCY_CONTINUATION_COMMA])) {
            return scan_dependency_comma(lexer, valid);
        }
        // A closing quote ends a clause path immediately. The shared path
        // lexer already consumes attached name characters in bare components.
        const bool dependency_provider = valid[DEPENDENCY_AS] && valid[SELECTION_GAP];
        if (valid[DEPENDENCY_AS] && ((dependency_provider && possible_label_start(ch)) || (gap && ch == 'a'))) {
            return scan_dependency_separator(lexer, dependency_provider);
        }
#endif
        if (selection || valid[INLINE_GAP]) return scan_gap(lexer, selection ? SELECTION_GAP : INLINE_GAP);
#ifdef SCAN_MOTH_BINDINGS
        if (ch == 'i' && valid[INLINE_BRANCH_GAP]) {
            lexer->mark_end(lexer);
            lexer->advance(lexer, false);
            return scan_inline_branch_gap(lexer, "f");
        }
        if (valid[INLINE_BRANCH_GAP] && (ch == 't' || ch == 'e')) {
            lexer->mark_end(lexer);
            return scan_inline_branch_gap(lexer, ch == 't' ? "then" : "else");
        }
#endif
        // An attached label extends the directive name; an attached `(` cannot start its operand.
        if (valid[DIRECTIVE_OPERAND_START] && (gap || (ch != '(' && !possible_label_char(ch)))) {
            switch (ch) {
                case ':': case ',': case ']': case '}': case ')': case '=': break;
                default: return scan_gap(lexer, DIRECTIVE_OPERAND_START);
            }
        }
    }
#ifdef SCAN_MOTH_BINDINGS
    // Look through one same-line pair. Ordinary calls and writes still use the
    // expression grammar; the generated lexer owns the exact identifier ranges.
    if (valid[RECEIVER_SELECTION_START] && possible_label_start(ch)) {
        lexer->mark_end(lexer);
        if (!advance_source_name(lexer)) return false;
        advance_horizontal_whitespace(lexer);
        if (lexer->lookahead != '.') return false;
        lexer->advance(lexer, false);
        advance_horizontal_whitespace(lexer);
        if (!advance_source_name(lexer)) return false;
        advance_horizontal_whitespace(lexer);
        lexer->result_symbol = RECEIVER_SELECTION_START;
        if (lexer->lookahead == '-') {
            lexer->advance(lexer, false);
            return lexer->lookahead == '-';
        }
        return lexer->eof(lexer) || is_line_ending(lexer->lookahead) || lexer->lookahead == ',';
    }
    // At file scope, a leading path is a clause, not a standalone path expression.
    if (ch == '@' && valid[DEPENDENCY_START]) return scan_gap(lexer, DEPENDENCY_START);
#endif
    if (ch == '@' && valid[SITE_ROOT_URL]) return scan_site_root(lexer);
#ifdef SCAN_MOTH_BINDINGS
    const bool spaced = gap && horizontal;
    if (spaced && ((ch == '#' && (valid[CONST_TYPE_MARKER] || valid[CONST_BINDING])) ||
                   (ch == '~' && (valid[MUTABLE_TYPE_MARKER] || valid[MUTABLE_BINDING])))) {
        return scan_binding_marker(lexer, valid);
    }
    if (spaced && valid[BINDING_TYPE_GAP] &&
        (possible_label_char(ch) || ch == '[' || ch == '{')) return scan_binding_type_gap(lexer);
#endif
    if (ch == '~' && valid[EXCLUSIVE]) {
        lexer->advance(lexer, false);
        return finish_attached_prefix(lexer, EXCLUSIVE);
    }
    if (ch == '-' && valid[NEGATE] && !(gap && valid[SUM_OPERATOR])) {
        lexer->advance(lexer, false);
        return finish_attached_prefix(lexer, NEGATE);
    }
    return gap && scan_symbolic_operator(lexer, valid, horizontal);
}
#endif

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
    // Keep real line boundaries available for recovery without letting
    // speculative gap or opening-delimiter tokens hide ordinary punctuation.
    const bool recovery = field && map && quote;
#ifdef SCAN_PAYLOAD_OPEN
    const bool payload_open = valid_symbols[PAYLOAD_OPEN] && !recovery;
#else
    const bool payload_open = false;
#endif
#ifdef SCAN_MOTH_EXPRESSIONS
    const bool moth = !recovery;
    bool selection_gap = true;
#else
    const bool moth = false;
#endif
    if (!field && !map && !quote && !payload_open && !moth) return false;
#ifdef SCAN_MOTH_BINDINGS
    if (moth && valid_symbols[DEPENDENCY_NAMESPACE_END]) {
        // Do not finish an aliased namespace before stray same-line selections.
        lexer->mark_end(lexer);
        advance_horizontal_whitespace(lexer);
        if (lexer->lookahead == '-') {
            lexer->advance(lexer, false);
            if (lexer->lookahead != '-') return false;
        } else if (!lexer->eof(lexer) && !is_line_ending(lexer->lookahead)) {
            return false;
        }
        if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        lexer->result_symbol = DEPENDENCY_NAMESPACE_END;
        return true;
    }
#endif

    // A comment's line ending supplies whitespace before a map arrow.
    // Before a field equals, only horizontal whitespace counts.
    bool horizontal = true;
    bool gap = false;
#ifdef SCAN_MOTH_EXPRESSIONS
    uint32_t indent = 0;
#endif
    while (is_whitespace(lexer->lookahead)) {
        if (lexer->lookahead == '\r' || lexer->lookahead == '\n') {
#ifdef SCAN_MOTH_EXPRESSIONS
#ifdef SCAN_MOTH_BINDINGS
            if (moth && valid_symbols[ANNOTATION_OPERAND_END]) {
                // Commit the incomplete operand before recovery can take a
                // value or branch token from the next physical line.
                lexer->mark_end(lexer);
                advance_line_ending(lexer);
                lexer->result_symbol = ANNOTATION_OPERAND_END;
                return true;
            }
            if (moth && (valid_symbols[ANNOTATION_BREAK] || valid_symbols[ANNOTATION_STOP] ||
                         valid_symbols[CONFIGURATION_BREAK])) {
                return scan_annotation_break(lexer, valid_symbols);
            }
#endif
            if (valid_symbols[STATEMENT_BREAK]) return scan_statement_break(lexer, valid_symbols, recovery);
#endif
            if (!map && !quote && !moth) return false;
            horizontal = false;
        }
#ifdef SCAN_MOTH_EXPRESSIONS
        selection_gap &= lexer->lookahead == ' ' || lexer->lookahead == '\t';
        indent++;
#endif
        gap = true;
        lexer->advance(lexer, true);
    }

#ifdef SCAN_MOTH_BINDINGS
    if (moth && (valid_symbols[ANNOTATION_STOP] || valid_symbols[ANNOTATION_OPERAND_END]) &&
        (lexer->eof(lexer) || lexer->lookahead == '}')) {
        lexer->mark_end(lexer);
        if (!lexer->eof(lexer)) lexer->advance(lexer, false);
        lexer->result_symbol = valid_symbols[ANNOTATION_OPERAND_END] ? ANNOTATION_OPERAND_END : ANNOTATION_STOP;
        return true;
    }
#endif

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

#ifdef SCAN_MOTH_EXPRESSIONS
    if (moth && !gap && valid_symbols[SOURCE_CHAR_ESCAPE] && lexer->lookahead == '\\') {
        lexer->advance(lexer, false);
        const int32_t escaped = lexer->lookahead;
        if (escaped != '\'' && escaped != '\\' && escaped != 'n' && escaped != 'r' && escaped != 't') return false;
        lexer->advance(lexer, false);
        lexer->mark_end(lexer);
        // Leave an apostrophe available for local recovery when the required
        // closing quote of an escaped apostrophe was deleted.
        if (lexer->lookahead != '\'') return false;
        lexer->advance(lexer, false);
        lexer->result_symbol = SOURCE_CHAR_ESCAPE;
        return true;
    }
#endif

    // Only commit horizontal trivia when a payload actually follows. Skipped
    // trivia is not part of the opener's range; line endings block this token.
    if (payload_open && horizontal && lexer->lookahead == '(') {
        return finish_token(lexer, PAYLOAD_OPEN);
    }
    if (gap && field && horizontal && lexer->lookahead == '=') {
        lexer->advance(lexer, false);
        return finish_spaced_operator(lexer, FIELD_SEPARATOR);
    }
#ifdef SCAN_MOTH_EXPRESSIONS
    if (moth) {
        // A break token ends at column zero, before this scan's whitespace.
        const bool line_start = lexer->lookahead == '-' &&
                                (!horizontal || lexer->get_column(lexer) == indent);
        return scan_moth_expression(lexer, valid_symbols, horizontal, line_start, gap, selection_gap);
    }
#endif
    if (gap && map && lexer->lookahead == '-') {
        lexer->advance(lexer, false);
        if (lexer->lookahead != '>') return false;
        lexer->advance(lexer, false);
        return finish_spaced_operator(lexer, MAP_SEPARATOR);
    }
    return false;
}
