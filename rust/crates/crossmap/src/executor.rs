//! Running a crosswalk: encode, decode, and the prepared form both run from.
//!
//! Every read path is read from the input as given and every write path is written into a fresh output, so the input
//! is never changed and rule order carries no meaning (the path uniqueness [`crate::validate_crosswalk`] enforces is
//! what makes that safe). Two-way non-residue rules write first (tracking consumed source locations), then `residue`
//! rules capture remaining unmapped keys on encode or restore them on decode, then one-way rules run, and an output
//! array left with an element no rule wrote is refused.

use std::collections::BTreeMap;

use json_shape::Value;

use crate::crosswalk::{Crosswalk, Direction, OneWayRule, TwoWayRule, UnionCase, rule_sides};
use crate::error::CrossmapError;
use crate::ops::codec::CodecRegistry;
use crate::ops::{self, aggregate, format, template};
use crate::output::Node;
use crate::path::{
    ElementGate, EmptySite, PROTO, PathStep, TrailStep, bind, format_trail, parse_path, read_trail,
    walk, walk_optional, wildcard_indexes,
};
use crate::validate::validate_crosswalk;
use crate::when::{Gate, WhenElement};

/// The rule index of a failure no single rule owns: a gap in an output array is the absence of a write.
const NO_SINGLE_RULE: i64 = -1;

/// Default maximum recursion depth when `maxDepth` is omitted on `op: "recurse"`.
const DEFAULT_MAX_DEPTH: usize = 64;

/// One read path of a rule in one direction.
#[derive(Clone, Debug)]
struct ReadSide {
    path: String,
    steps: Vec<PathStep>,
}

#[derive(Clone, Debug)]
enum RuleKind {
    Standard,
    Residue,
    Union { cases: Vec<PreparedBlock> },
    Recurse { def: String, max_depth: usize },
}

/// One two-way rule prepared for one direction.
#[derive(Clone, Debug)]
struct RulePlan {
    index: usize,
    /// The read path the rule walks, which every other read path pairs with element by element. `None` when
    /// `from`/`to` was omitted on a whole-document `residue` or `union` rule.
    governing: Option<ReadSide>,
    other_reads: Vec<ReadSide>,
    writes: Vec<Vec<PathStep>>,
    /// Every read path, as an operation's failure names them.
    read_path: String,
    /// Every write path, as a write's failure names them.
    write_path: String,
    /// The governing path through each of its wildcards: the arrays a per-element gate's references are rebased onto.
    arrays: Vec<Vec<PathStep>>,
    /// A template's parsed pieces.
    pieces: Vec<template::Piece>,
    kind: RuleKind,
}

/// A crosswalk block (root, `union` case, or `def`) prepared for one direction.
#[derive(Clone, Debug)]
struct Plan {
    direction: Direction,
    rules: Vec<RulePlan>,
}

/// Both directional plans for one rule block.
#[derive(Clone, Debug)]
struct PreparedBlock {
    encode: Plan,
    decode: Plan,
}

impl PreparedBlock {
    fn plan(&self, direction: Direction) -> &Plan {
        match direction {
            Direction::Encode => &self.encode,
            Direction::Decode => &self.decode,
        }
    }
}

/// A crosswalk validated and prepared once, for both directions, including top-level `defs`.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    root: PreparedBlock,
    defs: BTreeMap<String, PreparedBlock>,
}

#[derive(Clone, Copy)]
struct ExecCtx<'a> {
    prepared: &'a Prepared,
    crosswalk: &'a Crosswalk,
    codecs: &'a CodecRegistry,
    depth: usize,
}

/// Trie recording source-document locations read by non-residue rules on `encode`, so `residue` omits them cleanly.
#[derive(Clone, Debug, Default)]
enum ConsumedNode {
    #[default]
    None,
    All,
    Object(BTreeMap<String, ConsumedNode>),
    Array(BTreeMap<usize, ConsumedNode>),
}

impl ConsumedNode {
    fn mark_trail(&mut self, trail: &[TrailStep]) {
        let Some((first, rest)) = trail.split_first() else {
            *self = ConsumedNode::All;
            return;
        };
        if matches!(self, ConsumedNode::All) {
            return;
        }
        match first {
            TrailStep::Key(key) => {
                if !matches!(self, ConsumedNode::Object(_)) {
                    *self = ConsumedNode::Object(BTreeMap::new());
                }
                if let ConsumedNode::Object(children) = self {
                    children.entry(key.clone()).or_default().mark_trail(rest);
                }
            }
            TrailStep::Index(index) => {
                if !matches!(self, ConsumedNode::Array(_)) {
                    *self = ConsumedNode::Array(BTreeMap::new());
                }
                if let ConsumedNode::Array(children) = self {
                    children.entry(*index).or_default().mark_trail(rest);
                }
            }
        }
    }

    fn merge_at(&mut self, prefix: &[TrailStep], sub: &ConsumedNode) {
        if matches!(sub, ConsumedNode::None) {
            return;
        }
        let Some((first, rest)) = prefix.split_first() else {
            self.merge(sub);
            return;
        };
        if matches!(self, ConsumedNode::All) {
            return;
        }
        match first {
            TrailStep::Key(key) => {
                if !matches!(self, ConsumedNode::Object(_)) {
                    *self = ConsumedNode::Object(BTreeMap::new());
                }
                if let ConsumedNode::Object(children) = self {
                    children.entry(key.clone()).or_default().merge_at(rest, sub);
                }
            }
            TrailStep::Index(index) => {
                if !matches!(self, ConsumedNode::Array(_)) {
                    *self = ConsumedNode::Array(BTreeMap::new());
                }
                if let ConsumedNode::Array(children) = self {
                    children.entry(*index).or_default().merge_at(rest, sub);
                }
            }
        }
    }

