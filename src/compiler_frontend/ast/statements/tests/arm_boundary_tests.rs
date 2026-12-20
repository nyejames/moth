//! Recovery regressions for arm headers with a missing colon.

use super::*;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;

#[test]
fn missing_colon_leaves_the_next_same_depth_arm_unconsumed() {
    let source = "if score {\n    case bad\n        f({:\n            if x {\n                case 1: f()\n            }\n        })\n        [:é case Ready: {ok}; =>]\n    else:\n}\n";
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let path = paths
        .try_intern_portable_path("test.moth", &mut strings)
        .expect("test path fits");
    let mut spans = ExtendedSpanBuilder::new();
    let tokens = tokenize(
        source,
        path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut paths,
        SourceId::COMPILATION_ROOT,
        &mut spans,
    )
    .expect("the malformed header still tokenizes");
    let range = tokens
        .tokens
        .full_range()
        .expect("fixture retains all tokens");
    let mut cursor =
        AstCursor::from_source_tokens(&tokens.tokens, range).expect("valid token view");
    while !cursor.is_at_end() && cursor.current_tag() != TokenTag::CASE {
        cursor.advance();
    }
    assert_eq!(cursor.current_tag(), TokenTag::CASE);
    let span = cursor.current_span();
    cursor.advance();

    let Err(ExpressionParseError::Diagnostic(diagnostic)) = consume_arm_colon(&mut cursor, span)
    else {
        panic!("the missing colon must be an authored diagnostic");
    };
    assert_eq!(diagnostic.primary_span(), Some(span));
    assert_eq!(cursor.current_tag(), TokenTag::ELSE);
    let fallback_start = source.find("else:").expect("fixture contains fallback") as u32;
    let fallback_span =
        LocalSpan::exact(fallback_start, 4, &mut spans).expect("fallback span fits");
    assert_eq!(cursor.current_span().local(), fallback_span);
}
