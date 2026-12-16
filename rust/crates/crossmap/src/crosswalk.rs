//! The crosswalk document: its types, and parsing a JSON value into one with every issue reported.
//!
//! Parsing checks each rule on its own (the syntax of every path, the fields each operation takes, that an `enum`'s
//! two maps are one bijection, that a template has a unique inverse); the properties of the rule list as a whole are
//! [`crate::validate_crosswalk`]'s. A `keep` path is read as the identity `move` from that path to itself, appended
//! after `rules` in the order listed, and a single-path rule that leaves out `to` has its `from` filled in, so a parsed
//! crosswalk holds only rules and every rule carries a `to`.

use std::sync::OnceLock;

use json_shape::{PathSegment, Value};

use crate::error::{CrossmapError, SyntaxIssue};
use crate::executor::Prepared;
use crate::js;
use crate::ops::template;
use crate::path::{PROTO, is_path};
use crate::when::When;

/// The direction a crosswalk runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// From the native shape to the shared shape.
    Encode,
    /// From the shared shape back to the native shape.
    Decode,
}

impl Direction {
    /// The direction's name in the format: `encode` or `decode`.
    pub fn name(self) -> &'static str {
        match self {
            Direction::Encode => "encode",
            Direction::Decode => "decode",
        }
    }
}

/// The textual forms `format` converts, each a bijection between its canonical text and a machine value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormatKind {
    /// An ISO-8601 date or timestamp and epoch milliseconds.
    IsoDateTime,
    /// A calendar date (`YYYY-MM-DD`) and the epoch milliseconds of its UTC midnight.
    IsoDate,
    /// A decimal number in text and the number.
    NumberText,
    /// `"true"` or `"false"` and the boolean.
    BooleanText,
    /// JSON text and the value it denotes.
    JsonText,
}

impl FormatKind {
    /// Every kind, in the order the format lists them.
    pub(crate) const ALL: [FormatKind; 5] = [
        FormatKind::IsoDateTime,
        FormatKind::IsoDate,
        FormatKind::NumberText,
        FormatKind::BooleanText,
        FormatKind::JsonText,
    ];

    /// The kind's name in the format.
    pub fn name(self) -> &'static str {
        match self {
            FormatKind::IsoDateTime => "isoDateTime",
            FormatKind::IsoDate => "isoDate",
            FormatKind::NumberText => "numberText",
            FormatKind::BooleanText => "booleanText",
            FormatKind::JsonText => "jsonText",
        }
    }
}

/// What an `aggregate` computes over the elements it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AggregateFunction {
    /// How many elements there are.
    Count,
    /// The sum of their numbers.
    Sum,
    /// The smallest of their numbers.
    Min,
    /// The largest of their numbers.
    Max,
}

impl AggregateFunction {
    /// Every function, in the order the format lists them.
    pub(crate) const ALL: [AggregateFunction; 4] = [
        AggregateFunction::Count,
        AggregateFunction::Sum,
        AggregateFunction::Min,
        AggregateFunction::Max,
    ];

    /// The function's name in the format.
    pub fn name(self) -> &'static str {
        match self {
            AggregateFunction::Count => "count",
            AggregateFunction::Sum => "sum",
            AggregateFunction::Min => "min",
            AggregateFunction::Max => "max",
        }
    }
}

/// A field a rule may carry. Which fields each operation takes is [`TWO_WAY_SHAPES`]' and [`ONE_WAY_SHAPES`]'s, which
/// the parser refuses any other field by and the JSON Schema lists the properties of each rule from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Op,
    From,
    To,
    When,
    Factor,
    Map,
    MapBack,
    Kind,
    Separator,
    Template,
    Exclude,
    Cases,
    Def,
    MaxDepth,
    Codec,
    Params,
    Direction,
    Value,
    Fn,
}

impl Field {
    /// The field's key in a rule.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Field::Op => "op",
            Field::From => "from",
            Field::To => "to",
            Field::When => "when",
            Field::Factor => "factor",
            Field::Map => "map",
            Field::MapBack => "mapBack",
            Field::Kind => "kind",
            Field::Separator => "separator",
            Field::Template => "template",
            Field::Exclude => "exclude",
            Field::Cases => "cases",
            Field::Def => "def",
            Field::MaxDepth => "maxDepth",
            Field::Codec => "codec",
            Field::Params => "params",
            Field::Direction => "direction",
            Field::Value => "value",
            Field::Fn => "fn",
        }
    }
}

/// The fields of one operation's rule and which of them a rule may leave out.
pub(crate) struct RuleShape {
    /// The operation's name, the value of `op`.
    pub(crate) op: &'static str,
    /// Every field the rule may carry, in the order the format lists them.
    pub(crate) fields: &'static [Field],
    /// The fields of `fields` a rule may leave out: the gate, and `to` where parsing fills it in from `from`.
    pub(crate) optional: &'static [Field],
    /// The directions a one-way rule may run in; empty for a two-way rule.
    pub(crate) directions: &'static [Direction],
}

impl RuleShape {
    /// The names of the fields the rule may carry.
    pub(crate) fn field_names(&self) -> Vec<&'static str> {
        self.fields.iter().map(|field| field.name()).collect()
    }
}

