//! The pure-Rust Python binding of crossmap, exposing the single extension module `crosswalk_codec`.
//!
//! Documents cross the boundary as native Python values (`dict`, `list`, `str`, `int`, `float`, `bool`, `None`),
//! converted once in each direction straight between Python objects and [`Value`], never through JSON text. The codec
//! runs with the interpreter detached, so other Python threads run while a document is translated.

#![forbid(unsafe_code)]

mod convert;

use crossmap::{
    CrossmapError as CoreError, Crosswalk, CrosswalkIssue, PathStep, SyntaxIssue, TrailStep, Value,
    assert_round_trip, compile_crosswalk, decode, encode, format_path, parse_crosswalk, parse_path,
    read_path, rule_sides, validate_crosswalk,
};
use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyCFunction, PyDict, PyList, PyTuple, PyType};

use convert::{from_value, to_value};

create_exception!(
    crosswalk_codec,
    CrossmapError,
    PyException,
    "The root of the errors crossmap raises."
);

struct ErrorClasses {
    syntax: Py<PyType>,
    structure: Py<PyType>,
    rule_application: Py<PyType>,
    round_trip_mismatch: Py<PyType>,
}

static ERROR_CLASSES: PyOnceLock<ErrorClasses> = PyOnceLock::new();

const PUBLIC_NAMES: [&str; 20] = [
    "CompiledCrosswalk",
    "CrossmapError",
    "Crosswalk",
    "CrosswalkIssue",
    "CrosswalkStructureError",
    "CrosswalkSyntaxError",
    "JsonValue",
    "RoundTripMismatchError",
    "RuleApplicationError",
    "RuleSides",
    "SyntaxIssue",
    "__version__",
    "assert_round_trip",
    "compile_crosswalk",
    "decode",
    "encode",
    "json_schema_text",
    "parse_crosswalk",
    "rule_sides",
    "validate_crosswalk",
];

/// One reason a crosswalk document or a path failed its schema or grammar, naming the offending field.
#[pyclass(frozen, eq, name = "SyntaxIssue", module = "crosswalk_codec")]
#[derive(PartialEq)]
struct PySyntaxIssue {
    message: String,
}

#[pymethods]
impl PySyntaxIssue {
    #[new]
    fn new(message: String) -> Self {
        Self { message }
    }

    /// The offending field or reason reported by the parser.
    #[getter]
    fn message(&self) -> &str {
        &self.message
    }

    fn __repr__(&self) -> String {
        format!("SyntaxIssue(message={:?})", self.message)
    }

    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<(Bound<'py, PyType>, (String,))> {
        Ok((py.get_type::<Self>(), (self.message.clone(),)))
    }
}

/// One structural defect of a crosswalk that parses.
#[pyclass(frozen, eq, name = "CrosswalkIssue", module = "crosswalk_codec")]
#[derive(PartialEq)]
struct PyCrosswalkIssue {
    rule_index: i64,
    message: String,
}

#[pymethods]
impl PyCrosswalkIssue {
    #[new]
    fn new(rule_index: i64, message: String) -> Self {
        Self {
            rule_index,
            message,
        }
    }

    /// The 0-based index numbering two-way rules first, then one-way rules, or negative between rules.
    #[getter]
    fn rule_index(&self) -> i64 {
        self.rule_index
    }

    /// Description of the structural defect.
    #[getter]
    fn message(&self) -> &str {
        &self.message
    }

    fn __repr__(&self) -> String {
        format!(
            "CrosswalkIssue(rule_index={}, message={:?})",
            self.rule_index, self.message
        )
    }

    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<(Bound<'py, PyType>, (i64, String))> {
        Ok((
            py.get_type::<Self>(),
            (self.rule_index, self.message.clone()),
        ))
    }
}