    fn merge(&mut self, other: &ConsumedNode) {
        match (self, other) {
            (_, ConsumedNode::None) | (ConsumedNode::All, _) => {}
            (slot @ ConsumedNode::None, src) => *slot = src.clone(),
            (slot, ConsumedNode::All) => *slot = ConsumedNode::All,
            (ConsumedNode::Object(left), ConsumedNode::Object(right)) => {
                for (key, value) in right {
                    left.entry(key.clone()).or_default().merge(value);
                }
            }
            (ConsumedNode::Array(left), ConsumedNode::Array(right)) => {
                for (index, value) in right {
                    left.entry(*index).or_default().merge(value);
                }
            }
            (slot, src) => *slot = src.clone(),
        }
    }

    fn at_trail(&self, trail: &[TrailStep]) -> Option<&ConsumedNode> {
        let mut current = self;
        for step in trail {
            current = match (current, step) {
                (ConsumedNode::All, _) => return Some(&ConsumedNode::All),
                (ConsumedNode::Object(map), TrailStep::Key(key)) => map.get(key)?,
                (ConsumedNode::Array(map), TrailStep::Index(index)) => map.get(index)?,
                _ => return None,
            };
        }
        Some(current)
    }
}

/// A crosswalk prepared for running any number of times: [`Compiled::encode`] and [`Compiled::decode`] have exactly
/// the semantics of [`encode`] and [`decode`] on the crosswalk.
#[derive(Clone, Copy, Debug)]
pub struct Compiled<'c> {
    crosswalk: &'c Crosswalk,
    prepared: &'c Prepared,
}

impl<'c> Compiled<'c> {
    /// The underlying parsed crosswalk.
    #[must_use]
    pub fn crosswalk(&self) -> &'c Crosswalk {
        self.crosswalk
    }

    /// Encodes a native document into the shared shape, as [`encode`] does.
    ///
    /// # Errors
    ///
    /// As [`encode`], apart from the structural check, which compiling has already passed.
    pub fn encode(&self, document: &Value) -> Result<Value, CrossmapError> {
        let empty = CodecRegistry::new();
        self.encode_with_codecs(document, &empty)
    }

    /// Encodes a native document into the shared shape using custom codecs in `codecs`.
    ///
    /// # Errors
    ///
    /// As [`encode`], including missing or failing custom codecs.
    pub fn encode_with_codecs(
        &self,
        document: &Value,
        codecs: &CodecRegistry,
    ) -> Result<Value, CrossmapError> {
        let ctx = ExecCtx {
            prepared: self.prepared,
            crosswalk: self.crosswalk,
            codecs,
            depth: 0,
        };
        run_root(
            ctx,
            self.crosswalk.rules(),
            self.crosswalk.one_way(),
            &self.prepared.root.encode,
            document,
        )
    }

    /// Decodes a shared document back into the native shape, as [`decode`] does.
    ///
    /// # Errors
    ///
    /// As [`decode`], apart from the structural check, which compiling has already passed.
    pub fn decode(&self, document: &Value) -> Result<Value, CrossmapError> {
        let empty = CodecRegistry::new();
        self.decode_with_codecs(document, &empty)
    }

    /// Decodes a shared document back into the native shape using custom codecs in `codecs`.
    ///
    /// # Errors
    ///
    /// As [`decode`], including missing or failing custom codecs.
    pub fn decode_with_codecs(
        &self,
        document: &Value,
        codecs: &CodecRegistry,
    ) -> Result<Value, CrossmapError> {
        let ctx = ExecCtx {
            prepared: self.prepared,
            crosswalk: self.crosswalk,
            codecs,
            depth: 0,
        };
        run_root(
            ctx,
            self.crosswalk.rules(),
            self.crosswalk.one_way(),
            &self.prepared.root.decode,
            document,
        )
    }
}

/// Validates and prepares a crosswalk for encoding and decoding any number of documents. The prepared form is kept
/// with the crosswalk, so compiling it again (as [`encode`] and [`decode`] do on every call) costs nothing.
///
/// # Errors
///
/// [`CrossmapError::Structure`] when the crosswalk fails structural validation.
pub fn compile_crosswalk(crosswalk: &Crosswalk) -> Result<Compiled<'_>, CrossmapError> {
    let prepared = crosswalk.prepared.get_or_init(|| prepare(crosswalk));
    match prepared {
        Ok(prepared) => Ok(Compiled {
            crosswalk,
            prepared,
        }),
        Err(error) => Err(error.clone()),
    }
}

/// Encodes a native document into the shared shape. A rule's `when` is evaluated against `document`.
///
/// # Errors
///
/// [`CrossmapError::Structure`] when the crosswalk fails structural validation; [`CrossmapError::RuleApplication`]
/// when a read path is absent, a value does not fit an operation, two rules claim one output location, or an output
/// array is left with an element no rule wrote; [`CrossmapError::WhenEvaluation`] when a gate cannot be evaluated.
pub fn encode(crosswalk: &Crosswalk, document: &Value) -> Result<Value, CrossmapError> {
    compile_crosswalk(crosswalk)?.encode(document)
}

/// Encodes a native document into the shared shape with custom [`CodecRegistry`] hooks.
///
/// # Errors
///
/// As [`encode`], plus missing or failing `op: "codec"` entries.
pub fn encode_with_codecs(
    crosswalk: &Crosswalk,
    document: &Value,
    codecs: &CodecRegistry,
) -> Result<Value, CrossmapError> {
    compile_crosswalk(crosswalk)?.encode_with_codecs(document, codecs)
}

