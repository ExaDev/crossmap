//! Generated npm wrapper JavaScript and TypeScript declarations emitted into `packages/crossmap/dist`.

/// The package's static JavaScript entry points and TypeScript declarations.
pub(crate) const STATIC_FILES: [(&str, &str); 8] = [
    (
        "index.js",
        r##"// The package's entry point: starts the module through `#init` (which differs only in how each runtime loads the `.wasm`), hands the binding the error classes it throws, and exports the API and the classes.

import "#init";
import { registerErrorClasses } from "./crossmap.js";
import { CrosswalkStructureError, CrosswalkSyntaxError, RoundTripMismatchError, RuleApplicationError } from "./errors.js";

registerErrorClasses(CrosswalkSyntaxError, CrosswalkStructureError, RuleApplicationError, RoundTripMismatchError);

export { assertRoundTrip, compileCrosswalk, decode, encode, parseCrosswalk, ruleSides, validateCrosswalk } from "./api.js";
export { CrossmapError, CrosswalkStructureError, CrosswalkSyntaxError, RoundTripMismatchError, RuleApplicationError } from "./errors.js";
"##,
    ),
    (
        "index.d.ts",
        r#"export { assertRoundTrip, compileCrosswalk, decode, encode, parseCrosswalk, ruleSides, validateCrosswalk } from "./api.js";
export type { AggregateFunction, AggregateRule, CodecRule, CompiledCrosswalk, CopyRule, Crosswalk, CrosswalkDef, DefaultRule, DropRule, EnumRule, FormatKind, FormatRule, JsonValue, MoveRule, OneWayRule, RecurseRule, ResidueRule, RuleSides, ScaleRule, SplitRule, TemplateRule, TwoWayRule, UnionCase, UnionRule, When } from "./api.js";
export { CrossmapError, CrosswalkStructureError, CrosswalkSyntaxError, RoundTripMismatchError, RuleApplicationError } from "./errors.js";
export type { CrosswalkIssue, SyntaxIssue } from "./errors.js";
"#,
    ),
    (
        "api.js",
        r#"// The package's API over the wasm binding. A crosswalk is the plain object `parseCrosswalk` returns (or any value that parses as one); the binding parses it into a `Codec` the first time a crosswalk object is compiled, and the codec is kept for that object, so a crosswalk changed after it has been used keeps the behaviour it was first compiled with. Documents cross as JSON values, which the binding reads directly; see the README's "JSON values at the boundary".

import { Codec, ruleSides as bindingRuleSides } from "./crossmap.js";

/** The compiled form of each crosswalk object compiled so far, and the codec behind it. Weak, so a crosswalk that is collected takes its codec with it, and the codec's memory in the module is freed by its finaliser. */
const compiled = new WeakMap();
const codecs = new WeakMap();

export function parseCrosswalk(doc) {
  const codec = new Codec(doc);
  try {
    return codec.parsed();
  } finally {
    codec.free();
  }
}

export function validateCrosswalk(crosswalk) {
  const codec = new Codec(crosswalk);
  try {
    return codec.validate();
  } finally {
    codec.free();
  }
}

export function compileCrosswalk(crosswalk) {
  const cached = compiled.get(crosswalk);
  if (cached !== undefined) {
    return cached;
  }
  const codec = new Codec(crosswalk);
  try {
    codec.compile();
  } catch (error) {
    codec.free();
    throw error;
  }
  const result = {
    crosswalk,
    encode: (doc) => codec.encode(doc),
    decode: (doc) => codec.decode(doc),
  };
  compiled.set(crosswalk, result);
  codecs.set(crosswalk, codec);

  return result;
}

export function encode(crosswalk, doc) {
  return compileCrosswalk(crosswalk).encode(doc);
}

export function decode(crosswalk, doc) {
  return compileCrosswalk(crosswalk).decode(doc);
}

export function assertRoundTrip(crosswalk, samples) {
  compileCrosswalk(crosswalk);
  codecs.get(crosswalk).assertRoundTrip(samples);
}

export function ruleSides(rule) {
  return bindingRuleSides(rule);
}
"#,
    ),
    (
        "api.d.ts",
        r#"/** A JSON value: what `JSON.parse` returns. */
export type JsonValue = null | boolean | number | string | readonly JsonValue[] | { readonly [key: string]: JsonValue };

/** A trilean predicate tree, the shape of every rule's optional `when`: evaluated against the governing document (the source while encoding, the target while decoding). Its grammar is trilean's predicate schema, which `parseCrosswalk` checks. */
export type When = { readonly kind: string; readonly [field: string]: JsonValue };

export interface MoveRule {
  readonly op: "move";
  readonly from: string;
  readonly to: string;
  readonly when?: When | undefined;
}

export interface ScaleRule {
  readonly op: "scale";
  readonly from: string;
  readonly to: string;
  /** Finite and non-zero: decode divides by it. */
  readonly factor: number;
  readonly when?: When | undefined;
}

/** `mapBack` must be the exact inverse of an injective `map`, checked when the crosswalk is parsed. */
export interface EnumRule {
  readonly op: "enum";
  readonly from: string;
  readonly to: string;
  readonly map: Readonly<Record<string, string>>;
  readonly mapBack: Readonly<Record<string, string>>;
  readonly when?: When | undefined;
}

/** The textual forms `format` converts, each a bijection between its canonical text and a machine value. */
export type FormatKind = "isoDateTime" | "isoDate" | "numberText" | "booleanText" | "jsonText";

export interface FormatRule {
  readonly op: "format";
  readonly from: string;
  readonly to: string;
  readonly kind: FormatKind;
  readonly when?: When | undefined;
}

export interface SplitRule {
  readonly op: "split";
  readonly from: string;
  readonly to: string;
  /** Non-empty. */
  readonly separator: string;
  readonly when?: When | undefined;
}

/** Several fields rendered into one text through a template, and split back out of it. `from` maps each placeholder name to the path of its field. */
export interface TemplateRule {
  readonly op: "template";
  readonly from: Readonly<Record<string, string>>;
  readonly to: string;
  readonly template: string;
  readonly when?: When | undefined;
}

/** One value written to several places, at least two. */
export interface CopyRule {
  readonly op: "copy";
  readonly from: string;
  readonly to: readonly string[];
  readonly when?: When | undefined;
}

/** Captures unmapped object keys under `from` (or the document root) into `to` while encoding and restores them while decoding. */
export interface ResidueRule {
  readonly op: "residue";
  readonly from?: string | undefined;
  readonly to: string;
  readonly exclude?: readonly string[] | undefined;
  readonly when?: When | undefined;
}

/** One mutually exclusive arm of a {@link UnionRule}. */
export interface UnionCase {
  readonly encodeWhen?: When | undefined;
  readonly decodeWhen?: When | undefined;
  readonly rules: readonly TwoWayRule[];
  readonly oneWay?: readonly OneWayRule[] | undefined;
}

/** Dispatches to the unique matching arm among `cases` using directional predicates. */
export interface UnionRule {
  readonly op: "union";
  readonly from?: string | undefined;
  readonly to?: string | undefined;
  readonly cases: readonly UnionCase[];
  readonly when?: When | undefined;
}

/** Invokes a named rule block from top-level `defs` recursively up to `maxDepth`. */
export interface RecurseRule {
  readonly op: "recurse";
  readonly from: string;
  readonly to: string;
  readonly def: string;
  readonly maxDepth?: number | undefined;
  readonly when?: When | undefined;
}

/** Applies a named host codec configured via `CodecRegistry`. */
export interface CodecRule {
  readonly op: "codec";
  readonly from: string;
  readonly to: string;
  readonly codec: string;
  readonly params?: Readonly<Record<string, JsonValue>> | undefined;
  readonly when?: When | undefined;
}

/** A two-way rule: closed under inversion, so encode and decode both derive from it. */
export type TwoWayRule =
  | MoveRule
  | ScaleRule
  | EnumRule
  | FormatRule
  | SplitRule
  | TemplateRule
  | CopyRule
  | ResidueRule
  | UnionRule
  | RecurseRule
  | CodecRule;

export interface DropRule {
  readonly op: "drop";
  readonly from: string;
  readonly direction: "encode";
  readonly when?: When | undefined;
}

export interface DefaultRule {
  readonly op: "default";
  readonly to: string;
  readonly value: JsonValue;
  readonly direction: "encode" | "decode";
  readonly when?: When | undefined;
}

export type AggregateFunction = "count" | "sum" | "min" | "max";

/** A value derived from the elements a wildcard path reaches, written in one direction. `to` has fewer wildcards than `from`. */
export interface AggregateRule {
  readonly op: "aggregate";
  readonly fn: AggregateFunction;
  readonly from: string;
  readonly to: string;
  readonly direction: "encode" | "decode";
  readonly when?: When | undefined;
}

/** A one-way rule: explicitly lossy, applying in one direction only. */
export type OneWayRule = DropRule | DefaultRule | AggregateRule;

/** A named reusable rule block referenced by {@link RecurseRule}. */
export interface CrosswalkDef {
  readonly rules: readonly TwoWayRule[];
  readonly oneWay?: readonly OneWayRule[] | undefined;
}

/** A parsed crosswalk: defaults filled in, kept paths as the moves they stand for, every single-path rule's `to` present. */
export interface Crosswalk {
  /** The address of the JSON Schema the document declares itself written against. It has no part in encoding, decoding or validation. */
  readonly $schema?: string | undefined;
  readonly source: string;
  readonly target: string;
  readonly defs?: Readonly<Record<string, CrosswalkDef>> | undefined;
  readonly rules: readonly TwoWayRule[];
  readonly oneWay: readonly OneWayRule[];
}

/** A crosswalk validated and prepared once, for encoding and decoding any number of documents. */
export interface CompiledCrosswalk {
  /** The crosswalk this was compiled from. */
  readonly crosswalk: Crosswalk;
  /**
   * Encodes a native document into the shared shape, as {@link encode} does.
   * @throws RuleApplicationError as {@link encode} does.
   */
  readonly encode: (doc: unknown) => JsonValue;
  /**
   * Decodes a shared document back into the native shape, as {@link decode} does.
   * @throws RuleApplicationError as {@link decode} does.
   */
  readonly decode: (doc: unknown) => JsonValue;
}

/** The paths a two-way rule reads and writes, in the order its operation takes and produces values: encode reads `from` and writes `to`, decode the reverse. */
export interface RuleSides {
  readonly from: readonly string[];
  readonly to: readonly string[];
}

/**
 * Parses a value as a crosswalk document.
 * @param doc - The candidate crosswalk document, a JSON value.
 * @returns The validated crosswalk, with omitted lists defaulted to empty, kept paths turned into moves and every `to` filled in.
 * @throws CrosswalkSyntaxError carrying every issue found, not just the first; TypeError when `doc` is not a JSON value.
 */
export declare function parseCrosswalk(doc: unknown): Crosswalk;

/**
 * The structural issues of a crosswalk: the properties of the rule list as a whole that parsing cannot check.
 * @param crosswalk - The parsed crosswalk.
 * @returns Every issue, empty when the crosswalk can execute.
 */
export declare function validateCrosswalk(crosswalk: Crosswalk): readonly import("./errors.js").CrosswalkIssue[];

/**
 * Validates and prepares a crosswalk once, for encoding and decoding any number of documents. The result is kept for the crosswalk object, so compiling the same object again (as {@link encode} and {@link decode} do on every call) returns it at no cost; a crosswalk is read when it is first compiled, so an object changed afterwards keeps the behaviour it was first compiled with.
 * @param crosswalk - The parsed crosswalk.
 * @returns The compiled crosswalk.
 * @throws CrosswalkStructureError when the crosswalk fails structural validation.
 */
export declare function compileCrosswalk(crosswalk: Crosswalk): CompiledCrosswalk;

/**
 * Encodes a native document into the shared shape. A rule's `when` is evaluated against `doc`.
 * @param crosswalk - The parsed crosswalk.
 * @param doc - The native document, a JSON value.
 * @returns The shared document.
 * @throws CrosswalkStructureError, RuleApplicationError; TypeError when `doc` is not a JSON value.
 */
export declare function encode(crosswalk: Crosswalk, doc: unknown): JsonValue;

/**
 * Decodes a shared document back into the native shape. A rule's `when` is evaluated against `doc`.
 * @param crosswalk - The parsed crosswalk.
 * @param doc - The shared document, a JSON value.
 * @returns The native document.
 * @throws CrosswalkStructureError, RuleApplicationError; TypeError when `doc` is not a JSON value.
 */
export declare function decode(crosswalk: Crosswalk, doc: unknown): JsonValue;

/**
 * Encodes and decodes each sample and compares the result with it, leaving out the paths one-way rules touch.
 * @param crosswalk - The parsed crosswalk.
 * @param samples - Native documents, JSON values.
 * @throws RoundTripMismatchError on the first difference, naming the sample and the path.
 */
export declare function assertRoundTrip(crosswalk: Crosswalk, samples: readonly unknown[]): void;

/**
 * The sides of a two-way rule.
 * @param rule - The rule.
 * @returns Its `from` and `to` paths as lists.
 */
export declare function ruleSides(rule: TwoWayRule): RuleSides;
"#,
    ),
    (
        "errors.js",
        r#"/** The root of this package's error taxonomy: every error crossmap throws is a `CrossmapError`, so callers can catch the family with one check. */
export class CrossmapError extends Error {
  constructor(message) {
    super(message);
    this.name = new.target.name;
  }
}

/** Thrown when a crosswalk document or a path string fails its schema or grammar: the value is syntactically not a crosswalk. Carries every issue found, not just the first, so one failed parse reports the whole document. */
export class CrosswalkSyntaxError extends CrossmapError {
  constructor(issues) {
    super(`crosswalk syntax error: ${issues.map((issue) => issue.message).join("; ")}`);
    this.issues = issues;
  }
}

/** Thrown by encode and decode when validateCrosswalk finds a structural defect: the crosswalk parses but its rule list is not executable as written. Carries every issue, matching validateCrosswalk's report. */
export class CrosswalkStructureError extends CrossmapError {
  constructor(issues) {
    super(`crosswalk structure error: ${issues.map((issue) => (issue.ruleIndex < 0 ? issue.message : `rule ${String(issue.ruleIndex)}: ${issue.message}`)).join("; ")}`);
    this.issues = issues;
  }
}

/** Thrown when a rule cannot be applied to a concrete document: its `from` path is absent, a value has the wrong shape for the operation, or two destinations conflict. `ruleIndex` numbers two-way rules first, then one-way rules, and is negative when the failure belongs to no single rule. */
export class RuleApplicationError extends CrossmapError {
  constructor(ruleIndex, path, message) {
    super(ruleIndex < 0 ? `${path}: ${message}` : `rule ${String(ruleIndex)} (${path}): ${message}`);
    this.ruleIndex = ruleIndex;
    this.path = path;
  }
}

/** Thrown by assertRoundTrip when decode(encode(sample)) differs from the sample on a path the crosswalk promises to preserve. The path names the first differing location in the sample. */
export class RoundTripMismatchError extends CrossmapError {
  constructor(sampleIndex, path, message) {
    super(`sample ${String(sampleIndex)} (${path}): ${message}`);
    this.sampleIndex = sampleIndex;
    this.path = path;
  }
}
"#,
    ),
    (
        "errors.d.ts",
        r#"/** One reason a crosswalk document or path string failed schema or grammar parsing: a message naming the offending value. */
export interface SyntaxIssue {
  readonly message: string;
}

/** One structural defect of an otherwise syntactically valid crosswalk: which rule (two-way rules first, then one-way rules, continuing the count; negative when the defect lies between rules, not in one) and what is wrong. */
export interface CrosswalkIssue {
  readonly ruleIndex: number;
  readonly message: string;
}

/** The root of this package's error taxonomy: every error crossmap throws is a `CrossmapError`, so callers can catch the family with one check. */
export declare class CrossmapError extends Error {
  constructor(message: string);
}

/** Thrown when a crosswalk document or a path string fails its schema or grammar: the value is syntactically not a crosswalk. Carries every issue found, not just the first, so one failed parse reports the whole document. */
export declare class CrosswalkSyntaxError extends CrossmapError {
  readonly issues: readonly SyntaxIssue[];
  constructor(issues: readonly SyntaxIssue[]);
}

/** Thrown by encode and decode when validateCrosswalk finds a structural defect: the crosswalk parses but its rule list is not executable as written. Carries every issue, matching validateCrosswalk's report. */
export declare class CrosswalkStructureError extends CrossmapError {
  readonly issues: readonly CrosswalkIssue[];
  constructor(issues: readonly CrosswalkIssue[]);
}

/** Thrown when a rule cannot be applied to a concrete document: its `from` path is absent, a value has the wrong shape for the operation, or two destinations conflict. `ruleIndex` numbers two-way rules first, then one-way rules, and is negative when the failure belongs to no single rule (an output array element that no rule wrote). */
export declare class RuleApplicationError extends CrossmapError {
  readonly ruleIndex: number;
  readonly path: string;
  constructor(ruleIndex: number, path: string, message: string);
}

/** Thrown by assertRoundTrip when decode(encode(sample)) differs from the sample on a path the crosswalk promises to preserve. The path names the first differing location in the sample. */
export declare class RoundTripMismatchError extends CrossmapError {
  readonly sampleIndex: number;
  readonly path: string;
  constructor(sampleIndex: number, path: string, message: string);
}
"#,
    ),
    (
        "cli.js",
        r#"#!/usr/bin/env node
// The `crossmap` command in Node. The command's two steps are the native command's own, run in the wasm module: `cliPlan` reads the command line, and `cliComplete` parses what was read, applies the crosswalk and words the outcome. Only the reading between them is done here, so the output and the exit statuses (0, 1, 2) are the native command's.

import { readFileSync } from "node:fs";
import "./index.js";
import { cliComplete, cliPlan } from "./crossmap.js";
import { readSource } from "./read-source.js";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

// A reader that closes early (`| head -c 0`) makes the next write fail with EPIPE. The result was computed either way, so that error is dropped and the exit status the command settled on stands; any other stdout error is still thrown.
process.stdout.on("error", (error) => {
  if (error.code !== "EPIPE") throw error;
});

const args = process.argv.slice(2);
const planned = cliPlan(args, version);
// Read together so two remote arguments are fetched concurrently; `cliComplete` reports the first failure in argument order.
const outcome =
  "operands" in planned
    ? cliComplete(
        args,
        version,
        (await Promise.allSettled(planned.operands.map(async (operand) => readSource(operand)))).map((read) =>
          read.status === "fulfilled" ? { text: read.value } : { error: read.reason instanceof Error ? read.reason.message : String(read.reason) },
        ),
      )
    : planned;

if (outcome.stdout !== "") process.stdout.write(outcome.stdout);
if (outcome.stderr !== "") process.stderr.write(outcome.stderr);
process.exitCode = outcome.status;
"#,
    ),
    (
        "read-source.js",
        r#"// Reading the text a command-line argument names, for the `crossmap` command's Node shim: standard input for `-`, a URL when the argument starts with a scheme (the binding decides, by the native command's rule), otherwise a file path. The native command reads the same sources with the same bounds and the same exit statuses; this is its reader in Node.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { cliIsUrl } from "./crossmap.js";

/** The argument that stands for standard input. */
export const STDIN = "-";

/** How long one remote read may take, from sending the request to the last byte of the body. A command has no one watching a progress indicator, so a server that accepts the connection and then stalls would otherwise hang it for as long as the socket stays open. Generous enough for a slow link to deliver a document within MAX_RESPONSE_BYTES. The native command's FETCH_TIMEOUT. */
export const FETCH_TIMEOUT_MS = 30_000;

const BYTES_PER_MIB = 1024 * 1024;

/** The most bytes a remote body may hold: 64 MiB. The body is buffered whole and then parsed as one JSON text, so the peak memory is a multiple of its size, and a server (or a redirect to one) that streams without end would otherwise grow the process until it is killed. The native command's MAX_RESPONSE_BYTES. */
export const MAX_RESPONSE_BYTES = 64 * BYTES_PER_MIB;

/** The URL schemes the command reads, in the order the error for any other scheme lists them. */
const SUPPORTED_SCHEMES = ["http", "https", "data", "file"];

function describe(error) {
  if (!(error instanceof Error)) return String(error);
  const cause = error.cause;

  return cause instanceof Error ? `${error.message} (${cause.message})` : error.message;
}

/** Reads a response body as UTF-8 text, refusing it as soon as it is known to exceed the cap, whether from its declared length or from the bytes received (the sink throwing makes `pipeTo` cancel the source, so an endless body stops being read). */
async function readBody(response, maxBytes) {
  const declared = Number(response.headers.get("content-length"));
  if (declared > maxBytes) throw new Error(`the response is ${String(declared)} bytes, over the ${String(maxBytes)} byte limit`);
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let text = "";
  let received = 0;
  await response.body?.pipeTo(
    new WritableStream({
      write: (chunk) => {
        received += chunk.byteLength;
        if (received > maxBytes) throw new Error(`the response is over the ${String(maxBytes)} byte limit`);
        text += decoder.decode(chunk, { stream: true });
      },
    }),
  );

  return text + decoder.decode();
}

async function fetchText(url, timeoutMs, maxBytes) {
  let response;
  try {
    response = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  } catch (error) {
    if (error instanceof DOMException && error.name === "TimeoutError") throw new Error(`no response within ${String(timeoutMs)} ms`, { cause: error });
    throw new Error(describe(error), { cause: error });
  }
  if (!response.ok) {
    await response.body?.cancel();
    throw new Error(`HTTP ${String(response.status)} ${response.statusText}`.trimEnd());
  }
  try {
    return await readBody(response, maxBytes);
  } catch (error) {
    if (error instanceof DOMException && error.name === "TimeoutError") throw new Error(`the body was not complete within ${String(timeoutMs)} ms`, { cause: error });
    throw new Error(describe(error), { cause: error });
  }
}

/**
 * Reads the text a command-line argument names. `http:`, `https:` and `data:` go through `fetch`, which follows redirects; `file:` is turned into a path and read as paths are. Any other scheme is refused.
 * @param {string} argument - A path, `-`, or a URL.
 * @returns {Promise<string>} The text, decoded as UTF-8.
 * @throws When the source is unreadable, unsupported, slow or larger than the cap. The message does not repeat the argument; the caller names it.
 */
export async function readSource(argument) {
  if (argument === STDIN) return readFileSync(0, "utf8");
  if (!cliIsUrl(argument)) return readFileSync(argument, "utf8");
  const url = new URL(argument);
  const scheme = url.protocol.slice(0, -1);
  if (!SUPPORTED_SCHEMES.includes(scheme)) {
    throw new Error(`unsupported scheme ${url.protocol} (supported: ${SUPPORTED_SCHEMES.map((name) => `${name}:`).join(", ")}, plain paths and -)`);
  }

  return scheme === "file" ? readFileSync(fileURLToPath(url), "utf8") : fetchText(argument, FETCH_TIMEOUT_MS, MAX_RESPONSE_BYTES);
}
"#,
    ),
];