/// The two-way operations, in the order the format lists them.
pub(crate) const TWO_WAY_SHAPES: [RuleShape; 11] = [
    RuleShape {
        op: "move",
        fields: &[Field::Op, Field::From, Field::To, Field::When],
        optional: &[Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "scale",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Factor,
            Field::When,
        ],
        optional: &[Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "enum",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Map,
            Field::MapBack,
            Field::When,
        ],
        optional: &[Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "format",
        fields: &[Field::Op, Field::From, Field::To, Field::Kind, Field::When],
        optional: &[Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "split",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Separator,
            Field::When,
        ],
        optional: &[Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "template",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Template,
            Field::When,
        ],
        optional: &[Field::When],
        directions: &[],
    },
    RuleShape {
        op: "copy",
        fields: &[Field::Op, Field::From, Field::To, Field::When],
        optional: &[Field::When],
        directions: &[],
    },
    RuleShape {
        op: "residue",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Exclude,
            Field::When,
        ],
        optional: &[Field::From, Field::Exclude, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "union",
        fields: &[Field::Op, Field::From, Field::To, Field::Cases, Field::When],
        optional: &[Field::From, Field::To, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "recurse",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Def,
            Field::MaxDepth,
            Field::When,
        ],
        optional: &[Field::MaxDepth, Field::When],
        directions: &[],
    },
    RuleShape {
        op: "codec",
        fields: &[
            Field::Op,
            Field::From,
            Field::To,
            Field::Codec,
            Field::Params,
            Field::When,
        ],
        optional: &[Field::To, Field::Params, Field::When],
        directions: &[],
    },
];

/// The one-way operations, in the order the format lists them.
pub(crate) const ONE_WAY_SHAPES: [RuleShape; 3] = [
    RuleShape {
        op: "drop",
        fields: &[Field::Op, Field::From, Field::Direction, Field::When],
        optional: &[Field::When],
        directions: &[Direction::Encode],
    },
    RuleShape {
        op: "default",
        fields: &[
            Field::Op,
            Field::To,
            Field::Value,
            Field::Direction,
            Field::When,
        ],
        optional: &[Field::When],
        directions: &[Direction::Encode, Direction::Decode],
    },
    RuleShape {
        op: "aggregate",
        fields: &[
            Field::Op,
            Field::Fn,
            Field::From,
            Field::To,
            Field::Direction,
            Field::When,
        ],
        optional: &[Field::When],
        directions: &[Direction::Encode, Direction::Decode],
    },
];

/// The fields of a crosswalk document, in the order the format lists them.
pub(crate) const CROSSWALK_FIELDS: [&str; 7] = [
    "$schema", "source", "target", "defs", "rules", "keep", "oneWay",
];

/// The shape of the operation named `op` among `shapes`.
fn shape_of<'s>(shapes: &'s [RuleShape], op: Option<&str>) -> Option<&'s RuleShape> {
    shapes.iter().find(|shape| Some(shape.op) == op)
}

/// The paths and gate of a rule with one path on each side.
#[derive(Clone, Debug, PartialEq)]
pub struct SinglePath {
    /// The native-side path.
    pub from: String,
    /// The shared-side path.
    pub to: String,
    /// The rule's gate.
    pub when: Option<When>,
}

/// A named sub-crosswalk defined under top-level `defs`, invoked recursively by [`TwoWayRule::Recurse`].
#[derive(Clone, Debug, PartialEq)]
pub struct CrosswalkDef {
    /// Two-way rules evaluated within this recursive definition.
    pub rules: Vec<TwoWayRule>,
    /// One-way rules evaluated within this recursive definition.
    pub one_way: Vec<OneWayRule>,
}

/// One mutually exclusive arm of a [`TwoWayRule::Union`].
#[derive(Clone, Debug, PartialEq)]
pub struct UnionCase {
    /// Optional predicate evaluated while encoding against the matched `from` value.
    pub encode_when: Option<When>,
    /// Optional predicate evaluated while decoding against the matched `to` value.
    pub decode_when: Option<When>,
    /// Two-way rules evaluated within this arm.
    pub rules: Vec<TwoWayRule>,
    /// One-way rules evaluated within this arm.
    pub one_way: Vec<OneWayRule>,
}