/// Decodes a shared document back into the native shape: every two-way rule's paths swapped and each operation's
/// inverse applied. A rule's `when` is evaluated against `document`, the shared document.
///
/// # Errors
///
/// As [`encode`].
pub fn decode(crosswalk: &Crosswalk, document: &Value) -> Result<Value, CrossmapError> {
    compile_crosswalk(crosswalk)?.decode(document)
}

/// Decodes a shared document back into the native shape with custom [`CodecRegistry`] hooks.
///
/// # Errors
///
/// As [`decode`], plus missing or failing `op: "codec"` entries.
pub fn decode_with_codecs(
    crosswalk: &Crosswalk,
    document: &Value,
    codecs: &CodecRegistry,
) -> Result<Value, CrossmapError> {
    compile_crosswalk(crosswalk)?.decode_with_codecs(document, codecs)
}

fn prepare(crosswalk: &Crosswalk) -> Result<Prepared, CrossmapError> {
    let issues = validate_crosswalk(crosswalk);
    if !issues.is_empty() {
        return Err(CrossmapError::Structure { issues });
    }
    let mut defs = BTreeMap::new();
    for (name, def) in crosswalk.defs() {
        defs.insert(name.clone(), prepare_block(&def.rules)?);
    }
    Ok(Prepared {
        root: prepare_block(crosswalk.rules())?,
        defs,
    })
}

fn prepare_block(rules: &[TwoWayRule]) -> Result<PreparedBlock, CrossmapError> {
    Ok(PreparedBlock {
        encode: plan_rules(rules, Direction::Encode)?,
        decode: plan_rules(rules, Direction::Decode)?,
    })
}

fn read_side(path: &str) -> Result<ReadSide, CrossmapError> {
    Ok(ReadSide {
        path: path.to_owned(),
        steps: parse_path(path)?,
    })
}

fn plan_rules(rules: &[TwoWayRule], direction: Direction) -> Result<Plan, CrossmapError> {
    let mut plans = Vec::with_capacity(rules.len());
    for (index, rule) in rules.iter().enumerate() {
        let sides = rule_sides(rule);
        let (reads, writes) = match direction {
            Direction::Encode => (sides.from, sides.to),
            Direction::Decode => (sides.to, sides.from),
        };
        let mut read_sides = reads
            .iter()
            .map(|path| read_side(path))
            .collect::<Result<Vec<_>, _>>()?;
        let kind = match rule {
            TwoWayRule::Residue { .. } => RuleKind::Residue,
            TwoWayRule::Union { cases, .. } => RuleKind::Union {
                cases: cases
                    .iter()
                    .map(|case| prepare_block(&case.rules))
                    .collect::<Result<Vec<_>, _>>()?,
            },
            TwoWayRule::Recurse { def, max_depth, .. } => RuleKind::Recurse {
                def: def.clone(),
                max_depth: max_depth.unwrap_or(DEFAULT_MAX_DEPTH),
            },
            _ => {
                if read_sides.is_empty() {
                    return Err(CrossmapError::syntax("a rule with no read path"));
                }
                RuleKind::Standard
            }
        };
        let governing = if read_sides.is_empty() {
            None
        } else {
            Some(read_sides.remove(0))
        };
        let arrays = governing
            .as_ref()
            .map(|gov| {
                gov.steps
                    .iter()
                    .enumerate()
                    .filter(|(_, step)| matches!(step, PathStep::Wildcard))
                    .map(|(position, _)| gov.steps[..=position].to_vec())
                    .collect()
            })
            .unwrap_or_default();
        let pieces = match rule {
            TwoWayRule::Template { template, .. } => {
                template::parse(template).map_err(CrossmapError::syntax)?
            }
            _ => Vec::new(),
        };
        plans.push(RulePlan {
            index,
            governing,
            other_reads: read_sides,
            writes: writes
                .iter()
                .map(|path| parse_path(path))
                .collect::<Result<_, _>>()?,
            read_path: if reads.is_empty() {
                "(root)".to_owned()
            } else {
                reads.join(", ")
            },
            write_path: if writes.is_empty() {
                "(root)".to_owned()
            } else {
                writes.join(", ")
            },
            arrays,
            pieces,
            kind,
        });
    }
    Ok(Plan {
        direction,
        rules: plans,
    })
}

fn run_root(
    ctx: ExecCtx<'_>,
    rules: &[TwoWayRule],
    one_way: &[OneWayRule],
    plan: &Plan,
    document: &Value,
) -> Result<Value, CrossmapError> {
    let mut target = Node::root();
    let mut consumed = ConsumedNode::None;
    run_block(
        ctx,
        rules,
        one_way,
        plan,
        document,
        &mut target,
        &mut consumed,
    )?;
    target
        .finish()
        .map_err(|hole| CrossmapError::RuleApplication {
            rule_index: NO_SINGLE_RULE,
            path: format_trail(&hole),
            detail: "no rule wrote this array element, so the array would have a gap".to_owned(),
        })
}

