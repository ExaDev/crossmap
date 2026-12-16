//! `schema` writes `schemas/crossmap.schema.json` from [`crossmap::schema::json_schema_text`], and `schema --check`
//! writes nothing and fails when the committed file is not what the crate generates. The tests hold the committed file
//! to the generated text, and the generated text to the schema the TypeScript generator wrote before the port.

use std::fs;
use std::path::{Path, PathBuf};

/// The task's usage, which every argument list it does not take is refused with.
pub const USAGE: &str = "usage: cargo xtask schema [--check]";

/// Runs the task on the arguments after `schema`.
pub fn run(arguments: &[String]) -> Result<(), String> {
    let check = match arguments {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => return Err(USAGE.to_owned()),
    };
    let path = schema_path();
    let generated = crossmap::schema::json_schema_text();
    if check {
        let committed = fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if committed == generated {
            Ok(())
        } else {
            Err(format!(
                "{} is not what the crate generates; run `cargo xtask schema`",
                path.display()
            ))
        }
    } else {
        let directory = repository().join("schemas");
        fs::create_dir_all(&directory)
            .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
        fs::write(&path, generated)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        println!("wrote {}", path.display());
        Ok(())
    }
}

/// The repository's root, the parent of the `rust` directory this crate sits in.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The published schema's place in the repository, where the npm package's `./schemas/*.schema.json` export reads it.
fn schema_path() -> PathBuf {
    repository().join("schemas").join("crossmap.schema.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossmap::Value;
    use crossmap::schema::{json_schema_text, schema_id, trilean_schema_id};

    fn read(path: &Path) -> String {
        fs::read_to_string(path)
            .unwrap_or_else(|error| format!("cannot read {}: {error}", path.display()))
    }

    #[test]
    fn the_committed_schema_is_what_the_crate_generates() {
        assert!(
            read(&schema_path()) == json_schema_text(),
            "schemas/crossmap.schema.json is stale; run `cargo xtask schema`"
        );
    }

    #[test]
    fn the_generated_schema_uses_canonical_raw_github_urls() {
        let parsed: Value = serde_json::from_str(&json_schema_text()).unwrap_or(Value::Null);
        assert_eq!(
            parsed.get("$id").and_then(Value::as_str),
            Some(schema_id().as_str())
        );
        assert_eq!(
            schema_id(),
            "https://raw.githubusercontent.com/ExaDev/crossmap/main/schemas/crossmap.schema.json"
        );
        let when_ref = parsed
            .get("$defs")
            .and_then(|defs| defs.get("When"))
            .and_then(|when| when.get("$ref"))
            .and_then(Value::as_str);
        assert_eq!(
            when_ref,
            Some(
                "https://raw.githubusercontent.com/ExaDev/trilean/main/schemas/trilean.schema.json#/$defs/PredicateNode"
            )
        );
        let trilean: Value = serde_json::from_str(&read(
            &repository().join("rust/tests/fixtures/trilean.schema.json"),
        ))
        .unwrap_or(Value::Null);
        assert_eq!(
            trilean.get("$id").and_then(Value::as_str),
            Some(trilean_schema_id().as_str())
        );
    }

    #[test]
    fn the_check_refuses_arguments_it_does_not_take() {
        assert_eq!(run(&["--write".to_owned()]), Err(USAGE.to_owned()));
        assert_eq!(
            run(&["--check".to_owned(), "--check".to_owned()]),
            Err(USAGE.to_owned())
        );
    }
}