/// A two-way rule: both directions derive from it.
#[derive(Clone, Debug, PartialEq)]
pub enum TwoWayRule {
    /// Carries any JSON value across unchanged.
    Move(SinglePath),
    /// Multiplies by `factor` while encoding and divides by it while decoding.
    Scale {
        /// The paths and gate.
        path: SinglePath,
        /// A finite, non-zero factor.
        factor: f64,
    },
    /// Maps text through `map` while encoding and through its inverse `map_back` while decoding.
    Enum {
        /// The paths and gate.
        path: SinglePath,
        /// The encode mapping, injective.
        map: Vec<(String, String)>,
        /// Exactly the inverse of `map`.
        map_back: Vec<(String, String)>,
    },
    /// Parses a textual form while encoding and renders its canonical text while decoding.
    Format {
        /// The paths and gate.
        path: SinglePath,
        /// The textual form.
        kind: FormatKind,
    },
    /// Cuts text at every separator while encoding and joins the parts while decoding.
    Split {
        /// The paths and gate.
        path: SinglePath,
        /// A non-empty separator.
        separator: String,
    },
    /// Renders several fields into one text while encoding and splits them back out while decoding.
    Template {
        /// Each placeholder name with the path of its field, in the order a JavaScript object lists the names.
        from: Vec<(String, String)>,
        /// The path of the rendered text.
        to: String,
        /// The template text.
        template: String,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Writes one value to several places while encoding, and requires the copies to agree while decoding.
    Copy {
        /// The path of the value.
        from: String,
        /// Two or more paths of the copies.
        to: Vec<String>,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Captures unmapped object keys under `from` into `to` while encoding, and restores them while decoding.
    Residue {
        /// Optional native-side container path (`None` captures at the document root).
        from: Option<String>,
        /// The shared-side path where captured unmapped keys are stored.
        to: String,
        /// Optional member keys excluded from residue capture.
        exclude: Vec<String>,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Dispatches to the unique matching arm among `cases` using directional predicates.
    Union {
        /// Optional native-side container path (`None` transforms at the document root).
        from: Option<String>,
        /// Optional shared-side container path (`None` transforms at the document root).
        to: Option<String>,
        /// Mutually exclusive transformation arms.
        cases: Vec<UnionCase>,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Invokes a named rule definition from top-level `defs` recursively up to `max_depth`.
    Recurse {
        /// The native-side path.
        from: String,
        /// The shared-side path.
        to: String,
        /// Name of a definition in top-level `defs`.
        def: String,
        /// Optional recursion limit in `1..=500` (defaults to `64`).
        max_depth: Option<usize>,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Applies a named [`crate::ValueCodec`] from a [`crate::CodecRegistry`].
    Codec {
        /// The paths and gate.
        path: SinglePath,
        /// Registered codec name.
        codec: String,
        /// Optional static parameter object passed to the codec.
        params: Option<Value>,
    },
}

impl TwoWayRule {
    /// The operation's name in the format.
    pub fn op(&self) -> &'static str {
        match self {
            TwoWayRule::Move(_) => "move",
            TwoWayRule::Scale { .. } => "scale",
            TwoWayRule::Enum { .. } => "enum",
            TwoWayRule::Format { .. } => "format",
            TwoWayRule::Split { .. } => "split",
            TwoWayRule::Template { .. } => "template",
            TwoWayRule::Copy { .. } => "copy",
            TwoWayRule::Residue { .. } => "residue",
            TwoWayRule::Union { .. } => "union",
            TwoWayRule::Recurse { .. } => "recurse",
            TwoWayRule::Codec { .. } => "codec",
        }
    }

    /// The rule's gate.
    pub fn when(&self) -> Option<&When> {
        match self {
            TwoWayRule::Move(path)
            | TwoWayRule::Scale { path, .. }
            | TwoWayRule::Enum { path, .. }
            | TwoWayRule::Format { path, .. }
            | TwoWayRule::Split { path, .. }
            | TwoWayRule::Codec { path, .. } => path.when.as_ref(),
            TwoWayRule::Template { when, .. }
            | TwoWayRule::Copy { when, .. }
            | TwoWayRule::Residue { when, .. }
            | TwoWayRule::Union { when, .. }
            | TwoWayRule::Recurse { when, .. } => when.as_ref(),
        }
    }
}

/// The paths a two-way rule reads and writes, in the order its operation takes and produces values: encode reads
/// `from` and writes `to`, decode the reverse. Whole-document `residue` or `union` rules leave `from` or `to` empty
/// when omitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSides {
    /// The native-side paths.
    pub from: Vec<String>,
    /// The shared-side paths.
    pub to: Vec<String>,
}

/// The sides of a two-way rule: a template reads its fields in its `from` record's order, a copy writes several
/// targets, `residue`/`union` omit whole-document root paths, and every other rule has one path on each side.
pub fn rule_sides(rule: &TwoWayRule) -> RuleSides {
    match rule {
        TwoWayRule::Template { from, to, .. } => RuleSides {
            from: from.iter().map(|(_, path)| path.clone()).collect(),
            to: vec![to.clone()],
        },
        TwoWayRule::Copy { from, to, .. } => RuleSides {
            from: vec![from.clone()],
            to: to.clone(),
        },
        TwoWayRule::Residue { from, to, .. } => RuleSides {
            from: from.iter().cloned().collect(),
            to: vec![to.clone()],
        },
        TwoWayRule::Union { from, to, .. } => RuleSides {
            from: from.iter().cloned().collect(),
            to: to.iter().cloned().collect(),
        },
        TwoWayRule::Recurse { from, to, .. } => RuleSides {
            from: vec![from.clone()],
            to: vec![to.clone()],
        },
        TwoWayRule::Move(path)
        | TwoWayRule::Scale { path, .. }
        | TwoWayRule::Enum { path, .. }
        | TwoWayRule::Format { path, .. }
        | TwoWayRule::Split { path, .. }
        | TwoWayRule::Codec { path, .. } => RuleSides {
            from: vec![path.from.clone()],
            to: vec![path.to.clone()],
        },
    }
}

/// A one-way rule: explicitly lossy, applying in one direction.
#[derive(Clone, Debug, PartialEq)]
pub enum OneWayRule {
    /// Declares that `from` is deliberately not carried across while encoding.
    Drop {
        /// The native-side path left behind.
        from: String,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Inserts `value` at `to` while running in `direction`, when `to` is still absent from the output.
    Default {
        /// The wildcard-free path of the value.
        to: String,
        /// The value.
        value: Value,
        /// The direction it applies in.
        direction: Direction,
        /// The rule's gate.
        when: Option<When>,
    },
    /// Writes the count, sum, minimum or maximum of the elements `from` reaches, grouped at the wildcards `to` keeps.
    Aggregate {
        /// The function.
        function: AggregateFunction,
        /// The path of the elements.
        from: String,
        /// The path of the results, with fewer wildcards than `from`.
        to: String,
        /// The direction it applies in.
        direction: Direction,
        /// The rule's gate.
        when: Option<When>,
    },
}

impl OneWayRule {
    /// The rule's gate.
    pub fn when(&self) -> Option<&When> {
        match self {
            OneWayRule::Drop { when, .. }
            | OneWayRule::Default { when, .. }
            | OneWayRule::Aggregate { when, .. } => when.as_ref(),
        }
    }
}

/// A parsed crosswalk. It is built only by [`parse_crosswalk`] and cannot be changed afterwards, so the prepared form
/// the executor builds the first time it is used stays the crosswalk's own.
#[derive(Clone, Debug)]
pub struct Crosswalk {
    schema: Option<String>,
    source: String,
    target: String,
    defs: Vec<(String, CrosswalkDef)>,
    rules: Vec<TwoWayRule>,
    one_way: Vec<OneWayRule>,
    pub(crate) prepared: OnceLock<Result<Prepared, CrossmapError>>,
}

impl PartialEq for Crosswalk {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.source == other.source
            && self.target == other.target
            && self.defs == other.defs
            && self.rules == other.rules
            && self.one_way == other.one_way
    }
}

impl Crosswalk {
    /// The address of the JSON Schema the document declares itself written against. It has no part in encoding,
    /// decoding or validation.
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// The label of the native shape.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The label of the shared shape.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Named rule definitions under `defs`, invoked recursively by `recurse` rules.
    pub fn defs(&self) -> &[(String, CrosswalkDef)] {
        &self.defs
    }

    /// The two-way rules, kept paths included as the moves they stand for.
    pub fn rules(&self) -> &[TwoWayRule] {
        &self.rules
    }

    /// The one-way rules.
    pub fn one_way(&self) -> &[OneWayRule] {
        &self.one_way
    }

    /// The parsed crosswalk as a JSON document: defaults filled in, kept paths as moves, every `to` present.
    pub fn to_value(&self) -> Value {
        let mut pairs = Vec::new();
        if let Some(schema) = &self.schema {
            pairs.push(("$schema".to_owned(), text(schema)));
        }
        pairs.push(("source".to_owned(), text(&self.source)));
        pairs.push(("target".to_owned(), text(&self.target)));
        if !self.defs.is_empty() {
            pairs.push((
                "defs".to_owned(),
                Value::Object(
                    self.defs
                        .iter()
                        .map(|(name, def)| (name.clone(), def_value(def)))
                        .collect(),
                ),
            ));
        }
        pairs.push((
            "rules".to_owned(),
            Value::Array(self.rules.iter().map(two_way_value).collect()),
        ));
        pairs.push((
            "oneWay".to_owned(),
            Value::Array(self.one_way.iter().map(one_way_value).collect()),
        ));
        Value::Object(pairs)
    }
}

impl serde::Serialize for Crosswalk {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Crosswalk {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        parse_crosswalk(&value).map_err(serde::de::Error::custom)
    }
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn record(pairs: &[(String, String)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| (key.clone(), text(value)))
            .collect(),
    )
}

fn with_when(mut pairs: Vec<(String, Value)>, when: Option<&When>) -> Value {
    if let Some(when) = when {
        pairs.push(("when".to_owned(), when.json().clone()));
    }
    Value::Object(pairs)
}

fn single(op: &str, path: &SinglePath, extra: Vec<(String, Value)>) -> Value {
    let mut pairs = vec![
        ("op".to_owned(), text(op)),
        ("from".to_owned(), text(&path.from)),
        ("to".to_owned(), text(&path.to)),
    ];
    pairs.extend(extra);
    with_when(pairs, path.when.as_ref())
}

fn def_value(def: &CrosswalkDef) -> Value {
    let mut pairs = vec![(
        "rules".to_owned(),
        Value::Array(def.rules.iter().map(two_way_value).collect()),
    )];
    if !def.one_way.is_empty() {
        pairs.push((
            "oneWay".to_owned(),
            Value::Array(def.one_way.iter().map(one_way_value).collect()),
        ));
    }
    Value::Object(pairs)
}

fn union_case_value(case: &UnionCase) -> Value {
    let mut pairs = Vec::new();
    if let Some(when) = &case.encode_when {
        pairs.push(("encodeWhen".to_owned(), when.json().clone()));
    }
    if let Some(when) = &case.decode_when {
        pairs.push(("decodeWhen".to_owned(), when.json().clone()));
    }
    pairs.push((
        "rules".to_owned(),
        Value::Array(case.rules.iter().map(two_way_value).collect()),
    ));
    if !case.one_way.is_empty() {
        pairs.push((
            "oneWay".to_owned(),
            Value::Array(case.one_way.iter().map(one_way_value).collect()),
        ));
    }
    Value::Object(pairs)
}

fn two_way_value(rule: &TwoWayRule) -> Value {
    match rule {
        TwoWayRule::Move(path) => single("move", path, Vec::new()),
        TwoWayRule::Scale { path, factor } => single(
            "scale",
            path,
            vec![("factor".to_owned(), Value::Number(*factor))],
        ),
        TwoWayRule::Enum {
            path,
            map,
            map_back,
        } => single(
            "enum",
            path,
            vec![
                ("map".to_owned(), record(map)),
                ("mapBack".to_owned(), record(map_back)),
            ],
        ),
        TwoWayRule::Format { path, kind } => {
            single("format", path, vec![("kind".to_owned(), text(kind.name()))])
        }
        TwoWayRule::Split { path, separator } => single(
            "split",
            path,
            vec![("separator".to_owned(), text(separator))],
        ),
        TwoWayRule::Template {
            from,
            to,
            template,
            when,
        } => with_when(
            vec![
                ("op".to_owned(), text("template")),
                ("from".to_owned(), record(from)),
                ("to".to_owned(), text(to)),
                ("template".to_owned(), text(template)),
            ],
            when.as_ref(),
        ),
        TwoWayRule::Copy { from, to, when } => with_when(
            vec![
                ("op".to_owned(), text("copy")),
                ("from".to_owned(), text(from)),
                (
                    "to".to_owned(),
                    Value::Array(to.iter().map(|path| text(path)).collect()),
                ),
            ],
            when.as_ref(),
        ),
        TwoWayRule::Residue {
            from,
            to,
            exclude,
            when,
        } => {
            let mut pairs = vec![("op".to_owned(), text("residue"))];
            if let Some(from) = from {
                pairs.push(("from".to_owned(), text(from)));
            }
            pairs.push(("to".to_owned(), text(to)));
            if !exclude.is_empty() {
                pairs.push((
                    "exclude".to_owned(),
                    Value::Array(exclude.iter().map(|key| text(key)).collect()),
                ));
            }
            with_when(pairs, when.as_ref())
        }
        TwoWayRule::Union {
            from,
            to,
            cases,
            when,
        } => {
            let mut pairs = vec![("op".to_owned(), text("union"))];
            if let Some(from) = from {
                pairs.push(("from".to_owned(), text(from)));
            }
            if let Some(to) = to {
                pairs.push(("to".to_owned(), text(to)));
            }
            pairs.push((
                "cases".to_owned(),
                Value::Array(cases.iter().map(union_case_value).collect()),
            ));
            with_when(pairs, when.as_ref())
        }
        TwoWayRule::Recurse {
            from,
            to,
            def,
            max_depth,
            when,
        } => {
            let mut pairs = vec![
                ("op".to_owned(), text("recurse")),
                ("from".to_owned(), text(from)),
                ("to".to_owned(), text(to)),
                ("def".to_owned(), text(def)),
            ];
            if let Some(max_depth) = max_depth {
                pairs.push(("maxDepth".to_owned(), Value::Number(*max_depth as f64)));
            }
            with_when(pairs, when.as_ref())
        }
        TwoWayRule::Codec {
            path,
            codec,
            params,
        } => {
            let mut extra = vec![("codec".to_owned(), text(codec))];
            if let Some(params) = params {
                extra.push(("params".to_owned(), params.clone()));
            }
            single("codec", path, extra)
        }
    }
}

fn one_way_value(rule: &OneWayRule) -> Value {
    match rule {
        OneWayRule::Drop { from, when } => with_when(
            vec![
                ("op".to_owned(), text("drop")),
                ("from".to_owned(), text(from)),
                ("direction".to_owned(), text("encode")),
            ],
            when.as_ref(),
        ),
        OneWayRule::Default {
            to,
            value,
            direction,
            when,
        } => with_when(
            vec![
                ("op".to_owned(), text("default")),
                ("to".to_owned(), text(to)),
                ("value".to_owned(), value.clone()),
                ("direction".to_owned(), text(direction.name())),
            ],
            when.as_ref(),
        ),
        OneWayRule::Aggregate {
            function,
            from,
            to,
            direction,
            when,
        } => with_when(
            vec![
                ("op".to_owned(), text("aggregate")),
                ("fn".to_owned(), text(function.name())),
                ("from".to_owned(), text(from)),
                ("to".to_owned(), text(to)),
                ("direction".to_owned(), text(direction.name())),
            ],
            when.as_ref(),
        ),
    }
}

/// The message of a path field that is not a well-formed path.
const PATH_MESSAGE: &str = "not a well-formed path (a key, then any of '.key', '[\"quoted key\"]', '[n]' or '[]'; bare keys are [A-Za-z0-9_-]+, and no key may be __proto__)";

/// Collects the issues of one parse, each prefixed with the dotted path of its field.
struct Reader {
    issues: Vec<SyntaxIssue>,
}

/// A location in the document being parsed.
#[derive(Clone)]
struct At(Vec<String>);

impl At {
    fn key(&self, key: &str) -> At {
        let mut path = self.0.clone();
        path.push(key.to_owned());
        At(path)
    }

    fn index(&self, index: usize) -> At {
        self.key(&index.to_string())
    }

    fn text(&self) -> String {
        if self.0.is_empty() {
            "(root)".to_owned()
        } else {
            self.0.join(".")
        }
    }
}

fn kind_name(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

impl Reader {
    fn issue(&mut self, at: &At, message: impl AsRef<str>) {
        self.issues.push(SyntaxIssue {
            message: format!("{}: {}", at.text(), message.as_ref()),
        });
    }

    fn expected(&mut self, at: &At, expected: &str, found: Option<&Value>) {
        self.issue(
            at,
            format!(
                "Invalid input: expected {expected}, received {}",
                kind_name(found)
            ),
        );
    }

    /// The members of a record, or `None` with an issue when the value is not one.
    fn object<'v>(&mut self, at: &At, value: &'v Value) -> Option<&'v [(String, Value)]> {
        match value {
            Value::Object(pairs) => Some(pairs),
            other => {
                self.expected(at, "object", Some(other));
                None
            }
        }
    }

    /// Reports every key of a record that is not among `known`.
    fn strict(&mut self, at: &At, pairs: &[(String, Value)], known: &[&str]) {
        let unknown: Vec<String> = js::ordered_pairs(pairs)
            .into_iter()
            .filter(|(key, _)| !known.contains(&key.as_str()))
            .map(|(key, _)| js::quote(key))
            .collect();
        match unknown.len() {
            0 => {}
            1 => self.issue(at, format!("Unrecognized key: {}", unknown.join(", "))),
            _ => self.issue(at, format!("Unrecognized keys: {}", unknown.join(", "))),
        }
    }

    fn string(&mut self, at: &At, value: Option<&Value>) -> Option<String> {
        match value {
            Some(Value::String(text)) => Some(text.clone()),
            other => {
                self.expected(at, "string", other);
                None
            }
        }
    }

    fn path(&mut self, at: &At, value: Option<&Value>) -> Option<String> {
        let path = self.string(at, value)?;
        if is_path(&path) {
            Some(path)
        } else {
            self.issue(at, PATH_MESSAGE);
            None
        }
    }

    /// An optional path field: `Some(None)` when absent, `None` when present and invalid.
    fn optional_path(&mut self, at: &At, value: Option<&Value>) -> Option<Option<String>> {
        match value {
            None => Some(None),
            present => self.path(at, present).map(Some),
        }
    }

    fn when(&mut self, at: &At, value: Option<&Value>) -> Option<Option<When>> {
        let Some(value) = value else {
            return Some(None);
        };
        match When::read(value) {
            Ok(when) => Some(Some(when)),
            Err(issues) => {
                for issue in issues {
                    let mut place = at.clone();
                    for segment in &issue.path {
                        place = match segment {
                            PathSegment::Key(key) => place.key(key),
                            PathSegment::Index(index) => place.index(*index),
                        };
                    }
                    self.issue(&place, &issue.message);
                }
                None
            }
        }
    }

    fn string_record(&mut self, at: &At, value: Option<&Value>) -> Option<Vec<(String, String)>> {
        let pairs = match value {
            Some(Value::Object(pairs)) => pairs,
            other => {
                self.expected(at, "record", other);
                return None;
            }
        };
        let mut read = Vec::new();
        let mut sound = true;
        for (key, member) in js::ordered_pairs(pairs) {
            match self.string(&at.key(key), Some(member)) {
                Some(text) => read.push((key.clone(), text)),
                None => sound = false,
            }
        }
        sound.then_some(read)
    }

    fn direction(
        &mut self,
        at: &At,
        value: Option<&Value>,
        allowed: &[Direction],
    ) -> Option<Direction> {
        let found = allowed
            .iter()
            .copied()
            .find(|direction| value == Some(&Value::String(direction.name().to_owned())));
        if found.is_none() {
            let names: Vec<String> = allowed
                .iter()
                .map(|direction| js::quote(direction.name()))
                .collect();
            if names.len() == 1 {
                self.issue(at, format!("Invalid input: expected {}", names.join("")));
            } else {
                self.issue(
                    at,
                    format!("Invalid option: expected one of {}", names.join("|")),
                );
            }
        }
        found
    }

    fn two_way(&mut self, at: &At, value: &Value) -> Option<TwoWayRule> {
        let pairs = self.object(at, value)?;
        let get = |key: &str| member(pairs, key);
        let op = get("op").and_then(Value::as_str);
        let Some(shape) = shape_of(&TWO_WAY_SHAPES, op) else {
            self.issue(
                &at.key("op"),
                "Invalid input: expected one of \"move\"|\"scale\"|\"enum\"|\"format\"|\"split\"|\"template\"|\"copy\"|\"residue\"|\"union\"|\"recurse\"|\"codec\"",
            );
            return None;
        };
        let before = self.issues.len();
        let rule = match op {
            Some("template") => self.template(at, pairs),
            Some("copy") => self.copy(at, pairs),
            Some("residue") => self.residue(at, pairs),
            Some("union") => self.union(at, pairs),
            Some("recurse") => self.recurse(at, pairs),
            Some(single_op) => self.single(at, single_op, pairs),
            None => None,
        };
        self.strict(at, pairs, &shape.field_names());
        rule.filter(|_| self.issues.len() == before)
    }

    fn rule_list(
        &mut self,
        at: &At,
        value: Option<&Value>,
        required: bool,
    ) -> Option<Vec<TwoWayRule>> {
        match value {
            None if !required => Some(Vec::new()),
            Some(Value::Array(items)) => {
                let before = self.issues.len();
                let mut rules = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    if let Some(rule) = self.two_way(&at.index(index), item) {
                        rules.push(rule);
                    }
                }
                (self.issues.len() == before).then_some(rules)
            }
            other => {
                self.expected(at, "array", other);
                None
            }
        }
    }

    fn one_way_list(&mut self, at: &At, value: Option<&Value>) -> Option<Vec<OneWayRule>> {
        match value {
            None => Some(Vec::new()),
            Some(Value::Array(items)) => {
                let before = self.issues.len();
                let mut rules = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    if let Some(rule) = self.one_way(&at.index(index), item) {
                        rules.push(rule);
                    }
                }
                (self.issues.len() == before).then_some(rules)
            }
            other => {
                self.expected(at, "array", other);
                None
            }
        }
    }