fn run_block(
    ctx: ExecCtx<'_>,
    rules: &[TwoWayRule],
    one_way: &[OneWayRule],
    plan: &Plan,
    document: &Value,
    target: &mut Node,
    consumed: &mut ConsumedNode,
) -> Result<(), CrossmapError> {
    // Pass 1: non-residue two-way rules.
    for (rule, rule_plan) in rules.iter().zip(&plan.rules) {
        if !matches!(rule, TwoWayRule::Residue { .. }) {
            apply_two_way(
                ctx,
                rule,
                rule_plan,
                plan.direction,
                document,
                target,
                consumed,
            )?;
        }
    }
    // Pass 2: on encode, record trails explicitly dropped by one-way rules before running residue rules.
    let rule_count = rules.len();
    let mut active_one_way = Vec::with_capacity(one_way.len());
    for rule in one_way {
        let active = match rule.when() {
            Some(when) => when.admits(document, None)?,
            None => true,
        };
        active_one_way.push(active);
        if active
            && plan.direction == Direction::Encode
            && let OneWayRule::Drop { from, .. } = rule
        {
            let steps = parse_path(from)?;
            let _ = walk_optional(document, &steps, None, &mut |trail, _| {
                consumed.mark_trail(trail);
                Ok(())
            })?;
        }
    }
    // Pass 3: residue two-way rules.
    for (rule, rule_plan) in rules.iter().zip(&plan.rules) {
        if matches!(rule, TwoWayRule::Residue { .. }) {
            apply_residue(rule, rule_plan, plan.direction, document, target, consumed)?;
        }
    }
    // Pass 4: remaining one-way rules.
    for ((position, rule), active) in one_way.iter().enumerate().zip(active_one_way) {
        if !active {
            continue;
        }
        apply_one_way(rule, plan.direction, document, target).map_err(|detail| {
            let path = match rule {
                OneWayRule::Default { to, .. } => to,
                OneWayRule::Drop { from, .. } | OneWayRule::Aggregate { from, .. } => from,
            };
            CrossmapError::rule(rule_count + position, path.clone(), detail)
        })?;
    }
    Ok(())
}

fn apply_one_way(
    rule: &OneWayRule,
    direction: Direction,
    document: &Value,
    target: &mut Node,
) -> Result<(), String> {
    match rule {
        OneWayRule::Drop { .. } => Ok(()),
        OneWayRule::Aggregate {
            function,
            from,
            to,
            direction: applies,
            ..
        } => {
            if *applies != direction {
                return Ok(());
            }
            let from = parse_path(from).map_err(|error| error.to_string())?;
            let to = parse_path(to).map_err(|error| error.to_string())?;
            for (trail, value) in aggregate::writes(*function, &from, &to, document)? {
                target.write(&trail, value)?;
            }
            Ok(())
        }
        OneWayRule::Default {
            to,
            value,
            direction: applies,
            ..
        } => {
            if *applies != direction {
                return Ok(());
            }
            // Validation refuses a wildcard in a default's `to`, so binding with no indexes gives its one trail.
            let trail = bind(
                &parse_path(to).map_err(|error| error.to_string())?,
                &[],
                None,
            );
            if target.has(&trail) {
                return Ok(());
            }
            target.write(&trail, value.clone())
        }
    }
}

/// How a rule's gate applies: decided once for the whole rule when its references have no wildcards, otherwise per
/// element at the depth its references reach.
enum RuleGate<'g> {
    Skip,
    All,
    PerElement(&'g dyn Gate, usize),
}

fn build_gate<'g>(
    when: Option<&'g crate::when::When>,
    document: &Value,
) -> Result<RuleGate<'g>, CrossmapError> {
    match when {
        None => Ok(RuleGate::All),
        Some(when) if when.arity() == 0 => {
            if when.admits(document, None)? {
                Ok(RuleGate::All)
            } else {
                Ok(RuleGate::Skip)
            }
        }
        Some(when) => Ok(RuleGate::PerElement(when, when.arity())),
    }
}

fn apply_two_way(
    ctx: ExecCtx<'_>,
    rule: &TwoWayRule,
    plan: &RulePlan,
    direction: Direction,
    document: &Value,
    target: &mut Node,
    consumed: &mut ConsumedNode,
) -> Result<(), CrossmapError> {
    match (&plan.kind, rule) {
        (RuleKind::Union { cases: case_plans }, TwoWayRule::Union { cases, .. }) => apply_union(
            ctx, rule, plan, cases, case_plans, direction, document, target, consumed,
        ),
        (RuleKind::Recurse { def, max_depth }, TwoWayRule::Recurse { .. }) => apply_recurse(
            ctx, rule, plan, def, *max_depth, direction, document, target, consumed,
        ),
        (RuleKind::Standard, _) => {
            apply_standard(ctx, rule, plan, direction, document, target, consumed)
        }
        _ => Ok(()),
    }
}

