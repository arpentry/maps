//! Evaluates a JavaScript module into the JSON document it exports.
//!
//! This is how Baremaps, the Java project this one grew out of, reads a configuration
//! written as JavaScript: the module at the entry is imported, its default export is passed
//! through `JSON.stringify`, and the string is the document. A map written this way is a tree
//! of small modules -- one per layer, a palette they share -- rather than one generated file
//! nobody reads.
//!
//! The modules run in QuickJS with nothing but the language: no file system, no network, no
//! timers. They may import one another by relative path, and only from the entry's own
//! directory and below, so a document reads the same wherever it is evaluated. The one thing
//! handed in is `env`, a global object of strings, which is how a document is told which
//! variant to produce (Baremaps passes the process environment the same way).
//!
//! ```no_run
//! let evaluation = arpentry_script::evaluate(
//!     std::path::Path::new("map/map.js"),
//!     [("ARPENTRY_THEME".to_owned(), "dark".to_owned())],
//! )?;
//! println!("{}", evaluation.json);
//! # Ok::<(), arpentry_script::Error>(())
//! ```

// QuickJS is a name, not an item to put in backticks.
#![allow(clippy::doc_markdown)]

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rquickjs::loader::{Loader, Resolver};
use rquickjs::{Context, Ctx, Exception, Module, Object, Runtime, Value};

/// What evaluating a module produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    /// The default export, as `JSON.stringify` writes it.
    pub json: String,
    /// Every module file read, the entry first and each once, canonical. A change to any of
    /// them can change the document; a file not listed cannot.
    pub sources: Vec<PathBuf>,
}

/// Why a module could not be evaluated.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The entry itself cannot be read.
    #[error("cannot read {}: {error}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        error: io::Error,
    },

    /// The modules threw, would not parse, or imported something they may not. The stack
    /// names the file and line where QuickJS knows them.
    #[error("{message}\n{stack}")]
    Exception { message: String, stack: String },

    /// The default export has no JSON form: it is `undefined`, a function, or missing.
    #[error("{} has no default export that JSON can represent", .entry.display())]
    NotJson { entry: PathBuf },

    /// The engine itself failed, which is not something a module can cause short of
    /// exhausting memory.
    #[error("the JavaScript engine failed: {0}")]
    Engine(String),
}

/// Evaluates the module at `entry` with `env` as its global `env`, and answers its default
/// export as JSON.
///
/// # Errors
///
/// An [`Error`] when the entry cannot be read, when evaluating it throws -- including an
/// import that does not resolve or leaves the entry's directory -- or when what it exports
/// has no JSON form.
pub fn evaluate(
    entry: &Path,
    env: impl IntoIterator<Item = (String, String)>,
) -> Result<Evaluation, Error> {
    let read = |error| Error::Read {
        path: entry.to_owned(),
        error,
    };
    let entry = entry.canonicalize().map_err(read)?;
    let (Some(root), Some(name)) = (entry.parent(), entry.file_name().and_then(|n| n.to_str()))
    else {
        return Err(read(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a file with a UTF-8 name",
        )));
    };
    let root = root.to_owned();
    // Imported as a module beside the entry would import it, so it resolves, and is read,
    // exactly as any other module is.
    let specifier = format!("./{name}");

    let sources = Rc::new(RefCell::new(Vec::new()));
    let runtime = Runtime::new().map_err(|error| engine(&error))?;
    runtime.set_loader(
        Confined { root },
        Recording {
            sources: Rc::clone(&sources),
        },
    );
    let context = Context::full(&runtime).map_err(|error| engine(&error))?;
    let json = context.with(|ctx| {
        let run = || -> rquickjs::Result<Option<String>> {
            let globals = Object::new(ctx.clone())?;
            for (key, value) in env {
                globals.set(key, value)?;
            }
            ctx.globals().set("env", globals)?;
            let namespace: Object = Module::import(&ctx, specifier)?.finish()?;
            let exported: Value = namespace.get("default")?;
            ctx.json_stringify(exported)?
                .map(|json| json.to_string())
                .transpose()
        };
        run().map_err(|error| caught(&ctx, &error))
    })?;
    let json = json.ok_or_else(|| Error::NotJson {
        entry: entry.clone(),
    })?;
    let sources = sources.take();
    Ok(Evaluation { json, sources })
}

/// Resolves relative imports against the importing module, and refuses anything else: a
/// bare name, which would mean a package, or a path that leaves `root`.
struct Confined {
    root: PathBuf,
}

impl Resolver for Confined {
    fn resolve(&mut self, _: &Ctx<'_>, base: &str, name: &str) -> rquickjs::Result<String> {
        let refuse = |why: &str| rquickjs::Error::new_resolving_message(base, name, why);
        if !(name.starts_with("./") || name.starts_with("../")) {
            return Err(refuse("only a relative path can be imported"));
        }
        let from = Path::new(base).parent().unwrap_or(&self.root);
        let path = from
            .join(name)
            .canonicalize()
            .map_err(|error| refuse(&error.to_string()))?;
        if !path.starts_with(&self.root) {
            return Err(refuse(&format!(
                "it is outside {}, the directory of the entry",
                self.root.display()
            )));
        }
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| refuse("the path is not UTF-8"))
    }
}