    fn non_empty_name(&mut self, at: &At, value: Option<&Value>, label: &str) -> Option<String> {
        let name = self.string(at, value)?;
        if name.is_empty() {
            self.issue(at, format!("{label} must be a non-empty string"));
            return None;
        }
        if name == PROTO {
            self.issue(at, format!("{label} cannot be {PROTO}"));
            return None;
        }
        Some(name)
    }

    fn residue(&mut self, at: &At, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from = self.optional_path(&at.key("from"), get("from"));
        let to = self.path(&at.key("to"), get("to"));
        let exclude = match get("exclude") {
            None => Some(Vec::new()),
            Some(Value::Array(items)) => {
                let mut keys = Vec::with_capacity(items.len());
                let mut sound = true;
                for (index, item) in items.iter().enumerate() {
                    if let Some(key) = self.non_empty_name(
                        &at.key("exclude").index(index),
                        Some(item),
                        "excluded key",
                    ) {
                        keys.push(key);
                    } else {
                        sound = false;
                    }
                }
                sound.then_some(keys)
            }
            other => {
                self.expected(&at.key("exclude"), "array", other);
                None
            }
        };
        let when = self.when(&at.key("when"), get("when"));
        Some(TwoWayRule::Residue {
            from: from?,
            to: to?,
            exclude: exclude?,
            when: when?,
        })
    }