fn apply_standard(
    ctx: ExecCtx<'_>,
    rule: &TwoWayRule,
    plan: &RulePlan,
    direction: Direction,
    document: &Value,
    target: &mut Node,
    consumed: &mut ConsumedNode,
) -> Result<(), CrossmapError> {
    let gate = build_gate(rule.when(), document)?;
    let admit = |indexes: &[usize]| -> Result<bool, CrossmapError> {
        match gate {
            RuleGate::PerElement(gate, _) => gate.admits(
                document,
                Some(&WhenElement {
                    indexes,
                    arrays: &plan.arrays,
                }),
            ),
            RuleGate::Skip | RuleGate::All => Ok(true),
        }
    };
    let element_gate = match gate {
        RuleGate::Skip => return Ok(()),
        RuleGate::All => None,
        RuleGate::PerElement(_, arity) => Some(ElementGate {
            arity,
            admit: &admit,
        }),
    };
    let element_gate = element_gate.as_ref();
    let index = plan.index;
    let Some(governing) = &plan.governing else {
        return Err(CrossmapError::syntax("a rule with no read path"));
    };
    let absent = |read: &ReadSide| {
        CrossmapError::rule(
            index,
            read.path.clone(),
            "the path is absent from the document",
        )
    };
    let unpaired = |read: &ReadSide| {
        CrossmapError::rule(
            index,
            read.path.clone(),
            format!(
                "addresses different elements from {}, so the paths cannot be paired element by element",
                governing.path
            ),
        )
    };
    let count = |steps: &[PathStep]| -> Result<Option<(Vec<EmptySite>, usize)>, CrossmapError> {
        let mut matches = 0;
        let empties = walk(document, steps, element_gate, &mut |_, _| {
            matches += 1;
            Ok(())
        })?;
        Ok(empties.map(|empties| (empties, matches)))
    };
    let Some((governing_empties, governing_count)) = count(&governing.steps)? else {
        return Err(absent(governing));
    };
    let mut empties: Vec<(&[PathStep], EmptySite)> = governing_empties
        .into_iter()
        .map(|empty| (governing.steps.as_slice(), empty))
        .collect();
    for read in &plan.other_reads {
        let Some((read_empties, read_count)) = count(&read.steps)? else {
            return Err(absent(read));
        };
        if read_count != governing_count {
            return Err(unpaired(read));
        }
        empties.extend(
            read_empties
                .into_iter()
                .map(|empty| (read.steps.as_slice(), empty)),
        );
    }
    walk(
        document,
        &governing.steps,
        element_gate,
        &mut |trail, value| {
            let indexes = wildcard_indexes(&governing.steps, trail);
            let mut values = Vec::with_capacity(1 + plan.other_reads.len());
            let mut read_trails = Vec::with_capacity(1 + plan.other_reads.len());
            values.push(value);
            read_trails.push(trail.to_vec());
            for read in &plan.other_reads {
                let bound = bind(&read.steps, &indexes, None);
                let Some(found) = read_trail(document, &bound) else {
                    return Err(unpaired(read));
                };
                values.push(found);
                read_trails.push(bound);
            }
            let results = transform(ctx, rule, plan, direction, &values)
                .map_err(|detail| CrossmapError::rule(index, plan.read_path.clone(), detail))?;
            if direction == Direction::Encode {
                for read_trail in &read_trails {
                    consumed.mark_trail(read_trail);
                }
            }
            for (steps, result) in plan.writes.iter().zip(results) {
                target
                    .write(&bind(steps, &indexes, None), result)
                    .map_err(|detail| {
                        CrossmapError::rule(index, plan.write_path.clone(), detail)
                    })?;
            }
            Ok(())
        },
    )?;
    // An existing empty source array yields no matches, so without this its counterpart would never come into being.
    for (steps, empty) in empties {
        let indexes = wildcard_indexes(steps, &empty.trail);
        for write in &plan.writes {
            target
                .ensure_array(&bind(write, &indexes, Some(empty.wildcard)))
                .map_err(|detail| CrossmapError::rule(index, plan.write_path.clone(), detail))?;
        }
    }
    Ok(())
}

