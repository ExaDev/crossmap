//! Integration tests for N04 crosswalk extensions and trilean 3.9.0 `when` gates.

use crossmap::{
    CodecRegistry, CrossmapError, Value, ValueCodec, assert_round_trip,
    assert_round_trip_with_codecs, decode, decode_with_codecs, encode, encode_with_codecs,
    parse_crosswalk, validate_crosswalk, validate_crosswalk_with_codecs,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn parse_json(text: &str) -> Result<Value, Box<dyn std::error::Error>> {
    Ok(serde_json::from_str(text)?)
}

fn parse_cw(text: &str) -> Result<crossmap::Crosswalk, Box<dyn std::error::Error>> {
    let value = parse_json(text)?;
    Ok(parse_crosswalk(&value)?)
}

struct PrefixCodec;

impl ValueCodec for PrefixCodec {
    fn name(&self) -> &'static str {
        "prefix"
    }

    fn encode(&self, value: &Value, params: Option<&Value>) -> Result<Value, String> {
        let prefix = params
            .and_then(|p| p.get("prefix"))
            .and_then(Value::as_str)
            .unwrap_or("p:");
        let Some(text) = value.as_str() else {
            return Err("prefix codec expects a string".to_owned());
        };
        Ok(Value::String(format!("{prefix}{text}")))
    }

    fn decode(&self, value: &Value, params: Option<&Value>) -> Result<Value, String> {
        let prefix = params
            .and_then(|p| p.get("prefix"))
            .and_then(Value::as_str)
            .unwrap_or("p:");
        let Some(text) = value.as_str() else {
            return Err("prefix codec expects a string".to_owned());
        };
        text.strip_prefix(prefix)
            .map(|rest| Value::String(rest.to_owned()))
            .ok_or_else(|| format!("missing prefix {prefix}"))
    }
}

