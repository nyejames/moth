#include "tree_sitter/parser.h"
#include <stdlib.h>

enum Token {
  BLOCK_BREAK, SOFT_BREAK, INDENT, HEADING_MARKER, LIST_MARKER,
  TEXT, EXPRESSION_ANCHOR, OPAQUE_CHILD,
  CODE_OPEN, CODE_TEXT, CODE_CLOSE,
  ITALIC_OPEN, STRONG_OPEN, STRONG_ITALIC_OPEN,
  ITALIC_CLOSE, STRONG_CLOSE, STRONG_ITALIC_CLOSE,
  LINK_CANDIDATE, LINK_TARGET, LABEL_OPEN, LINK_LABEL, LABEL_CLOSE,
  SECTION_CANDIDATE, LITERAL_AT, SECTION_PADDING,
};

enum Line { START, CONTENT, HEADING, LIST_MARKER_END, HEADING_MARKER_END, ITEM, ITEM_LEADING };
typedef struct {
  enum Line line;
  unsigned stars;
  bool separator, no_label_close, after_section, pending, visible;
} Scanner;

static void next(TSLexer *lexer) { lexer->advance(lexer, false); }
static bool horizontal(int32_t c) { return c == ' ' || c == '\t'; }
static bool newline(int32_t c) { return c == '\n' || c == '\r'; }
// Unicode White_Space, also used by Rust's char::is_whitespace.
static bool whitespace(int32_t c) {
  return (c >= '\t' && c <= '\r') || c == ' ' || c == 0x85 || c == 0xa0 ||
         c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
         c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
}
static bool digit(int32_t c) { return c >= '0' && c <= '9'; }
static bool alpha(int32_t c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
static bool bullet(int32_t c) { return c == '-' || c == '+' || c == '*'; }
static void horizontal_run(TSLexer *lexer) { while (horizontal(lexer->lookahead)) next(lexer); }
static bool item_line(const Scanner *scanner) {
  return scanner->line == ITEM || scanner->line == ITEM_LEADING || scanner->line == LIST_MARKER_END;
}
static void continuation_indent(const Scanner *scanner, TSLexer *lexer) {
  if (item_line(scanner)) {
    while (whitespace(lexer->lookahead) && !newline(lexer->lookahead)) next(lexer);
  } else {
    horizontal_run(lexer);
  }
}
static void line_break(TSLexer *lexer) {
  int32_t first = lexer->lookahead;
  next(lexer);
  if (first == '\r' && lexer->lookahead == '\n') next(lexer);
}

static bool emit(TSLexer *lexer, enum Token token) { lexer->result_symbol = token; return true; }
// Layout and zero-width marks preserve a pending emphasis opener.
static bool place(Scanner *scanner, TSLexer *lexer, enum Token token, bool separator) {
  if (scanner->line == START) scanner->line = CONTENT;
  if (scanner->line == LIST_MARKER_END || scanner->line == ITEM_LEADING) scanner->line = ITEM;
  if (scanner->line == HEADING_MARKER_END) scanner->line = HEADING;
  scanner->separator = separator;
  scanner->after_section = token == SECTION_CANDIDATE;
  return emit(lexer, token);
}

static bool content(Scanner *scanner, TSLexer *lexer, enum Token token, bool separator) {
  scanner->pending = false;
  scanner->visible = true;
  return place(scanner, lexer, token, separator);
}

static void literalize_pending(Scanner *scanner) {
  if (scanner->pending) {
    scanner->stars = 0;
    scanner->pending = false;
    scanner->visible = true;
  }
}

// Consume the projected marker, not the source between its included delimiter ranges.
static bool expression(TSLexer *lexer) {
  next(lexer);
  if (lexer->lookahead != ']') return false;
  next(lexer);
  return true;
}

enum Prefix { PLAIN, BLANK, HEADING_PREFIX, ITEM_PREFIX, DYNAMIC, CHILD };
static bool marker_separator(TSLexer *lexer, bool direct) {
  int32_t separator = lexer->lookahead;
  bool matches = whitespace(separator) && !newline(separator);
  if (direct) lexer->mark_end(lexer);
  // A later byte of a non-ASCII scalar can change the decision on an edit.
  if (matches || separator > 127) next(lexer);
  return matches;
}

// A probe does not alter the committed token end.
static enum Prefix marker_prefix(TSLexer *lexer, bool direct, bool *visible, bool *parenthesis) {
  int32_t first = lexer->lookahead;
  if (first == '#') {
    unsigned count = 0;
    do { next(lexer); if (count < 7) ++count; } while (lexer->lookahead == '#');
    *visible = true;
    if (count > 6) return PLAIN;
  } else if (bullet(first)) {
    next(lexer);
    *visible = true;
  } else if (digit(first)) {
    do next(lexer); while (digit(lexer->lookahead));
    *visible = true;
    if (lexer->lookahead != '.' && lexer->lookahead != ')') return PLAIN;
    *parenthesis = lexer->lookahead == ')';
    next(lexer);
  } else {
    return PLAIN;
  }
  if (!marker_separator(lexer, direct)) return PLAIN;
  return first == '#' ? HEADING_PREFIX : ITEM_PREFIX;
}

// Probe past indentation on a later line without changing the committed token end.
// Labels additionally need to know whether the probe consumed visible text or `)`.
static enum Prefix line_prefix(TSLexer *lexer, bool *visible, bool *parenthesis) {
  horizontal_run(lexer);
  if (lexer->lookahead == '[') return expression(lexer) ? DYNAMIC : CHILD;
  if (whitespace(lexer->lookahead) || lexer->eof(lexer)) {
    while (whitespace(lexer->lookahead) && !newline(lexer->lookahead)) next(lexer);
    return newline(lexer->lookahead) || lexer->eof(lexer) ? BLANK : PLAIN;
  }
  return marker_prefix(lexer, false, visible, parenthesis);
}

static bool break_token(Scanner *scanner, TSLexer *lexer, const bool *valid) {
  line_break(lexer);
  lexer->mark_end(lexer);
  bool visible = false, parenthesis = false;
  bool item = item_line(scanner);
  bool padding = scanner->pending && scanner->after_section && valid[SECTION_PADDING];
  enum Prefix prefix = (valid[SOFT_BREAK] || padding) && (scanner->line == CONTENT || item)
                       ? line_prefix(lexer, &visible, &parenthesis) : BLANK;
  bool soft = prefix == PLAIN || prefix == DYNAMIC;
  enum Token token = !soft ? BLOCK_BREAK : padding ? SECTION_PADDING : SOFT_BREAK;
  if (!valid[token]) return false;
  scanner->line = !soft ? START : item ? ITEM_LEADING : CONTENT;
  scanner->separator = true;
  scanner->after_section = soft && padding && !scanner->visible;
  if (soft && !padding) literalize_pending(scanner);
  if (!soft) {
    scanner->stars = 0;
    scanner->pending = false;
    scanner->visible = false;
    scanner->no_label_close = false;
  }
  return emit(lexer, token);
}

static bool code_open(Scanner *scanner, TSLexer *lexer) {
  next(lexer);
  lexer->mark_end(lexer);
  if (lexer->lookahead == '`') {
    do next(lexer); while (lexer->lookahead == '`');
    lexer->mark_end(lexer);
    return content(scanner, lexer, TEXT, false);
  }
  while (!lexer->eof(lexer) && !newline(lexer->lookahead)) {
    if (lexer->lookahead == '[') {
      if (!expression(lexer)) break;
    } else if (lexer->lookahead == '`') {
      next(lexer);
      if (lexer->lookahead != '`') return content(scanner, lexer, CODE_OPEN, false);
      do next(lexer); while (lexer->lookahead == '`');
    } else {
      next(lexer);
    }
  }
  return content(scanner, lexer, TEXT, false);
}

static bool code_piece(Scanner *scanner, TSLexer *lexer) {
  if (lexer->lookahead == '[') {
    if (!expression(lexer)) return false;
    scanner->no_label_close = false;
    return emit(lexer, EXPRESSION_ANCHOR);
  }
  bool text = false;
  while (!lexer->eof(lexer) && !newline(lexer->lookahead) && lexer->lookahead != '[') {
    if (lexer->lookahead == '`') {
      lexer->mark_end(lexer);
      next(lexer);
      if (lexer->lookahead != '`') {
        if (!text) { lexer->mark_end(lexer); return emit(lexer, CODE_CLOSE); }
        return emit(lexer, CODE_TEXT);
      }
      do next(lexer); while (lexer->lookahead == '`');
    } else {
      next(lexer);
    }
    text = true;
  }
  lexer->mark_end(lexer);
  return text && emit(lexer, CODE_TEXT);
}

static bool target_prefix(TSLexer *lexer) {
  int32_t c = lexer->lookahead;
  if (c == '/' || c == '#' || c == '?') { next(lexer); return true; }
  if (c == '.') {
    next(lexer);
    if (lexer->lookahead == '.') next(lexer);
    if (lexer->lookahead != '/') return false;
  } else if (alpha(c)) {
    do { next(lexer); c = lexer->lookahead; }
    while (alpha(c) || digit(c) || c == '+' || c == '.' || c == '-');
    if (c != ':') return false;
  } else {
    return false;
  }
  next(lexer);
  return true;
}

enum Label { NO_CLOSE, EMPTY_LABEL, COMPLETE_LABEL };
static enum Label complete_label(TSLexer *lexer, bool heading) {
  bool visible = false;
  while (!lexer->eof(lexer)) {
    int32_t c = lexer->lookahead;
    if (c == ')') return visible ? COMPLETE_LABEL : EMPTY_LABEL;
    if (c == '[') return NO_CLOSE;
    if (newline(c)) {
      if (heading) return NO_CLOSE;
      line_break(lexer);
      bool parenthesis = false;
      enum Prefix prefix = line_prefix(lexer, &visible, &parenthesis);
      if (prefix != PLAIN) return NO_CLOSE;
      if (parenthesis) return visible ? COMPLETE_LABEL : EMPTY_LABEL;
      continue;
    }
    visible |= !whitespace(c);
    next(lexer);
  }
  return NO_CLOSE;
}

static unsigned emphasis_strength(const bool *valid) {
  if (valid[STRONG_ITALIC_CLOSE]) return 3;
  if (valid[STRONG_CLOSE]) return 2;
  return valid[ITALIC_CLOSE] ? 1 : 0;
}

// Look ahead to disambiguate references before splitting their actual source ranges.
// The zero-width result hands section ID spelling to the generated Unicode lexer.
static bool reference(Scanner *scanner, TSLexer *lexer) {
  lexer->mark_end(lexer);
  next(lexer);
  bool fragment = lexer->lookahead == '#';
  if (!target_prefix(lexer)) return content(scanner, lexer, LITERAL_AT, false);
  unsigned trailing_stars = 0;
  bool star_suffix = true;
  while (!lexer->eof(lexer) && !whitespace(lexer->lookahead)) {
    int32_t c = lexer->lookahead;
    if (c == '[') return content(scanner, lexer, LITERAL_AT, false);
    if (c == '*') {
      if (trailing_stars < 3) ++trailing_stars;
    } else if (trailing_stars) {
      star_suffix = false;
    }
    next(lexer);
  }
  bool separated = horizontal(lexer->lookahead);
  horizontal_run(lexer);
  bool heading = scanner->line == HEADING;
  if (!heading && newline(lexer->lookahead)) {
    separated = true;
    line_break(lexer);
    continuation_indent(scanner, lexer);
  }
  if (separated && lexer->lookahead == '(') {
    if (scanner->no_label_close) return content(scanner, lexer, LITERAL_AT, false);
    next(lexer);
    enum Label label = complete_label(lexer, heading);
    // Every label starting later before this same barrier is also unclosed.
    // An empty but closed label does not establish that fact.
    scanner->no_label_close = label == NO_CLOSE;
    return content(scanner, lexer, label == COMPLETE_LABEL ? LINK_CANDIDATE : LITERAL_AT, false);
  }
  if (fragment && (!trailing_stars || (scanner->stars && trailing_stars >= scanner->stars && star_suffix)))
    return place(scanner, lexer, SECTION_CANDIDATE, scanner->separator);
  return content(scanner, lexer, LITERAL_AT, false);
}

static bool reference_piece(Scanner *scanner, TSLexer *lexer, const bool *valid) {
  if (valid[LINK_TARGET]) {
    do next(lexer); while (!lexer->eof(lexer) && !whitespace(lexer->lookahead));
    return emit(lexer, LINK_TARGET);
  }
  if (valid[LABEL_OPEN]) {
    horizontal_run(lexer);
    if (newline(lexer->lookahead)) { line_break(lexer); continuation_indent(scanner, lexer); }
    if (lexer->lookahead != '(') return false;
    next(lexer);
    return emit(lexer, LABEL_OPEN);
  }
  if (valid[LINK_LABEL]) {
    while (!lexer->eof(lexer) && lexer->lookahead != ')') next(lexer);
    return emit(lexer, LINK_LABEL);
  }
  if (lexer->lookahead != ')') return false;
  next(lexer);
  return emit(lexer, LABEL_CLOSE);
}

static bool stars(Scanner *scanner, TSLexer *lexer, const bool *valid) {
  unsigned strength = scanner->stars, close = emphasis_strength(valid), count = 0;
  do {
    next(lexer);
    if (count < 4) ++count;
    if (strength && count == strength) {
      lexer->mark_end(lexer);
      // Keep the literal alternative in lockstep with the open span. Neither
      // may reinterpret a shorter run as a later opener before this closes.
      scanner->stars = 0;
      if (!scanner->pending) return content(scanner, lexer, close ? ITALIC_CLOSE + close - 1 : TEXT, false);
      scanner->pending = false;
      return place(scanner, lexer, close ? ITALIC_CLOSE + close - 1 : TEXT, false);
    }
  } while (lexer->lookahead == '*');
  int32_t following = lexer->lookahead;
  bool eof = lexer->eof(lexer);
  if (count == 1 && valid[LIST_MARKER] && scanner->line == START && marker_separator(lexer, true)) {
    scanner->line = LIST_MARKER_END;
    return emit(lexer, LIST_MARKER);
  }
  if (strength && scanner->pending && scanner->separator) {
    // Only an opener still waiting for visible content can be replaced.
    // Its grammatical alternative dies; the literal branch can start the new span.
    if (close) return false;
    scanner->pending = false;
    scanner->stars = strength = 0;
  }
  if (!strength && count <= 3 && valid[ITALIC_OPEN + count - 1] && scanner->separator &&
      !horizontal(following) && !newline(following) && !eof) {
    place(scanner, lexer, ITALIC_OPEN + count - 1, true);
    scanner->pending = true;
    scanner->stars = count;
    return true;
  }
  return content(scanner, lexer, TEXT, false);
}

void *tree_sitter_moth_markdown_external_scanner_create(void) {
  Scanner *scanner = malloc(sizeof(Scanner));
  *scanner = (Scanner){.line = START, .separator = true};
  return scanner;
}
void tree_sitter_moth_markdown_external_scanner_destroy(void *payload) { free(payload); }
unsigned tree_sitter_moth_markdown_external_scanner_serialize(void *payload, char *buffer) {
  Scanner *scanner = payload;
  buffer[0] = (char)(scanner->line | (scanner->stars << 3) |
                     (scanner->separator << 5) | (scanner->no_label_close << 6) |
                     (scanner->after_section << 7));
  buffer[1] = (char)(scanner->pending | (scanner->visible << 1));
  return 2;
}
void tree_sitter_moth_markdown_external_scanner_deserialize(void *payload, const char *buffer, unsigned length) {
  Scanner *scanner = payload;
  unsigned char state = length ? (unsigned char)buffer[0] : 1 << 5;
  unsigned char inline_state = length > 1 ? (unsigned char)buffer[1] : 0;
  *scanner = (Scanner){state & 7, (state >> 3) & 3, state & 32, state & 64, state & 128,
                       inline_state & 1, inline_state & 2};
}

bool tree_sitter_moth_markdown_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  Scanner *scanner = payload;
  // All external tokens are available during recovery, which must not emit an
  // empty synthetic reference transition or scan using the wrong lexical mode.
  if ((valid[BLOCK_BREAK] && valid[LINK_TARGET]) || lexer->eof(lexer)) return false;
  if (valid[LINK_TARGET] || valid[LABEL_OPEN] || valid[LINK_LABEL] || valid[LABEL_CLOSE])
    return reference_piece(scanner, lexer, valid);
  if (valid[CODE_TEXT] || valid[CODE_CLOSE]) return code_piece(scanner, lexer);
  int32_t c = lexer->lookahead;
  if (newline(c)) return break_token(scanner, lexer, valid);
  if (scanner->line == START && horizontal(c) && valid[INDENT]) {
    horizontal_run(lexer);
    lexer->mark_end(lexer);
    while (whitespace(lexer->lookahead) && !newline(lexer->lookahead)) next(lexer);
    if (newline(lexer->lookahead)) return break_token(scanner, lexer, valid);
    if (!lexer->eof(lexer)) return emit(lexer, INDENT);
    lexer->mark_end(lexer);
    scanner->no_label_close = false;
    return emit(lexer, BLOCK_BREAK);
  }
  if (c == '[') {
    scanner->no_label_close = false;
    if (expression(lexer)) return content(scanner, lexer, EXPRESSION_ANCHOR, false);
    scanner->stars = 0;
    return valid[OPAQUE_CHILD] && content(scanner, lexer, OPAQUE_CHILD, false);
  }
  if (c == '*') return stars(scanner, lexer, valid);
  if (c == '`' && valid[CODE_OPEN]) return code_open(scanner, lexer);
  if (c == '@' && valid[LITERAL_AT] && scanner->separator)
    return reference(scanner, lexer);
  if (scanner->pending && scanner->after_section && horizontal(c) && valid[SECTION_PADDING]) {
    // At the start of a block a zero-width ID removes the separator run.
    // Between words it removes one logical separator, including any break.
    next(lexer);
    lexer->mark_end(lexer);
    horizontal_run(lexer);
    if (!scanner->visible || newline(lexer->lookahead)) {
      lexer->mark_end(lexer);
    } else {
      scanner->after_section = false;
    }
    return emit(lexer, SECTION_PADDING);
  }
  if (scanner->line == START && valid[LIST_MARKER] && (c == '#' || bullet(c) || digit(c))) {
    bool visible = false, parenthesis = false;
    switch (marker_prefix(lexer, true, &visible, &parenthesis)) {
      case HEADING_PREFIX:
        scanner->line = HEADING_MARKER_END;
        return emit(lexer, HEADING_MARKER);
      case ITEM_PREFIX:
        scanner->line = LIST_MARKER_END;
        return emit(lexer, LIST_MARKER);
      default:
        return content(scanner, lexer, TEXT, false);
    }
  }
  if (!valid[TEXT]) return false;
  bool separator, blank = scanner->line == START, visible = false;
  if (horizontal(c)) literalize_pending(scanner);
  bool heading_separator = scanner->line == HEADING_MARKER_END;
  bool item_leading = scanner->line == LIST_MARKER_END || scanner->line == ITEM_LEADING;
  do {
    blank &= whitespace(lexer->lookahead);
    item_leading &= whitespace(lexer->lookahead);
    visible |= !horizontal(lexer->lookahead) && !item_leading && !heading_separator;
    separator = heading_separator || item_leading || horizontal(lexer->lookahead);
    heading_separator = false;
    next(lexer);
    c = lexer->lookahead;
  } while (!lexer->eof(lexer) && !newline(c) && c != '[' && c != '`' && c != '*' &&
           !(c == '@' && separator));
  if (blank && newline(c)) return break_token(scanner, lexer, valid);
  if (blank && lexer->eof(lexer)) return emit(lexer, BLOCK_BREAK);
  return visible ? content(scanner, lexer, TEXT, separator) : place(scanner, lexer, TEXT, separator);
}