    fn union_case(&mut self, at: &At, value: &Value) -> Option<UnionCase> {
        let pairs = self.object(at, value)?;
        let get = |key: &str| member(pairs, key);
        let before = self.issues.len();
        let encode_when = self.when(&at.key("encodeWhen"), get("encodeWhen"));
        let decode_when = self.when(&at.key("decodeWhen"), get("decodeWhen"));
        let rules = self.rule_list(&at.key("rules"), get("rules"), true);
        let one_way = self.one_way_list(&at.key("oneWay"), get("oneWay"));
        self.strict(at, pairs, &["encodeWhen", "decodeWhen", "rules", "oneWay"]);
        if self.issues.len() != before {
            return None;
        }
        Some(UnionCase {
            encode_when: encode_when?,
            decode_when: decode_when?,
            rules: rules?,
            one_way: one_way?,
        })
    }

    fn union(&mut self, at: &At, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from = self.optional_path(&at.key("from"), get("from"));
        let to = self.optional_path(&at.key("to"), get("to"));
        let cases = match get("cases") {
            Some(Value::Array(items)) => {
                if items.is_empty() {
                    self.issue(
                        &at.key("cases"),
                        "union cases must contain at least one case",
                    );
                    None
                } else {
                    let before = self.issues.len();
                    let mut parsed = Vec::with_capacity(items.len());
                    for (index, item) in items.iter().enumerate() {
                        if let Some(case) = self.union_case(&at.key("cases").index(index), item) {
                            parsed.push(case);
                        }
                    }
                    (self.issues.len() == before).then_some(parsed)
                }
            }
            other => {
                self.expected(&at.key("cases"), "array", other);
                None
            }
        };
        let when = self.when(&at.key("when"), get("when"));
        Some(TwoWayRule::Union {
            from: from?,
            to: to?,
            cases: cases?,
            when: when?,
        })
    }

