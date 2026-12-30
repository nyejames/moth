//! JavaScript backend semantic correctness tests.
//!
//! These modules verify emitted backend behavior through direct HIR inputs. Most concerns inspect
//! generated source; runtime numeric invariants execute the emitted helpers in Node.js.

mod support;

mod assertions;
mod bindings;
mod byte_collections;
mod choices;
mod control_flow;
mod emission_policy;
mod expressions;
mod fast_numeric_runtime;
mod fast_store_conversion_runtime;
mod host;
mod inline_expressions;
mod io_input_runtime;
mod map_statements;
mod never_calls;
mod number_runtime;
mod numeric_carrier;
mod numeric_proofs;
mod numeric_statements;
mod prelude;
mod receiver_methods;
mod results;
mod runtime_helpers;
mod symbols;
mod uint_runtime;
mod value_use;