/// The paths a two-way rule reads and writes: encode reads `from_` and writes `to`, decode the reverse.
#[pyclass(frozen, eq, name = "RuleSides", module = "crosswalk_codec")]
#[derive(PartialEq)]
struct PyRuleSides {
    from_: Vec<String>,
    to: Vec<String>,
}

#[pymethods]
impl PyRuleSides {
    #[new]
    fn new(from_: &Bound<'_, PyAny>, to: &Bound<'_, PyAny>) -> PyResult<Self> {
        let from_ = from_
            .try_iter()?
            .map(|item| item?.extract::<String>())
            .collect::<PyResult<Vec<String>>>()?;
        let to = to
            .try_iter()?
            .map(|item| item?.extract::<String>())
            .collect::<PyResult<Vec<String>>>()?;
        Ok(Self { from_, to })
    }

    /// The source-side path(s) read on encode and written on decode.
    #[getter(from_)]
    fn from_<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, &self.from_)
    }

    /// The target-side path(s) written on encode and read on decode.
    #[getter]
    fn to<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, &self.to)
    }

    fn __repr__(&self) -> String {
        format!("RuleSides(from_={:?}, to={:?})", self.from_, self.to)
    }

    fn __reduce__<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyTuple>)> {
        let from_ = PyTuple::new(py, &self.from_)?;
        let to = PyTuple::new(py, &self.to)?;
        Ok((py.get_type::<Self>(), PyTuple::new(py, [from_, to])?))
    }
}

#[pyfunction]
fn syntax_error_init(slf: &Bound<'_, PyAny>, issues: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = slf.py();
    let items: Vec<Py<PyAny>> = issues
        .try_iter()?
        .map(|item| item.map(Bound::unbind))
        .collect::<PyResult<_>>()?;
    let mut core_issues = Vec::with_capacity(items.len());
    for item in &items {
        let message = item.bind(py).getattr("message")?.extract::<String>()?;
        core_issues.push(SyntaxIssue { message });
    }
    let tuple = PyTuple::new(py, items)?;
    slf.setattr("issues", tuple)?;
    let formatted = CoreError::Syntax {
        issues: core_issues,
    }
    .to_string();
    py.get_type::<PyException>()
        .getattr("__init__")?
        .call1((slf, formatted))?;
    Ok(())
}

#[pyfunction]
fn syntax_error_reduce<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyType>, (Bound<'py, PyAny>,))> {
    Ok((slf.get_type(), (slf.getattr("issues")?,)))
}

#[pyfunction]
fn structure_error_init(slf: &Bound<'_, PyAny>, issues: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = slf.py();
    let items: Vec<Py<PyAny>> = issues
        .try_iter()?
        .map(|item| item.map(Bound::unbind))
        .collect::<PyResult<_>>()?;
    let mut core_issues = Vec::with_capacity(items.len());
    for item in &items {
        let bound = item.bind(py);
        let rule_index = bound.getattr("rule_index")?.extract::<i64>()?;
        let message = bound.getattr("message")?.extract::<String>()?;
        core_issues.push(CrosswalkIssue {
            rule_index,
            message,
        });
    }
    let tuple = PyTuple::new(py, items)?;
    slf.setattr("issues", tuple)?;
    let formatted = CoreError::Structure {
        issues: core_issues,
    }
    .to_string();
    py.get_type::<PyException>()
        .getattr("__init__")?
        .call1((slf, formatted))?;
    Ok(())
}

#[pyfunction]
fn structure_error_reduce<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyType>, (Bound<'py, PyAny>,))> {
    Ok((slf.get_type(), (slf.getattr("issues")?,)))
}

#[pyfunction]
fn rule_application_error_init(
    slf: &Bound<'_, PyAny>,
    rule_index: i64,
    path: String,
    detail: String,
) -> PyResult<()> {
    let py = slf.py();
    slf.setattr("rule_index", rule_index)?;
    slf.setattr("path", &path)?;
    slf.setattr("detail", &detail)?;
    let formatted = CoreError::RuleApplication {
        rule_index,
        path,
        detail,
    }
    .to_string();
    py.get_type::<PyException>()
        .getattr("__init__")?
        .call1((slf, formatted))?;
    Ok(())
}