#[test]
fn residue_root_and_nested_round_trip_losslessly() -> TestResult {
    let cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "keep": ["mode"],
            "rules": [
                { "op": "move", "from": "meta.id", "to": "id" },
                { "op": "move", "from": "flag", "to": "enabled", "when": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "mode" }, "right": { "kind": "textLiteral", "value": "strict" } } },
                { "op": "residue", "to": "extra", "exclude": ["transient"] }
            ]
        }"#,
    )?;

    let strict_doc = parse_json(
        r#"{
            "meta": { "id": "s1", "origin": "cli", "emptyObj": {} },
            "mode": "strict",
            "flag": true,
            "transient": "drop-me",
            "notes": ["a", "b"]
        }"#,
    )?;
    let encoded_strict = encode(&cw, &strict_doc)?;
    assert_eq!(
        encoded_strict,
        parse_json(
            r#"{
                "id": "s1",
                "enabled": true,
                "mode": "strict",
                "extra": {
                    "meta": { "origin": "cli", "emptyObj": {} },
                    "notes": ["a", "b"]
                }
            }"#,
        )?
    );
    let decoded_strict = decode(&cw, &encoded_strict)?;
    assert_eq!(
        decoded_strict,
        parse_json(
            r#"{
                "meta": { "id": "s1", "origin": "cli", "emptyObj": {} },
                "flag": true,
                "mode": "strict",
                "notes": ["a", "b"]
            }"#,
        )?
    );

    // When `mode != "strict"`, `flag` is not mapped by the conditional `move`, so `residue` keeps it lossless!
    let lax_doc = parse_json(r#"{ "meta": { "id": "s2" }, "mode": "lax", "flag": false }"#)?;
    assert_round_trip(&cw, &[lax_doc])?;

    // Empty residue omits `extra` and still round-trips back to the original shape.
    let minimal_doc =
        parse_json(r#"{ "meta": { "id": "s3" }, "mode": "lax", "transient": "only-excluded" }"#)?;
    let encoded_minimal = encode(&cw, &minimal_doc)?;
    assert_eq!(
        encoded_minimal,
        parse_json(r#"{ "id": "s3", "mode": "lax" }"#)?
    );
    assert_eq!(
        decode(&cw, &encoded_minimal)?,
        parse_json(r#"{ "meta": { "id": "s3" }, "mode": "lax" }"#)?
    );
    Ok(())
}

#[test]
fn residue_array_elements_and_errors_behave_cleanly() -> TestResult {
    let cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "rules": [
                { "op": "move", "from": "items[].name", "to": "entries[].label" },
                { "op": "residue", "from": "items[]", "to": "entries[].extra", "exclude": ["secret"] }
            ]
        }"#,
    )?;
    let samples = [
        parse_json(
            r#"{
                "items": [
                    { "name": "alpha" },
                    { "name": "beta", "qty": 2, "secret": "x" },
                    { "name": "gamma", "nested": { "k": 1 } }
                ]
            }"#,
        )?,
        parse_json(r#"{ "items": [] }"#)?,
    ];
    let encoded = encode(&cw, &samples[0])?;
    assert_eq!(
        encoded,
        parse_json(
            r#"{
                "entries": [
                    { "label": "alpha" },
                    { "label": "beta", "extra": { "qty": 2 } },
                    { "label": "gamma", "extra": { "nested": { "k": 1 } } }
                ]
            }"#,
        )?
    );
    assert_eq!(
        decode(&cw, &encoded)?,
        parse_json(
            r#"{
                "items": [
                    { "name": "alpha" },
                    { "name": "beta", "qty": 2 },
                    { "name": "gamma", "nested": { "k": 1 } }
                ]
            }"#,
        )?
    );
    assert_round_trip(&cw, &[samples[1].clone()])?;

    // Excluded key inside decoded residue must be refused.
    let tampered_excluded =
        parse_json(r#"{ "entries": [{ "label": "a", "extra": { "secret": "bad" } }] }"#)?;
    assert!(matches!(
        decode(&cw, &tampered_excluded),
        Err(CrossmapError::RuleApplication { .. })
    ));

    // Collision between residue and a sibling mapped field must be refused.
    let tampered_collision =
        parse_json(r#"{ "entries": [{ "label": "a", "extra": { "name": "dup" } }] }"#)?;
    assert!(matches!(
        decode(&cw, &tampered_collision),
        Err(CrossmapError::RuleApplication { .. })
    ));
    Ok(())
}

#[test]
fn union_root_and_array_cases_round_trip_and_enforce_exact_one_match() -> TestResult {
    let root_union = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "rules": [
                { "op": "move", "from": "id", "to": "entryId" },
                {
                    "op": "union",
                    "cases": [
                        {
                            "encodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "kind" }, "right": { "kind": "textLiteral", "value": "text" } },
                            "decodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "type" }, "right": { "kind": "textLiteral", "value": "message" } },
                            "rules": [
                                { "op": "enum", "from": "kind", "to": "type", "map": { "text": "message" }, "mapBack": { "message": "text" } },
                                { "op": "move", "from": "body", "to": "content" }
                            ]
                        },
                        {
                            "encodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "kind" }, "right": { "kind": "textLiteral", "value": "tool" } },
                            "decodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "type" }, "right": { "kind": "textLiteral", "value": "call" } },
                            "rules": [
                                { "op": "enum", "from": "kind", "to": "type", "map": { "tool": "call" }, "mapBack": { "call": "tool" } },
                                { "op": "move", "from": "toolName", "to": "name" }
                            ]
                        }
                    ]
                },
                { "op": "residue", "to": "unmapped" }
            ]
        }"#,
    )?;
    assert_round_trip(
        &root_union,
        &[
            parse_json(r#"{ "id": "e1", "kind": "text", "body": "hi", "extraTag": 9 }"#)?,
            parse_json(r#"{ "id": "e2", "kind": "tool", "toolName": "rg" }"#)?,
        ],
    )?;

    // Array union.
    let array_union = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "rules": [
                {
                    "op": "union",
                    "from": "events[]",
                    "to": "records[]",
                    "cases": [
                        {
                            "encodeWhen": { "kind": "compare", "op": "eq", "left": { "kind": "reference", "key": "k" }, "right": { "kind": "numberLiteral", "value": 1 } },
                            "decodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "tag" }, "right": { "kind": "textLiteral", "value": "one" } },
                            "rules": [
                                { "op": "move", "from": "val", "to": "text" }
                            ],
                            "oneWay": [
                                { "op": "default", "to": "tag", "value": "one", "direction": "encode" },
                                { "op": "default", "to": "k", "value": 1, "direction": "decode" }
                            ]
                        },
                        {
                            "encodeWhen": { "kind": "compare", "op": "eq", "left": { "kind": "reference", "key": "k" }, "right": { "kind": "numberLiteral", "value": 2 } },
                            "decodeWhen": { "kind": "textCompare", "op": "equals", "left": { "kind": "reference", "key": "tag" }, "right": { "kind": "textLiteral", "value": "two" } },
                            "rules": [
                                { "op": "scale", "from": "n", "to": "scaled", "factor": 10 }
                            ],
                            "oneWay": [
                                { "op": "default", "to": "tag", "value": "two", "direction": "encode" },
                                { "op": "default", "to": "k", "value": 2, "direction": "decode" }
                            ]
                        }
                    ]
                }
            ]
        }"#,
    )?;
    assert_round_trip(
        &array_union,
        &[
            parse_json(r#"{ "events": [{ "k": 1, "val": "ok" }, { "k": 2, "n": 3 }] }"#)?,
            parse_json(r#"{ "events": [] }"#)?,
        ],
    )?;

    // Zero matching cases fail cleanly.
    let no_match = parse_json(r#"{ "id": "e3", "kind": "unknown", "body": "?" }"#)?;
    assert!(matches!(
        encode(&root_union, &no_match),
        Err(CrossmapError::RuleApplication { .. })
    ));

    // Overlapping predicates matching two cases fail cleanly.
    let ambiguous = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "rules": [
                {
                    "op": "union",
                    "cases": [
                        { "rules": [{ "op": "move", "from": "a", "to": "x" }] },
                        { "rules": [{ "op": "move", "from": "a", "to": "x" }] }
                    ]
                }
            ]
        }"#,
    )?;
    assert!(matches!(
        encode(&ambiguous, &parse_json(r#"{ "a": 1 }"#)?),
        Err(CrossmapError::RuleApplication { .. })
    ));
    Ok(())
}

#[test]
fn recurse_handles_trees_mutual_recursion_and_depth_limit() -> TestResult {
    let tree_cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "defs": {
                "Node": {
                    "rules": [
                        { "op": "move", "from": "label", "to": "title" },
                        {
                            "op": "recurse",
                            "from": "children[]",
                            "to": "subtrees[]",
                            "def": "Node"
                        }
                    ]
                }
            },
            "rules": [
                { "op": "recurse", "from": "root", "to": "tree", "def": "Node" }
            ]
        }"#,
    )?;
    let tree_doc = parse_json(
        r#"{
            "root": {
                "label": "n0",
                "children": [
                    { "label": "leaf-omitted-children" },
                    {
                        "label": "n1",
                        "children": [
                            { "label": "empty-array", "children": [] },
                            { "label": "deep-leaf", "children": [{ "label": "bottom" }] }
                        ]
                    }
                ]
            }
        }"#,
    )?;
    assert_round_trip(&tree_cw, &[tree_doc])?;

    // Explicit small maxDepth overflow triggers clean error.
    let shallow_cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "defs": {
                "Node": {
                    "rules": [
                        { "op": "move", "from": "v", "to": "val" },
                        {
                            "op": "recurse",
                            "from": "next",
                            "to": "next",
                            "def": "Node",
                            "maxDepth": 1
                        }
                    ]
                }
            },
            "rules": [
                { "op": "recurse", "from": "head", "to": "head", "def": "Node", "maxDepth": 1 }
            ]
        }"#,
    )?;
    let too_deep = parse_json(r#"{ "head": { "v": 1, "next": { "v": 2 } } }"#)?;
    assert!(matches!(
        encode(&shallow_cw, &too_deep),
        Err(CrossmapError::RuleApplication { detail, .. }) if detail.contains("recursion depth limit (1) exceeded")
    ));

    // Mutual recursion A -> B -> A.
    let mutual_cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "defs": {
                "Even": {
                    "rules": [
                        { "op": "move", "from": "v", "to": "e" },
                        { "op": "recurse", "from": "next", "to": "n", "def": "Odd" }
                    ]
                },
                "Odd": {
                    "rules": [
                        { "op": "move", "from": "v", "to": "o" },
                        { "op": "recurse", "from": "next", "to": "n", "def": "Even" }
                    ]
                }
            },
            "rules": [
                { "op": "recurse", "from": "start", "to": "start", "def": "Even" }
            ]
        }"#,
    )?;
    let mutual_doc =
        parse_json(r#"{ "start": { "v": 0, "next": { "v": 1, "next": { "v": 2 } } } }"#)?;
    assert_round_trip(&mutual_cw, &[mutual_doc])?;

    // Unknown def fails validation.
    let bad_def = parse_cw(
        r#"{
            "source": "n",
            "target": "s",
            "rules": [{ "op": "recurse", "from": "a", "to": "b", "def": "Missing" }]
        }"#,
    )?;
    assert!(!validate_crosswalk(&bad_def).is_empty());
    Ok(())
}