/// Reads a resolved module from disk, and notes that it did.
struct Recording {
    sources: Rc<RefCell<Vec<PathBuf>>>,
}

impl Loader for Recording {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Module<'js>> {
        let source = fs::read(name)?;
        self.sources.borrow_mut().push(PathBuf::from(name));
        Module::declare(ctx.clone(), name, source)
    }
}

/// The error a failed call into the engine stands for: the exception it left pending, when
/// it left one.
fn caught(ctx: &Ctx<'_>, error: &rquickjs::Error) -> Error {
    if !error.is_exception() {
        return engine(error);
    }
    let thrown = ctx.catch();
    if let Some(exception) = thrown
        .as_object()
        .and_then(|object| Exception::from_object(object.clone()))
    {
        return Error::Exception {
            message: exception.message().unwrap_or_default(),
            stack: exception.stack().unwrap_or_default(),
        };
    }
    // `throw 'text'` throws a value rather than an error, which has no stack.
    let message = thrown
        .as_string()
        .and_then(|text| text.to_string().ok())
        .unwrap_or_else(|| format!("{thrown:?}"));
    Error::Exception {
        message,
        stack: String::new(),
    }
}

fn engine(error: &rquickjs::Error) -> Error {
    Error::Engine(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, source) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
    }

    fn none() -> Vec<(String, String)> {
        Vec::new()
    }

    #[test]
    fn follows_relative_imports_and_lists_what_it_read() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                (
                    "map.js",
                    "import layer from './layers/a.js';\nexport default {layers: [layer]};",
                ),
                (
                    "layers/a.js",
                    "import {red} from '../theme.js';\nexport default {id: 'a', color: red};",
                ),
                ("theme.js", "export const red = 'rgb(255, 0, 0)';"),
            ],
        );
        let evaluation = evaluate(&dir.path().join("map.js"), none()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&evaluation.json).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"layers": [{"id": "a", "color": "rgb(255, 0, 0)"}]})
        );
        let root = dir.path().canonicalize().unwrap();
        let mut sources = evaluation.sources;
        sources.sort();
        assert_eq!(
            sources,
            ["layers/a.js", "map.js", "theme.js"].map(|name| root.join(name))
        );
    }

    #[test]
    fn reads_env_as_a_global() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[(
                "map.js",
                "export default {theme: typeof env !== 'undefined' && env.THEME || 'default'};",
            )],
        );
        let entry = dir.path().join("map.js");
        let theme = |env: Vec<(String, String)>| evaluate(&entry, env).unwrap().json;
        assert_eq!(theme(none()), r#"{"theme":"default"}"#);
        assert_eq!(
            theme(vec![("THEME".to_owned(), "dark".to_owned())]),
            r#"{"theme":"dark"}"#
        );
    }

    #[test]
    fn refuses_imports_that_leave_the_entry_directory_or_name_a_package() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("secret.js", "export default {};"),
                (
                    "map/escape.js",
                    "import s from '../secret.js'; export default s;",
                ),
                (
                    "map/package.js",
                    "import p from 'lodash'; export default p;",
                ),
            ],
        );
        for entry in ["map/escape.js", "map/package.js"] {
            let error = evaluate(&dir.path().join(entry), none()).unwrap_err();
            assert!(matches!(error, Error::Exception { .. }), "{entry}: {error}");
        }
    }

    #[test]
    fn a_throw_names_the_module_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("map.js", "import b from './broken.js'; export default b;"),
                (
                    "broken.js",
                    "\n\nthrow new Error('no such colour');\nexport default 1;",
                ),
            ],
        );
        let Error::Exception { message, stack } =
            evaluate(&dir.path().join("map.js"), none()).unwrap_err()
        else {
            panic!("not an exception");
        };
        assert_eq!(message, "no such colour");
        assert!(stack.contains("broken.js"), "{stack}");
    }

    #[test]
    fn a_syntax_error_is_an_exception() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &[("map.js", "export default {;")]);
        let error = evaluate(&dir.path().join("map.js"), none()).unwrap_err();
        assert!(matches!(error, Error::Exception { .. }), "{error}");
    }

    #[test]
    fn an_export_json_cannot_hold_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("function.js", "export default () => 1;"),
                ("undefined.js", "export default undefined;"),
                ("missing.js", "export const layers = [];"),
            ],
        );
        for entry in ["function.js", "undefined.js", "missing.js"] {
            let error = evaluate(&dir.path().join(entry), none()).unwrap_err();
            assert!(matches!(error, Error::NotJson { .. }), "{entry}: {error}");
        }
    }

    #[test]
    fn a_missing_entry_is_a_read_error() {
        let dir = tempfile::tempdir().unwrap();
        let error = evaluate(&dir.path().join("map.js"), none()).unwrap_err();
        assert!(matches!(error, Error::Read { .. }), "{error}");
    }
}