#[pyfunction]
fn rule_application_error_reduce<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyTuple>)> {
    let args = PyTuple::new(
        slf.py(),
        [
            slf.getattr("rule_index")?,
            slf.getattr("path")?,
            slf.getattr("detail")?,
        ],
    )?;
    Ok((slf.get_type(), args))
}

#[pyfunction]
fn round_trip_mismatch_error_init(
    slf: &Bound<'_, PyAny>,
    sample_index: usize,
    path: String,
    detail: String,
) -> PyResult<()> {
    let py = slf.py();
    slf.setattr("sample_index", sample_index)?;
    slf.setattr("path", &path)?;
    slf.setattr("detail", &detail)?;
    let formatted = CoreError::RoundTripMismatch {
        sample_index,
        path,
        detail,
    }
    .to_string();
    py.get_type::<PyException>()
        .getattr("__init__")?
        .call1((slf, formatted))?;
    Ok(())
}

#[pyfunction]
fn round_trip_mismatch_error_reduce<'py>(
    slf: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyTuple>)> {
    let args = PyTuple::new(
        slf.py(),
        [
            slf.getattr("sample_index")?,
            slf.getattr("path")?,
            slf.getattr("detail")?,
        ],
    )?;
    Ok((slf.get_type(), args))
}

fn make_error_class(
    type_fn: &Bound<'_, PyAny>,
    partialmethod: &Bound<'_, PyAny>,
    bases: &Bound<'_, PyTuple>,
    name: &str,
    doc: &str,
    init_fn: Bound<'_, PyCFunction>,
    reduce_fn: Bound<'_, PyCFunction>,
) -> PyResult<Py<PyType>> {
    let py = type_fn.py();
    let ns = PyDict::new(py);
    ns.set_item("__module__", "crosswalk_codec")?;
    ns.set_item("__doc__", doc)?;
    ns.set_item("__init__", partialmethod.call1((init_fn,))?)?;
    ns.set_item("__reduce__", partialmethod.call1((reduce_fn,))?)?;
    let cls = type_fn.call1((name, bases, ns))?.cast_into::<PyType>()?;
    Ok(cls.unbind())
}

fn build_error_classes(py: Python<'_>) -> PyResult<ErrorClasses> {
    let builtins = py.import("builtins")?;
    let type_fn = builtins.getattr("type")?;
    let partialmethod = py.import("functools")?.getattr("partialmethod")?;
    let bases = PyTuple::new(py, [py.get_type::<CrossmapError>()])?;

    let syntax = make_error_class(
        &type_fn,
        &partialmethod,
        &bases,
        "CrosswalkSyntaxError",
        "A crosswalk document or a path fails its schema or grammar. Carries every issue found, not just the first.",
        wrap_pyfunction!(syntax_error_init, py)?,
        wrap_pyfunction!(syntax_error_reduce, py)?,
    )?;
    let structure = make_error_class(
        &type_fn,
        &partialmethod,
        &bases,
        "CrosswalkStructureError",
        "A crosswalk parses but its rule list cannot execute as written. Carries what `validate_crosswalk` reports.",
        wrap_pyfunction!(structure_error_init, py)?,
        wrap_pyfunction!(structure_error_reduce, py)?,
    )?;
    let rule_application = make_error_class(
        &type_fn,
        &partialmethod,
        &bases,
        "RuleApplicationError",
        "A rule cannot be applied to a document.",
        wrap_pyfunction!(rule_application_error_init, py)?,
        wrap_pyfunction!(rule_application_error_reduce, py)?,
    )?;
    let round_trip_mismatch = make_error_class(
        &type_fn,
        &partialmethod,
        &bases,
        "RoundTripMismatchError",
        "`decode(encode(sample))` differs from the sample on a path the crosswalk promises to preserve.",
        wrap_pyfunction!(round_trip_mismatch_error_init, py)?,
        wrap_pyfunction!(round_trip_mismatch_error_reduce, py)?,
    )?;

    Ok(ErrorClasses {
        syntax,
        structure,
        rule_application,
        round_trip_mismatch,
    })
}