    fn recurse(&mut self, at: &At, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from = self.path(&at.key("from"), get("from"));
        let to = self.path(&at.key("to"), get("to"));
        let def = self.non_empty_name(&at.key("def"), get("def"), "def");
        let max_depth = match get("maxDepth") {
            None => Some(None),
            Some(Value::Number(depth))
                if depth.is_finite()
                    && depth.fract() == 0.0
                    && *depth >= 1.0
                    && *depth <= 500.0 =>
            {
                Some(Some(*depth as usize))
            }
            Some(Value::Number(_)) => {
                self.issue(
                    &at.key("maxDepth"),
                    "maxDepth must be an integer between 1 and 500",
                );
                None
            }
            other => {
                self.expected(&at.key("maxDepth"), "number", other);
                None
            }
        };
        let when = self.when(&at.key("when"), get("when"));
        Some(TwoWayRule::Recurse {
            from: from?,
            to: to?,
            def: def?,
            max_depth: max_depth?,
            when: when?,
        })
    }

    fn def_body(&mut self, at: &At, value: &Value) -> Option<CrosswalkDef> {
        let pairs = self.object(at, value)?;
        let get = |key: &str| member(pairs, key);
        let before = self.issues.len();
        let rules = self.rule_list(&at.key("rules"), get("rules"), true);
        let one_way = self.one_way_list(&at.key("oneWay"), get("oneWay"));
        self.strict(at, pairs, &["rules", "oneWay"]);
        if self.issues.len() != before {
            return None;
        }
        Some(CrosswalkDef {
            rules: rules?,
            one_way: one_way?,
        })
    }

