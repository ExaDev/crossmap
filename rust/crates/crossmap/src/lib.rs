//! A bidirectional crosswalk codec.
//!
//! One crosswalk document describes how to map between a dataset's native JSON shape and a shared target shape, and
//! that one document derives both directions: every two-way operation knows its own inverse, so [`decode`] undoes
//! [`encode`] over the paths the crosswalk maps. What cannot be undone is declared as one-way rules. Rules are gated
//! with trilean predicate trees.
//!
//! Documents are [`Value`]s, an ordered JSON value whose numbers are doubles read and written as JavaScript reads and
//! writes them, so a document means here what it means to JavaScript's `JSON.parse`. The crate does no input or
//! output and compiles to `wasm32-unknown-unknown`.

#![forbid(unsafe_code)]

mod crosswalk;
mod error;
mod executor;
mod js;
mod ops;
mod output;
mod path;
mod roundtrip;
pub mod schema;
mod validate;
mod when;

pub use crosswalk::{
    AggregateFunction, Crosswalk, CrosswalkDef, Direction, FormatKind, OneWayRule, RuleSides,
    SinglePath, TwoWayRule, UnionCase, parse_crosswalk, rule_sides,
};
pub use error::{CrossmapError, CrosswalkIssue, SyntaxIssue};
pub use executor::{
    Compiled, compile_crosswalk, decode, decode_with_codecs, encode, encode_with_codecs,
};
pub use js::{canonical_json, js_ordered, stringify, stringify_pretty};
pub use json_shape::Value;
pub use ops::codec::{CodecRegistry, ValueCodec};
pub use path::{
    EmptySite, PathMatch, PathStep, Reading, TrailStep, format_path, format_trail, is_path,
    parse_path, read_path, wildcard_count,
};
pub use roundtrip::{assert_round_trip, assert_round_trip_with_codecs};
pub use validate::{validate_crosswalk, validate_crosswalk_with_codecs};
pub use when::{Gate, When, WhenElement};

// The Rust examples of the repository's README.md and docs/usage.md, compiled and run as this crate's doctests, so neither
// can show code that does not build or results the codec does not give. Only under rustdoc's doctest pass, which is the one build
// that reads the file: a crate built from its published package never evaluates the path.
#[cfg(doctest)]
#[doc = include_str!("../../../../README.md")]
struct ReadmeExamples;

#[cfg(doctest)]
#[doc = include_str!("../../../../docs/usage.md")]
struct UsageExamples;