fn error_classes(py: Python<'_>) -> PyResult<&'static ErrorClasses> {
    ERROR_CLASSES.get_or_try_init(py, || build_error_classes(py))
}

/// The Python exception for a codec error, or a `ValueError` for an unevaluable `when` predicate.
fn raise(py: Python<'_>, error: CoreError) -> PyErr {
    match build_exception(py, error) {
        Ok(exception) => exception,
        Err(failure) => failure,
    }
}

fn build_exception(py: Python<'_>, error: CoreError) -> PyResult<PyErr> {
    let classes = error_classes(py)?;
    let instance = match error {
        CoreError::Syntax { issues } => {
            let py_issues: Vec<PySyntaxIssue> = issues
                .into_iter()
                .map(|issue| PySyntaxIssue {
                    message: issue.message,
                })
                .collect();
            classes.syntax.bind(py).call1((py_issues,))?
        }
        CoreError::Structure { issues } => {
            let py_issues: Vec<PyCrosswalkIssue> = issues
                .into_iter()
                .map(|issue| PyCrosswalkIssue {
                    rule_index: issue.rule_index,
                    message: issue.message,
                })
                .collect();
            classes.structure.bind(py).call1((py_issues,))?
        }
        CoreError::RuleApplication {
            rule_index,
            path,
            detail,
        } => classes
            .rule_application
            .bind(py)
            .call1((rule_index, path, detail))?,
        CoreError::RoundTripMismatch {
            sample_index,
            path,
            detail,
        } => classes
            .round_trip_mismatch
            .bind(py)
            .call1((sample_index, path, detail))?,
        CoreError::WhenEvaluation { message } => return Ok(PyValueError::new_err(message)),
    };
    Ok(PyErr::from_value(instance))
}

/// A parsed crosswalk: defaults filled in, kept paths turned into moves, every `to` present. It is immutable, and the
/// codec validates and prepares it once, the first time it is used, however many documents it then translates.
#[pyclass(frozen, eq, name = "Crosswalk", module = "crosswalk_codec")]
#[derive(PartialEq)]
struct PyCrosswalk {
    inner: Crosswalk,
}

#[pymethods]
impl PyCrosswalk {
    /// The label naming the native shape.
    #[getter]
    fn source(&self) -> &str {
        self.inner.source()
    }

    /// The label naming the shared shape.
    #[getter]
    fn target(&self) -> &str {
        self.inner.target()
    }

    /// The `$schema` the document named, if it named one.
    #[getter]
    fn schema(&self) -> Option<&str> {
        self.inner.schema()
    }

    /// The parsed crosswalk as a JSON document, the form `parse_crosswalk` accepts.
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        from_value(py, self.inner.to_value())
    }

    fn __repr__(&self) -> String {
        format!(
            "Crosswalk(source={:?}, target={:?}, rules={}, one_way={})",
            self.inner.source(),
            self.inner.target(),
            self.inner.rules().len(),
            self.inner.one_way().len()
        )
    }
}

/// A crosswalk validated and prepared up front, translating documents in either direction.
#[pyclass(frozen, name = "CompiledCrosswalk", module = "crosswalk_codec")]
struct PyCompiled {
    crosswalk: Py<PyCrosswalk>,
}

#[pymethods]
impl PyCompiled {
    /// The crosswalk this was compiled from.
    #[getter]
    fn crosswalk(&self, py: Python<'_>) -> Py<PyCrosswalk> {
        self.crosswalk.clone_ref(py)
    }