    fn single(&mut self, at: &At, op: &str, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from = self.path(&at.key("from"), get("from"));
        let to = self.optional_path(&at.key("to"), get("to"));
        let when = self.when(&at.key("when"), get("when"));
        let rule = match op {
            "move" => Some(Rest::Move),
            "scale" => self
                .factor(&at.key("factor"), get("factor"))
                .map(Rest::Scale),
            "enum" => {
                let map = self.string_record(&at.key("map"), get("map"));
                let map_back = self.string_record(&at.key("mapBack"), get("mapBack"));
                match (map, map_back) {
                    (Some(map), Some(map_back)) => Some(Rest::Enum(map, map_back)),
                    _ => None,
                }
            }
            "format" => self
                .format_kind(&at.key("kind"), get("kind"))
                .map(Rest::Format),
            "split" => self
                .separator(&at.key("separator"), get("separator"))
                .map(Rest::Split),
            "codec" => {
                let codec = self.non_empty_name(&at.key("codec"), get("codec"), "codec");
                let params = match get("params") {
                    None => Some(None),
                    Some(value @ Value::Object(_)) => Some(Some(without_prototype_keys(value))),
                    other => {
                        self.expected(&at.key("params"), "object", other);
                        None
                    }
                };
                match (codec, params) {
                    (Some(codec), Some(params)) => Some(Rest::Codec(codec, params)),
                    _ => None,
                }
            }
            _ => None,
        };
        let (from, to, when, rest) = (from?, to?, when?, rule?);
        let path = SinglePath {
            to: to.unwrap_or_else(|| from.clone()),
            from,
            when,
        };
        Some(match rest {
            Rest::Move => TwoWayRule::Move(path),
            Rest::Scale(factor) => TwoWayRule::Scale { path, factor },
            Rest::Enum(map, map_back) => {
                if !self.bijection(at, &map, &map_back) {
                    return None;
                }
                TwoWayRule::Enum {
                    path,
                    map,
                    map_back,
                }
            }
            Rest::Format(kind) => TwoWayRule::Format { path, kind },
            Rest::Split(separator) => TwoWayRule::Split { path, separator },
            Rest::Codec(codec, params) => TwoWayRule::Codec {
                path,
                codec,
                params,
            },
        })
    }

    fn factor(&mut self, at: &At, value: Option<&Value>) -> Option<f64> {
        match value {
            Some(Value::Number(factor)) if factor.is_finite() && *factor != 0.0 => Some(*factor),
            Some(Value::Number(_)) => {
                self.issue(
                    at,
                    "factor must be a finite non-zero number: decode divides by it",
                );
                None
            }
            other => {
                self.expected(at, "number", other);
                None
            }
        }
    }

    fn format_kind(&mut self, at: &At, value: Option<&Value>) -> Option<FormatKind> {
        let found = FormatKind::ALL
            .into_iter()
            .find(|kind| value.and_then(Value::as_str) == Some(kind.name()));
        if found.is_none() {
            let names: Vec<String> = FormatKind::ALL
                .iter()
                .map(|kind| js::quote(kind.name()))
                .collect();
            self.issue(
                at,
                format!("Invalid option: expected one of {}", names.join("|")),
            );
        }
        found
    }

    fn separator(&mut self, at: &At, value: Option<&Value>) -> Option<String> {
        let separator = self.string(at, value)?;
        if separator.is_empty() {
            self.issue(
                at,
                "separator must be non-empty: an empty separator makes decode's join ambiguous",
            );
            return None;
        }
        Some(separator)
    }

    /// Checks that `map_back` is exactly the inverse of an injective `map`.
    fn bijection(
        &mut self,
        at: &At,
        map: &[(String, String)],
        map_back: &[(String, String)],
    ) -> bool {
        let before = self.issues.len();
        let mut image: Vec<&str> = map.iter().map(|(_, to)| to.as_str()).collect();
        image.sort_unstable();
        image.dedup();
        if image.len() != map.len() {
            self.issue(
                &at.key("map"),
                "map must be injective: two keys mapping to one value have no inverse",
            );
        }
        if map_back.len() != image.len() {
            self.issue(
                &at.key("mapBack"),
                "mapBack must hold exactly the image of map: an entry map never produces, or a produced value it lacks, has no inverse",
            );
        }
        for (from, to) in map {
            let back = map_back
                .iter()
                .find(|(key, _)| key == to)
                .map(|(_, value)| value);
            if back != Some(from) {
                self.issue(
                    &at.key("mapBack"),
                    format!("mapBack must invert map: map sends {from} to {to} but mapBack does not send {to} back to {from}"),
                );
            }
        }
        self.issues.len() == before
    }

    fn template(&mut self, at: &At, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from_at = at.key("from");
        let from = match get("from") {
            Some(Value::Object(pairs)) => {
                let mut read = Vec::new();
                let mut sound = true;
                for (name, path) in js::ordered_pairs(pairs) {
                    if !template::is_placeholder_name(name) {
                        self.issue(
                            &from_at.key(name),
                            "a template field name is [A-Za-z0-9_]+ other than __proto__",
                        );
                        sound = false;
                    }
                    match self.path(&from_at.key(name), Some(path)) {
                        Some(path) => read.push((name.clone(), path)),
                        None => sound = false,
                    }
                }
                sound.then_some(read)
            }
            other => {
                self.expected(&from_at, "record", other);
                None
            }
        };
        let to = self.path(&at.key("to"), get("to"));
        let text = self.string(&at.key("template"), get("template"));
        let when = self.when(&at.key("when"), get("when"));
        let (from, to, text, when) = (from?, to?, text?, when?);
        let names: Vec<&str> = from.iter().map(|(name, _)| name.as_str()).collect();
        let problems = match template::parse(&text) {
            Ok(pieces) => template::problems(&pieces, &names),
            Err(message) => vec![message],
        };
        if !problems.is_empty() {
            for problem in problems {
                self.issue(&at.key("template"), problem);
            }
            return None;
        }
        Some(TwoWayRule::Template {
            from,
            to,
            template: text,
            when,
        })
    }

    fn copy(&mut self, at: &At, pairs: &[(String, Value)]) -> Option<TwoWayRule> {
        let get = |key: &str| member(pairs, key);
        let from = self.path(&at.key("from"), get("from"));
        let to_at = at.key("to");
        let to = match get("to") {
            Some(Value::Array(items)) => {
                let mut read = Vec::new();
                let mut sound = true;
                for (index, item) in items.iter().enumerate() {
                    match self.path(&to_at.index(index), Some(item)) {
                        Some(path) => read.push(path),
                        None => sound = false,
                    }
                }
                if items.len() < 2 {
                    self.issue(&to_at, "a copy writes at least two paths: one is a move");
                    sound = false;
                }
                sound.then_some(read)
            }
            other => {
                self.expected(&to_at, "array", other);
                None
            }
        };
        let when = self.when(&at.key("when"), get("when"));
        Some(TwoWayRule::Copy {
            from: from?,
            to: to?,
            when: when?,
        })
    }

