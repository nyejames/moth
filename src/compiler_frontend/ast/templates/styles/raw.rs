//! Built-in `$raw` template style support.
//!
//! WHAT:
//! - Disables the default template-body whitespace normalization (dedent/trim) for the
//!   current template while keeping all other template features intact.
//! - Child templates, expressions, and composition work the same as the default template.
//!
//! WHY:
//! - The compiler normalizes template body whitespace by default for readability.
//! - `$raw` provides an explicit opt-out for templates where authored whitespace must be
//!   preserved exactly as written. Raw strings inside templates use [`raw string`] syntax.

use crate::compiler_frontend::ast::templates::template::{BodyWhitespacePolicy, RAW_STYLE_ID};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;

pub(crate) fn configure_raw_style(build_state: &mut TemplateBuildState) {
    build_state.style.id = RAW_STYLE_ID;
    build_state.style.body_whitespace_policy = BodyWhitespacePolicy::StyleDirectiveControlled;
}