    /// The document translated from the native shape to the shared shape.
    fn encode<'py>(
        &self,
        py: Python<'py>,
        document: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        run_codec(py, &self.crosswalk.get().inner, document, Way::Encode)
    }

    /// The document translated back, from the shared shape to the native shape.
    fn decode<'py>(
        &self,
        py: Python<'py>,
        document: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        run_codec(py, &self.crosswalk.get().inner, document, Way::Decode)
    }
}

#[derive(Clone, Copy)]
enum Way {
    Encode,
    Decode,
}

fn run_codec<'py>(
    py: Python<'py>,
    crosswalk: &Crosswalk,
    document: &Bound<'py, PyAny>,
    way: Way,
) -> PyResult<Bound<'py, PyAny>> {
    let value = to_value(document, "document")?;
    let result = py.detach(|| match way {
        Way::Encode => encode(crosswalk, &value),
        Way::Decode => decode(crosswalk, &value),
    });
    from_value(py, result.map_err(|error| raise(py, error))?)
}

/// Parses a JSON document as a crosswalk.
#[pyfunction(name = "parse_crosswalk")]
fn py_parse_crosswalk(py: Python<'_>, document: &Bound<'_, PyAny>) -> PyResult<PyCrosswalk> {
    let value = to_value(document, "document")?;
    py.detach(|| parse_crosswalk(&value))
        .map(|inner| PyCrosswalk { inner })
        .map_err(|error| raise(py, error))
}

/// Every structural defect of the crosswalk's rule list, empty when it can execute.
#[pyfunction(name = "validate_crosswalk")]
fn py_validate_crosswalk(
    py: Python<'_>,
    crosswalk: &Bound<'_, PyCrosswalk>,
) -> Vec<PyCrosswalkIssue> {
    let inner = &crosswalk.get().inner;
    py.detach(|| validate_crosswalk(inner))
        .into_iter()
        .map(|issue| PyCrosswalkIssue {
            rule_index: issue.rule_index,
            message: issue.message,
        })
        .collect()
}

/// Validates and prepares the crosswalk now, raising `CrosswalkStructureError` here rather than on the first document.
#[pyfunction(name = "compile_crosswalk")]
fn py_compile_crosswalk(py: Python<'_>, crosswalk: Bound<'_, PyCrosswalk>) -> PyResult<PyCompiled> {
    let inner = &crosswalk.get().inner;
    py.detach(|| compile_crosswalk(inner).map(|_| ()))
        .map_err(|error| raise(py, error))?;
    Ok(PyCompiled {
        crosswalk: crosswalk.unbind(),
    })
}

/// The document translated from the native shape to the shared shape.
#[pyfunction(name = "encode")]
fn py_encode<'py>(
    py: Python<'py>,
    crosswalk: &Bound<'py, PyCrosswalk>,
    document: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    run_codec(py, &crosswalk.get().inner, document, Way::Encode)
}

/// The document translated back, from the shared shape to the native shape.
#[pyfunction(name = "decode")]
fn py_decode<'py>(
    py: Python<'py>,
    crosswalk: &Bound<'py, PyCrosswalk>,
    document: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    run_codec(py, &crosswalk.get().inner, document, Way::Decode)
}

/// Encodes and decodes every sample and raises `RoundTripMismatchError` at the first path where the result differs
/// from the sample, leaving out the paths one-way rules touch.
#[pyfunction(name = "assert_round_trip")]
fn py_assert_round_trip(
    py: Python<'_>,
    crosswalk: &Bound<'_, PyCrosswalk>,
    samples: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let samples: Vec<Value> = samples
        .try_iter()?
        .enumerate()
        .map(|(index, sample)| to_value(&sample?, &format!("samples[{index}]")))
        .collect::<PyResult<_>>()?;
    let inner = &crosswalk.get().inner;
    py.detach(|| assert_round_trip(inner, &samples))
        .map_err(|error| raise(py, error))
}