fn select_union_case<'a>(
    index: usize,
    read_path: &str,
    cases: &'a [UnionCase],
    case_plans: &'a [PreparedBlock],
    direction: Direction,
    subdoc: &Value,
) -> Result<(&'a UnionCase, &'a Plan), CrossmapError> {
    let mut matched: Vec<(&UnionCase, &PreparedBlock)> = Vec::new();
    for (case, block) in cases.iter().zip(case_plans) {
        let gate = match direction {
            Direction::Encode => case.encode_when.as_ref(),
            Direction::Decode => case.decode_when.as_ref(),
        };
        let ok = match gate {
            Some(when) => when.admits(subdoc, None)?,
            None => true,
        };
        if ok {
            matched.push((case, block));
        }
    }
    if matched.len() == 1 {
        let (case, block) = matched[0];
        Ok((case, block.plan(direction)))
    } else if matched.is_empty() {
        Err(CrossmapError::rule(
            index,
            read_path.to_owned(),
            "no union case matched the value",
        ))
    } else {
        Err(CrossmapError::rule(
            index,
            read_path.to_owned(),
            format!(
                "union matched {} cases where exactly one is allowed",
                matched.len()
            ),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_union(
    ctx: ExecCtx<'_>,
    rule: &TwoWayRule,
    plan: &RulePlan,
    cases: &[UnionCase],
    case_plans: &[PreparedBlock],
    direction: Direction,
    document: &Value,
    target: &mut Node,
    consumed: &mut ConsumedNode,
) -> Result<(), CrossmapError> {
    let gate = build_gate(rule.when(), document)?;
    let admit = |indexes: &[usize]| -> Result<bool, CrossmapError> {
        match gate {
            RuleGate::PerElement(gate, _) => gate.admits(
                document,
                Some(&WhenElement {
                    indexes,
                    arrays: &plan.arrays,
                }),
            ),
            RuleGate::Skip | RuleGate::All => Ok(true),
        }
    };
    let element_gate = match gate {
        RuleGate::Skip => return Ok(()),
        RuleGate::All => None,
        RuleGate::PerElement(_, arity) => Some(ElementGate {
            arity,
            admit: &admit,
        }),
    };
    let element_gate = element_gate.as_ref();
    let index = plan.index;

    match (&plan.governing, plan.writes.first()) {
        // Whole-document in -> whole-document out: execute winning case directly on parent target and consumed trie.
        (None, None) => {
            let (case, case_plan) = select_union_case(
                index,
                &plan.read_path,
                cases,
                case_plans,
                direction,
                document,
            )?;
            run_block(
                ctx,
                &case.rules,
                &case.one_way,
                case_plan,
                document,
                target,
                consumed,
            )
        }
        // Whole-document in -> nested field/object out: execute winning case into fresh Node, write at `write`.
        (None, Some(write_steps)) => {
            let (case, case_plan) = select_union_case(
                index,
                &plan.read_path,
                cases,
                case_plans,
                direction,
                document,
            )?;
            let mut inner_target = Node::root();
            let mut inner_consumed = ConsumedNode::None;
            run_block(
                ctx,
                &case.rules,
                &case.one_way,
                case_plan,
                document,
                &mut inner_target,
                &mut inner_consumed,
            )?;
            if direction == Direction::Encode {
                consumed.merge(&inner_consumed);
            }
            let result = inner_target
                .finish()
                .map_err(|hole| CrossmapError::RuleApplication {
                    rule_index: NO_SINGLE_RULE,
                    path: format_trail(&hole),
                    detail: "no rule wrote this array element, so the array would have a gap"
                        .to_owned(),
                })?;
            target
                .write(&bind(write_steps, &[], None), result)
                .map_err(|detail| CrossmapError::rule(index, plan.write_path.clone(), detail))
        }
        // Nested path in -> whole-document or nested field/array out.
        (Some(governing), maybe_write) => {
            let mut empties_opt = Vec::new();
            let walk_res =
                walk(
                    document,
                    &governing.steps,
                    element_gate,
                    &mut |trail, value| {
                        let (case, case_plan) = select_union_case(
                            index,
                            &governing.path,
                            cases,
                            case_plans,
                            direction,
                            value,
                        )?;
                        match maybe_write {
                            None => {
                                let mut inner_consumed = ConsumedNode::None;
                                run_block(
                                    ctx,
                                    &case.rules,
                                    &case.one_way,
                                    case_plan,
                                    value,
                                    target,
                                    &mut inner_consumed,
                                )?;
                                if direction == Direction::Encode {
                                    if case.rules.iter().any(|r| {
                                        matches!(r, TwoWayRule::Residue { from: None, .. })
                                    }) {
                                        consumed.mark_trail(trail);
                                    } else {
                                        consumed.merge_at(trail, &inner_consumed);
                                    }
                                }
                            }
                            Some(write_steps) => {
                                let mut inner_consumed = ConsumedNode::None;
                                let result =
                                    run_root(ctx, &case.rules, &case.one_way, case_plan, value)?;
                                let _ = &mut inner_consumed;
                                if direction == Direction::Encode {
                                    consumed.mark_trail(trail);
                                }
                                let indexes = wildcard_indexes(&governing.steps, trail);
                                target
                                    .write(&bind(write_steps, &indexes, None), result)
                                    .map_err(|detail| {
                                        CrossmapError::rule(index, plan.write_path.clone(), detail)
                                    })?;
                            }
                        }
                        Ok(())
                    },
                )?;
            let Some(empties) = walk_res else {
                return Err(CrossmapError::rule(
                    index,
                    governing.path.clone(),
                    "the path is absent from the document",
                ));
            };
            empties_opt.extend(empties);
            if let Some(write_steps) = maybe_write {
                for empty in empties_opt {
                    let indexes = wildcard_indexes(&governing.steps, &empty.trail);
                    target
                        .ensure_array(&bind(write_steps, &indexes, Some(empty.wildcard)))
                        .map_err(|detail| {
                            CrossmapError::rule(index, plan.write_path.clone(), detail)
                        })?;
                }
            }
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_recurse(
    ctx: ExecCtx<'_>,
    rule: &TwoWayRule,
    plan: &RulePlan,
    def_name: &str,
    max_depth: usize,
    direction: Direction,
    document: &Value,
    target: &mut Node,
    consumed: &mut ConsumedNode,
) -> Result<(), CrossmapError> {
    let gate = build_gate(rule.when(), document)?;
    let admit = |indexes: &[usize]| -> Result<bool, CrossmapError> {
        match gate {
            RuleGate::PerElement(gate, _) => gate.admits(
                document,
                Some(&WhenElement {
                    indexes,
                    arrays: &plan.arrays,
                }),
            ),
            RuleGate::Skip | RuleGate::All => Ok(true),
        }
    };
    let element_gate = match gate {
        RuleGate::Skip => return Ok(()),
        RuleGate::All => None,
        RuleGate::PerElement(_, arity) => Some(ElementGate {
            arity,
            admit: &admit,
        }),
    };
    let element_gate = element_gate.as_ref();
    let index = plan.index;
    let Some(governing) = &plan.governing else {
        return Err(CrossmapError::syntax("a recurse rule with no read path"));
    };
    let Some(write_steps) = plan.writes.first() else {
        return Err(CrossmapError::syntax("a recurse rule with no write path"));
    };
    let Some(def) = ctx
        .crosswalk
        .defs()
        .iter()
        .find(|(name, _)| name == def_name)
        .map(|(_, body)| body)
    else {
        return Err(CrossmapError::rule(
            index,
            plan.read_path.clone(),
            format!("unknown recursive definition: {def_name}"),
        ));
    };
    let Some(def_block) = ctx.prepared.defs.get(def_name) else {
        return Err(CrossmapError::rule(
            index,
            plan.read_path.clone(),
            format!("unprepared recursive definition: {def_name}"),
        ));
    };
    let def_plan = def_block.plan(direction);

    let empties = walk_optional(
        document,
        &governing.steps,
        element_gate,
        &mut |trail, value| {
            if ctx.depth >= max_depth {
                return Err(CrossmapError::rule(
                    index,
                    governing.path.clone(),
                    format!("recursion depth limit ({max_depth}) exceeded for def {def_name}"),
                ));
            }
            let next_ctx = ExecCtx {
                depth: ctx.depth + 1,
                ..ctx
            };
            let result = run_root(next_ctx, &def.rules, &def.one_way, def_plan, value)?;
            if direction == Direction::Encode {
                consumed.mark_trail(trail);
            }
            let indexes = wildcard_indexes(&governing.steps, trail);
            target
                .write(&bind(write_steps, &indexes, None), result)
                .map_err(|detail| CrossmapError::rule(index, plan.write_path.clone(), detail))?;
            Ok(())
        },
    )?;
    for empty in empties {
        let indexes = wildcard_indexes(&governing.steps, &empty.trail);
        target
            .ensure_array(&bind(write_steps, &indexes, Some(empty.wildcard)))
            .map_err(|detail| CrossmapError::rule(index, plan.write_path.clone(), detail))?;
    }
    Ok(())
}

fn apply_residue(
    rule: &TwoWayRule,
    plan: &RulePlan,
    direction: Direction,
    document: &Value,
    target: &mut Node,
    consumed: &ConsumedNode,
) -> Result<(), CrossmapError> {
    let TwoWayRule::Residue {
        from,
        to,
        exclude,
        when,
    } = rule
    else {
        return Ok(());
    };
    let gate = build_gate(when.as_ref(), document)?;
    let admit = |indexes: &[usize]| -> Result<bool, CrossmapError> {
        match gate {
            RuleGate::PerElement(gate, _) => gate.admits(
                document,
                Some(&WhenElement {
                    indexes,
                    arrays: &plan.arrays,
                }),
            ),
            RuleGate::Skip | RuleGate::All => Ok(true),
        }
    };
    let element_gate = match gate {
        RuleGate::Skip => return Ok(()),
        RuleGate::All => None,
        RuleGate::PerElement(_, arity) => Some(ElementGate {
            arity,
            admit: &admit,
        }),
    };
    let element_gate = element_gate.as_ref();
    let index = plan.index;

    if direction == Direction::Encode {
        let write_steps = plan
            .writes
            .first()
            .ok_or_else(|| CrossmapError::syntax("residue rule lacks to path"))?;
        match from {
            None => {
                let residual = extract_residue(document, Some(consumed), exclude, true)
                    .map_err(|detail| CrossmapError::rule(index, "(root)".to_owned(), detail))?;
                if let Some(value) = residual {
                    target
                        .write(&bind(write_steps, &[], None), value)
                        .map_err(|detail| CrossmapError::rule(index, to.clone(), detail))?;
                }
                Ok(())
            }
            Some(from_path) => {
                let read_steps = &plan
                    .governing
                    .as_ref()
                    .ok_or_else(|| CrossmapError::syntax("residue missing read side"))?
                    .steps;
                let walk_res = walk(document, read_steps, element_gate, &mut |trail, value| {
                    let node = consumed.at_trail(trail);
                    let residual = extract_residue(value, node, exclude, true)
                        .map_err(|detail| CrossmapError::rule(index, from_path.clone(), detail))?;
                    if let Some(residual) = residual {
                        let indexes = wildcard_indexes(read_steps, trail);
                        target
                            .write(&bind(write_steps, &indexes, None), residual)
                            .map_err(|detail| CrossmapError::rule(index, to.clone(), detail))?;
                    }
                    Ok(())
                })?;
                let Some(empties) = walk_res else {
                    return Err(CrossmapError::rule(
                        index,
                        from_path.clone(),
                        "the path is absent from the document",
                    ));
                };
                for empty in empties {
                    let indexes = wildcard_indexes(read_steps, &empty.trail);
                    target
                        .ensure_array(&bind(write_steps, &indexes, Some(empty.wildcard)))
                        .map_err(|detail| CrossmapError::rule(index, to.clone(), detail))?;
                }
                Ok(())
            }
        }
    } else {
        let to_steps = &plan
            .governing
            .as_ref()
            .ok_or_else(|| CrossmapError::syntax("residue decode missing read side"))?
            .steps;
        let from_steps = plan.writes.first().map(Vec::as_slice).unwrap_or(&[]);
        let empties = walk_optional(document, to_steps, element_gate, &mut |trail, value| {
            let Value::Object(pairs) = value else {
                return Err(CrossmapError::rule(
                    index,
                    to.clone(),
                    format!(
                        "residue decode applies to objects, found: {}",
                        crate::js::stringify(value)
                    ),
                ));
            };
            let indexes = wildcard_indexes(to_steps, trail);
            let mut base_trail = if from.is_none() {
                Vec::new()
            } else {
                bind(from_steps, &indexes, None)
            };
            for (key, member) in crate::js::ordered_pairs(pairs) {
                if key == PROTO || exclude.contains(key) {
                    return Err(CrossmapError::rule(
                        index,
                        to.clone(),
                        format!("residue contains forbidden key \"{key}\""),
                    ));
                }
                base_trail.push(TrailStep::Key(key.clone()));
                restore_residue(member, &mut base_trail, target)
                    .map_err(|detail| CrossmapError::rule(index, to.clone(), detail))?;
                base_trail.pop();
            }
            Ok(())
        })?;
        if !from_steps.is_empty() {
            for empty in empties {
                let indexes = wildcard_indexes(to_steps, &empty.trail);
                target
                    .ensure_array(&bind(from_steps, &indexes, Some(empty.wildcard)))
                    .map_err(|detail| {
                        CrossmapError::rule(index, plan.write_path.clone(), detail)
                    })?;
            }
        }
        Ok(())
    }
}

fn extract_residue(
    value: &Value,
    consumed: Option<&ConsumedNode>,
    exclude: &[String],
    require_object_at_root: bool,
) -> Result<Option<Value>, String> {
    if matches!(consumed, Some(ConsumedNode::All)) {
        return Ok(None);
    }
    match value {
        Value::Object(pairs) => {
            let child_map = match consumed {
                Some(ConsumedNode::Object(map)) => Some(map),
                _ => None,
            };
            let mut out = Vec::new();
            for (key, member) in crate::js::ordered_pairs(pairs) {
                if key == PROTO || exclude.contains(key) {
                    continue;
                }
                let child_consumed = child_map.and_then(|map| map.get(key.as_str()));
                if let Some(remaining) = extract_residue(member, child_consumed, &[], false)? {
                    out.push((key.clone(), remaining));
                }
            }
            if out.is_empty() {
                if !require_object_at_root
                    && consumed.is_none()
                    && exclude.is_empty()
                    && pairs.iter().all(|(k, _)| k == PROTO)
                {
                    Ok(Some(Value::Object(Vec::new())))
                } else {
                    Ok(None)
                }
            } else {
                Ok(Some(Value::Object(out)))
            }
        }
        Value::Array(items) if !require_object_at_root => {
            let Some(ConsumedNode::Array(idx_map)) = consumed else {
                return Ok(Some(value.clone()));
            };
            if idx_map.is_empty() {
                return Ok(Some(value.clone()));
            }
            let mut any_kept = false;
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                match extract_residue(item, idx_map.get(&i), &[], false)? {
                    Some(rem) => {
                        any_kept = true;
                        out.push(rem);
                    }
                    None => {
                        let placeholder = match item {
                            Value::Object(_) => Value::Object(Vec::new()),
                            _ => Value::Null,
                        };
                        out.push(placeholder);
                    }
                }
            }
            if any_kept {
                Ok(Some(Value::Array(out)))
            } else {
                Ok(None)
            }
        }
        other => {
            if require_object_at_root {
                Err(format!(
                    "residue applies to objects, found: {}",
                    crate::js::stringify(other)
                ))
            } else {
                Ok(Some(other.clone()))
            }
        }
    }
}

fn restore_residue(
    value: &Value,
    trail: &mut Vec<TrailStep>,
    target: &mut Node,
) -> Result<(), String> {
    match value {
        Value::Object(pairs) => {
            if pairs.is_empty() {
                if !trail.is_empty() && !target.has(trail) {
                    target.write(trail, Value::Object(Vec::new()))?;
                }
                return Ok(());
            }
            for (key, member) in crate::js::ordered_pairs(pairs) {
                if key == PROTO {
                    return Err("residue contains forbidden __proto__ key".to_owned());
                }
                trail.push(TrailStep::Key(key.clone()));
                restore_residue(member, trail, target)?;
                trail.pop();
            }
            Ok(())
        }
        Value::Array(items) => {
            if !target.has(trail) {
                return target.write(trail, Value::Array(items.clone()));
            }
            for (i, item) in items.iter().enumerate() {
                trail.push(TrailStep::Index(i));
                if matches!(item, Value::Null) && target.has(trail) {
                    trail.pop();
                    continue;
                }
                restore_residue(item, trail, target)?;
                trail.pop();
            }
            Ok(())
        }
        other => target.write(trail, other.clone()),
    }
}

/// A rule's operation in one direction over one element's values: one value per read path in, one per write path out.
fn transform(
    ctx: ExecCtx<'_>,
    rule: &TwoWayRule,
    plan: &RulePlan,
    direction: Direction,
    values: &[&Value],
) -> Result<Vec<Value>, String> {
    let encode = direction == Direction::Encode;
    let first = values
        .first()
        .copied()
        .ok_or_else(|| "a rule read no values".to_owned())?;
    Ok(match rule {
        TwoWayRule::Move(_) => vec![first.clone()],
        TwoWayRule::Scale { factor, .. } => vec![ops::scale(*factor, encode, first)?],
        TwoWayRule::Enum { map, map_back, .. } => vec![if encode {
            ops::enumerate(map, "map", first)?
        } else {
            ops::enumerate(map_back, "mapBack", first)?
        }],
        TwoWayRule::Format { kind, .. } => vec![if encode {
            format::encode(*kind, first)?
        } else {
            format::decode(*kind, first)?
        }],
        TwoWayRule::Split { separator, .. } => vec![if encode {
            ops::split_encode(separator, first)?
        } else {
            ops::split_decode(separator, first)?
        }],
        TwoWayRule::Template { from, .. } => {
            if encode {
                let fields: Vec<(&str, &Value)> = from
                    .iter()
                    .zip(values)
                    .map(|((name, _), value)| (name.as_str(), *value))
                    .collect();
                vec![Value::String(template::render(&plan.pieces, &fields)?)]
            } else {
                let Value::String(text) = first else {
                    return Err(format!(
                        "template decode applies to strings, found: {}",
                        crate::js::stringify(first)
                    ));
                };
                let parts = template::split(&plan.pieces, text)?;
                from.iter()
                    .map(|(name, _)| {
                        parts
                            .iter()
                            .find(|(part, _)| part == name)
                            .map(|(_, text)| Value::String((*text).to_owned()))
                            .ok_or_else(|| format!("the template has no placeholder {name}"))
                    })
                    .collect::<Result<_, _>>()?
            }
        }
        TwoWayRule::Copy { to, .. } => {
            if encode {
                to.iter().map(|_| first.clone()).collect()
            } else {
                vec![ops::copy_decode(values)?]
            }
        }
        TwoWayRule::Codec { codec, params, .. } => {
            let Some(implementation) = ctx.codecs.get(codec) else {
                return Err(format!("unknown codec: {codec}"));
            };
            vec![if encode {
                implementation.encode(first, params.as_ref())?
            } else {
                implementation.decode(first, params.as_ref())?
            }]
        }
        TwoWayRule::Residue { .. } | TwoWayRule::Union { .. } | TwoWayRule::Recurse { .. } => {
            return Err("structural rule reached scalar transform".to_owned());
        }
    })
}