    fn one_way(&mut self, at: &At, value: &Value) -> Option<OneWayRule> {
        let pairs = self.object(at, value)?;
        let get = |key: &str| member(pairs, key);
        let before = self.issues.len();
        let Some(shape) = shape_of(&ONE_WAY_SHAPES, get("op").and_then(Value::as_str)) else {
            self.issue(
                &at.key("op"),
                "Invalid input: expected one of \"drop\"|\"default\"|\"aggregate\"",
            );
            return None;
        };
        let rule = match shape.op {
            "drop" => {
                let from = self.path(&at.key("from"), get("from"));
                let direction =
                    self.direction(&at.key("direction"), get("direction"), shape.directions);
                let when = self.when(&at.key("when"), get("when"));
                match (from, direction, when) {
                    (Some(from), Some(_), Some(when)) => Some(OneWayRule::Drop { from, when }),
                    _ => None,
                }
            }
            "default" => {
                let to = self.path(&at.key("to"), get("to"));
                let value = match get("value") {
                    Some(value) => Some(without_prototype_keys(value)),
                    None => {
                        self.issue(
                            &at.key("value"),
                            "Invalid input: expected JSON value, received undefined",
                        );
                        None
                    }
                };
                let direction =
                    self.direction(&at.key("direction"), get("direction"), shape.directions);
                let when = self.when(&at.key("when"), get("when"));
                match (to, value, direction, when) {
                    (Some(to), Some(value), Some(direction), Some(when)) => {
                        Some(OneWayRule::Default {
                            to,
                            value,
                            direction,
                            when,
                        })
                    }
                    _ => None,
                }
            }
            "aggregate" => {
                let function = AggregateFunction::ALL
                    .into_iter()
                    .find(|function| get("fn").and_then(Value::as_str) == Some(function.name()));
                if function.is_none() {
                    self.issue(
                        &at.key("fn"),
                        "Invalid option: expected one of \"count\"|\"sum\"|\"min\"|\"max\"",
                    );
                }
                let from = self.path(&at.key("from"), get("from"));
                let to = self.path(&at.key("to"), get("to"));
                let direction =
                    self.direction(&at.key("direction"), get("direction"), shape.directions);
                let when = self.when(&at.key("when"), get("when"));
                match (function, from, to, direction, when) {
                    (Some(function), Some(from), Some(to), Some(direction), Some(when)) => {
                        Some(OneWayRule::Aggregate {
                            function,
                            from,
                            to,
                            direction,
                            when,
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        self.strict(at, pairs, &shape.field_names());
        rule.filter(|_| self.issues.len() == before)
    }
}

/// The member of a record under `key`.
fn member<'v>(pairs: &'v [(String, Value)], key: &str) -> Option<&'v Value> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, member)| member)
}

/// The two-way rule's fields beyond its paths and gate, read before the rule is assembled.
enum Rest {
    Move,
    Scale(f64),
    Enum(Vec<(String, String)>, Vec<(String, String)>),
    Format(FormatKind),
    Split(String),
    Codec(String, Option<Value>),
}

/// A JSON value with every `__proto__` key removed, as trilean's JSON value schema reads a value.
fn without_prototype_keys(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(without_prototype_keys).collect()),
        Value::Object(pairs) => Value::Object(
            pairs
                .iter()
                .filter(|(key, _)| key != PROTO)
                .map(|(key, member)| (key.clone(), without_prototype_keys(member)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Parses a JSON value as a crosswalk document.
///
/// # Errors
///
/// [`CrossmapError::Syntax`] carrying every issue found, not just the first.
pub fn parse_crosswalk(document: &Value) -> Result<Crosswalk, CrossmapError> {
    let mut reader = Reader { issues: Vec::new() };
    let root = At(Vec::new());
    let Some(pairs) = reader.object(&root, document) else {
        return Err(CrossmapError::Syntax {
            issues: reader.issues,
        });
    };
    let get = |key: &str| member(pairs, key);
    let schema = match get("$schema") {
        None => None,
        present => reader.string(&root.key("$schema"), present),
    };
    let source = reader.string(&root.key("source"), get("source"));
    let target = reader.string(&root.key("target"), get("target"));
    let mut defs = Vec::new();
    match get("defs") {
        None => {}
        Some(Value::Object(entries)) => {
            for (name, body) in js::ordered_pairs(entries) {
                let entry_at = root.key("defs").key(name);
                if name.is_empty() || name == PROTO {
                    reader.issue(
                        &entry_at,
                        if name.is_empty() {
                            "def name must be non-empty"
                        } else {
                            "def name cannot be __proto__"
                        },
                    );
                } else if let Some(def) = reader.def_body(&entry_at, body) {
                    defs.push((name.clone(), def));
                }
            }
        }
        Some(other) => reader.expected(&root.key("defs"), "object", Some(other)),
    }
    let mut rules = Vec::new();
    match get("rules") {
        None => {}
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(rule) = reader.two_way(&root.key("rules").index(index), item) {
                    rules.push(rule);
                }
            }
        }
        Some(other) => reader.expected(&root.key("rules"), "array", Some(other)),
    }
    match get("keep") {
        None => {}
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(path) = reader.path(&root.key("keep").index(index), Some(item)) {
                    rules.push(TwoWayRule::Move(SinglePath {
                        from: path.clone(),
                        to: path,
                        when: None,
                    }));
                }
            }
        }
        Some(other) => reader.expected(&root.key("keep"), "array", Some(other)),
    }
    let mut one_way = Vec::new();
    match get("oneWay") {
        None => {}
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(rule) = reader.one_way(&root.key("oneWay").index(index), item) {
                    one_way.push(rule);
                }
            }
        }
        Some(other) => reader.expected(&root.key("oneWay"), "array", Some(other)),
    }
    reader.strict(&root, pairs, &CROSSWALK_FIELDS);
    match (source, target) {
        (Some(source), Some(target)) if reader.issues.is_empty() => Ok(Crosswalk {
            schema,
            source,
            target,
            defs,
            rules,
            one_way,
            prepared: OnceLock::new(),
        }),
        _ => Err(CrossmapError::Syntax {
            issues: reader.issues,
        }),
    }
}