/// The `from` and `to` paths of a two-way rule, as a `RuleSides` pair of tuples.
#[pyfunction(name = "rule_sides")]
fn py_rule_sides(py: Python<'_>, rule: &Bound<'_, PyAny>) -> PyResult<PyRuleSides> {
    let rule_value = if rule.is_instance_of::<PyDict>() {
        to_value(rule, "rule")?
    } else {
        let mapping_abc = py.import("collections.abc")?.getattr("Mapping")?;
        if rule.is_instance(&mapping_abc)? {
            let as_dict = py.import("builtins")?.getattr("dict")?.call1((rule,))?;
            to_value(&as_dict, "rule")?
        } else {
            to_value(rule, "rule")?
        }
    };
    let document = Value::Object(vec![
        ("source".to_owned(), Value::String(String::new())),
        ("target".to_owned(), Value::String(String::new())),
        ("rules".to_owned(), Value::Array(vec![rule_value])),
    ]);
    let crosswalk = parse_crosswalk(&document).map_err(|error| raise(py, error))?;
    let sides = crosswalk
        .rules()
        .first()
        .map(rule_sides)
        .ok_or_else(|| PyValueError::new_err("the rule did not parse"))?;
    Ok(PyRuleSides {
        from_: sides.from,
        to: sides.to,
    })
}

fn step_dict<'py>(py: Python<'py>, step: &PathStep) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    match step {
        PathStep::Key(key) => {
            dict.set_item("kind", "key")?;
            dict.set_item("key", key)?;
        }
        PathStep::Index(index) => {
            dict.set_item("kind", "index")?;
            dict.set_item("index", index)?;
        }
        PathStep::Wildcard => dict.set_item("kind", "wildcard")?,
    }
    Ok(dict)
}

fn trail_list<'py>(py: Python<'py>, trail: &[TrailStep]) -> PyResult<Bound<'py, PyList>> {
    let steps: Vec<Bound<'py, PyDict>> = trail
        .iter()
        .map(|step| step_dict(py, &PathStep::from(step)))
        .collect::<PyResult<_>>()?;
    PyList::new(py, steps)
}

/// The steps of a path, as `{"kind": "key" | "index" | "wildcard", ...}` records. Not public API: the conformance
/// runner reads the path grammar through it.
#[pyfunction(name = "parse_path")]
fn py_parse_path<'py>(py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyList>> {
    let steps = parse_path(path).map_err(|error| raise(py, error))?;
    let steps: Vec<Bound<'py, PyDict>> = steps
        .iter()
        .map(|step| step_dict(py, step))
        .collect::<PyResult<_>>()?;
    PyList::new(py, steps)
}

/// The canonical spelling of a path. Not public API, as for `parse_path`.
#[pyfunction(name = "format_path")]
fn py_format_path(py: Python<'_>, path: &str) -> PyResult<String> {
    parse_path(path)
        .map(|steps| format_path(&steps))
        .map_err(|error| raise(py, error))
}

/// What a path addresses in a document: `None` when it is absent, else its matches and empty arrays. Not public API.
#[pyfunction(name = "read_path")]
fn py_read_path<'py>(
    py: Python<'py>,
    document: &Bound<'py, PyAny>,
    path: &str,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let steps = parse_path(path).map_err(|error| raise(py, error))?;
    let document = to_value(document, "document")?;
    let Some(reading) = read_path(&document, &steps) else {
        return Ok(None);
    };
    let matches = PyList::empty(py);
    for found in reading.matches {
        let entry = PyDict::new(py);
        entry.set_item("trail", trail_list(py, &found.trail)?)?;
        entry.set_item("value", from_value(py, found.value.clone())?)?;
        matches.append(entry)?;
    }
    let empties = PyList::empty(py);
    for empty in reading.empties {
        let entry = PyDict::new(py);
        entry.set_item("trail", trail_list(py, &empty.trail)?)?;
        entry.set_item("wildcard", empty.wildcard)?;
        empties.append(entry)?;
    }
    let reading = PyDict::new(py);
    reading.set_item("matches", matches)?;
    reading.set_item("empties", empties)?;
    Ok(Some(reading))
}