#[test]
fn codec_registry_and_trilean_390_when_predicates_work() -> TestResult {
    let cw = parse_cw(
        r#"{
            "source": "native",
            "target": "shared",
            "keep": ["path", "langs"],
            "rules": [
                {
                    "op": "codec",
                    "from": "raw",
                    "to": "tagged",
                    "codec": "prefix",
                    "params": { "prefix": "v1:" },
                    "when": {
                        "kind": "allOf",
                        "operands": [
                            {
                                "kind": "textCompare",
                                "op": "pathMatches",
                                "left": { "kind": "reference", "key": "path" },
                                "right": { "kind": "textLiteral", "value": "src/**" }
                            },
                            {
                                "kind": "anyMatch",
                                "operand": { "kind": "reference", "key": "langs" },
                                "item": {
                                    "kind": "textCompare",
                                    "op": "equals",
                                    "left": { "kind": "item" },
                                    "right": { "kind": "textLiteral", "value": "rust" }
                                }
                            }
                        ]
                    }
                },
                { "op": "residue", "to": "rest" }
            ]
        }"#,
    )?;

    assert!(validate_crosswalk(&cw).is_empty());
    assert!(!validate_crosswalk_with_codecs(&cw, &CodecRegistry::new()).is_empty());

    let registry = CodecRegistry::new().with_codec(PrefixCodec);
    assert!(validate_crosswalk_with_codecs(&cw, &registry).is_empty());

    let matched = parse_json(
        r#"{ "raw": "hello", "path": "src/main.rs", "langs": ["ts", "rust"], "extra": 7 }"#,
    )?;
    let encoded = encode_with_codecs(&cw, &matched, &registry)?;
    assert_eq!(
        encoded,
        parse_json(
            r#"{
                "tagged": "v1:hello",
                "path": "src/main.rs",
                "langs": ["ts", "rust"],
                "rest": { "extra": 7 }
            }"#,
        )?
    );
    assert_eq!(decode_with_codecs(&cw, &encoded, &registry)?, matched);
    assert_round_trip_with_codecs(&cw, std::slice::from_ref(&matched), &registry)?;

    // Calling without the codec registered rejects cleanly.
    assert!(matches!(
        encode(&cw, &matched),
        Err(CrossmapError::RuleApplication { detail, .. }) if detail.contains("unknown codec: prefix")
    ));
    Ok(())
}