/// Whether the command reads an argument as a URL. Not public API.
#[pyfunction]
fn is_url(argument: &str) -> bool {
    crossmap_cli::is_url(argument)
}

/// Runs the `crossmap` command with these arguments on the process's standard streams and returns its exit status.
#[pyfunction]
fn run_command(py: Python<'_>, args: Vec<String>) -> i32 {
    py.detach(|| crossmap_cli::run(&args, &mut crossmap_cli::StandardStreams))
}

/// Console script entry point reading `sys.argv[1:]` after flushing Python's standard streams.
#[pyfunction(name = "_cli_main")]
fn py_cli_main(py: Python<'_>) -> PyResult<i32> {
    let sys = py.import("sys")?;
    sys.getattr("stdout")?.call_method0("flush")?;
    sys.getattr("stderr")?.call_method0("flush")?;
    let argv: Vec<String> = sys.getattr("argv")?.extract()?;
    let args: Vec<String> = argv.into_iter().skip(1).collect();
    Ok(py.detach(|| crossmap_cli::run(&args, &mut crossmap_cli::StandardStreams)))
}

/// The crosswalk format's JSON Schema as text, byte for byte the `schemas/crossmap.schema.json` the npm package ships.
#[pyfunction]
fn json_schema_text() -> String {
    crossmap::schema::json_schema_text()
}

/// A bidirectional crosswalk codec: one rule document derives both encode and decode between two JSON shapes.
#[pymodule]
fn crosswalk_codec(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let classes = error_classes(py)?;

    module.add_class::<PyCrosswalk>()?;
    module.add_class::<PyCompiled>()?;
    module.add_class::<PySyntaxIssue>()?;
    module.add_class::<PyCrosswalkIssue>()?;
    module.add_class::<PyRuleSides>()?;
    module.add("CrossmapError", py.get_type::<CrossmapError>())?;
    module.add("CrosswalkSyntaxError", classes.syntax.bind(py))?;
    module.add("CrosswalkStructureError", classes.structure.bind(py))?;
    module.add("RuleApplicationError", classes.rule_application.bind(py))?;
    module.add(
        "RoundTripMismatchError",
        classes.round_trip_mismatch.bind(py),
    )?;

    module.add_function(wrap_pyfunction!(py_parse_crosswalk, module)?)?;
    module.add_function(wrap_pyfunction!(py_validate_crosswalk, module)?)?;
    module.add_function(wrap_pyfunction!(py_compile_crosswalk, module)?)?;
    module.add_function(wrap_pyfunction!(py_encode, module)?)?;
    module.add_function(wrap_pyfunction!(py_decode, module)?)?;
    module.add_function(wrap_pyfunction!(py_assert_round_trip, module)?)?;
    module.add_function(wrap_pyfunction!(py_rule_sides, module)?)?;
    module.add_function(wrap_pyfunction!(json_schema_text, module)?)?;
    module.add_function(wrap_pyfunction!(py_parse_path, module)?)?;
    module.add_function(wrap_pyfunction!(py_format_path, module)?)?;
    module.add_function(wrap_pyfunction!(py_read_path, module)?)?;
    module.add_function(wrap_pyfunction!(is_url, module)?)?;
    module.add_function(wrap_pyfunction!(run_command, module)?)?;
    module.add_function(wrap_pyfunction!(py_cli_main, module)?)?;

    module.add("__version__", crossmap_cli::VERSION)?;
    module.add(
        "JsonValue",
        "dict[str, JsonValue] | list[JsonValue] | str | int | float | bool | None",
    )?;
    module.add("__all__", PUBLIC_NAMES.to_vec())?;
    Ok(())
}
