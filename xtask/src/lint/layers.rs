//! `cargo xtask lint-layers` — a layer of the library names only the layers below it (ADR 0009,
//! point 5).
//!
//! [`LAYERS`] is the layering of `CLAUDE.md` as a table; a layer may use whatever is below it,
//! directly or through another layer. The lint reads every Rust file of a layer's source, its unit
//! tests included, and refuses a path that leads to any other layer:
//!
//! - `dcmkit_net::…`, and `use dcmkit_net;` or `extern crate dcmkit_net;`, renamed or not;
//! - `crate::net::…`, `use crate::{net::{…}, …}` and a `super::` chain that climbs out of the
//!   layer, where the layers are modules of one crate;
//! - there also the crate's root itself, by `use crate::*`, `use super as root` or an item that
//!   belongs to no layer: it leads to every layer, so it would hide which one is used.
//!
//! [`LAYOUT`] says where the layers are, and whether each is a crate or all are modules of one. The
//! same code reads both: a path is followed from the root of the library, of which a layer that is
//! a crate knows only its own part.
//!
//! Integration tests, benchmarks and examples are not read: they are applications of the library,
//! and may use any layer. Doc tests are too, and like every comment and string they are not read.
//!
//! The lint reads tokens, not the program rustc sees. What it does not find:
//! - a path a macro puts together (`crate::$layer::X`), or one in a string that a macro reads as
//!   code (`#[serde(with = "…")]`);
//! - a file included by `include!`, where that lies outside the layer's source. A module moved by
//!   `#[path = "…"]` is read, but its `super::` is followed from where the file lies;
//! - the use of a higher layer without naming it, by a method of a value whose type is inferred.
//!   Some path of the layer names where such a value comes from, and that one is found;
//! - a macro of a higher layer called by its bare name, in the scope that `#[macro_use]` gives it;
//! - where the layers are modules, what `lib.rs` itself holds: an inline `mod x { … }` there is
//!   neither read nor reported as missing from the table;
//! - a directory named `target`, which is skipped as build output.
//!
//! An import under another name is no gap: the import itself is refused, or it leads to a layer
//! below, which names none above.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use super::relative;
use crate::collect_rs_files;

/// The layers, each with those directly below it, as the layering line of `CLAUDE.md` has them.
/// A layer comes after those it names, so that there is no cycle.
const LAYERS: &[(&str, &[&str])] = &[
    ("core", &[]),
    ("dictionary", &["core"]),
    ("encoding", &["dictionary"]),
    ("object", &["encoding"]),
    ("parser", &["object"]),
    ("iod", &["dictionary"]),
    ("codecs", &["parser", "iod"]),
    ("net", &["parser"]),
    ("validate", &["object", "iod"]),
    ("query", &["object", "iod"]),
    ("services", &["codecs", "net", "query"]),
    ("deid", &["parser", "iod"]),
    ("fileset", &["parser", "iod"]),
];

/// Where the layers are in this repository.
const LAYOUT: Layout = Layout {
    parent: "crates/dcmkit/src",
    prefix: "",
    source: "",
    layer_is_crate: false,
    others: &[("lib", "the root of the crate")],
};

/// The crates of this repository that any layer may name in its unit tests, each with its reason.
const HELPERS: &[(&str, &str)] = &[("dcmkit_test_support", "it uses no layer itself")];

/// Where the layers are: `<parent>/<prefix><layer>/<source>`.
struct Layout {
    parent: &'static str,
    prefix: &'static str,
    source: &'static str,
    /// Whether each layer is a crate. Otherwise they are modules at the root of one.
    layer_is_crate: bool,
    /// What else `parent` holds, by its name (a module's file without `.rs`), each with the reason
    /// why it is no layer.
    others: &'static [(&'static str, &'static str)],
}

/// What the lint read, and what it refuses.
struct Scan {
    files: usize,
    /// `<file>:<line>: <message>`, by layer, file and line.
    offenders: Vec<String>,
}

pub fn run(root: &Path) -> ExitCode {
    let scan = match scan(root, &LAYOUT) {
        Ok(scan) => scan,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if scan.offenders.is_empty() {
        println!(
            "layer lint OK: {} layer(s), {} Rust file(s); each uses only the layers below it",
            LAYERS.len(),
            scan.files
        );
        return ExitCode::SUCCESS;
    }
    eprintln!(
        "paths against the layering of CLAUDE.md ({}):",
        scan.offenders.len()
    );
    for offender in &scan.offenders {
        eprintln!("  - {offender}");
    }
    ExitCode::FAILURE
}

/// Reads the source of every layer under `root`. An error if a layer has none, or if something
/// beside the layers is neither a layer nor listed as something else.
fn scan(root: &Path, layout: &Layout) -> Result<Scan, String> {
    let parent = root.join(layout.parent);
    check_members(&parent, layout)?;

    let mut scan = Scan {
        files: 0,
        offenders: Vec::new(),
    };
    for (layer, _) in LAYERS {
        let name = format!("{}{layer}", layout.prefix);
        let source = parent.join(&name).join(layout.source);
        let mut files = Vec::new();
        collect_rs_files(&source, &mut files);
        // A module's own file may lie beside its directory.
        let beside = parent.join(format!("{name}.rs"));
        if beside.is_file() {
            files.push(beside);
        }
        if files.is_empty() {
            return Err(format!(
                "layer {layer} has no source at {}/{name}; update LAYERS in \
                 xtask/src/lint/layers.rs",
                layout.parent
            ));
        }
        files.sort();
        for file in &files {
            let text = fs::read_to_string(file)
                .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
            let module = module_of(layer, file.strip_prefix(&source).ok());
            for (line, message) in check(layer, layout.layer_is_crate, module, &text) {
                let file = relative(root, file);
                scan.offenders.push(format!("{file}:{line}: {message}"));
            }
        }
        scan.files += files.len();
    }
    Ok(scan)
}

/// Checks that what lies in `parent` is a layer or listed as something else, and that everything
/// listed is there.
fn check_members(parent: &Path, layout: &Layout) -> Result<(), String> {
    let entries =
        fs::read_dir(parent).map_err(|e| format!("cannot read {}: {e}", parent.display()))?;
    let mut members: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            if layout.layer_is_crate {
                path.join("Cargo.toml").is_file()
            } else {
                path.is_dir() || path.extension().is_some_and(|x| x == "rs")
            }
        })
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.trim_end_matches(".rs").to_string()
        })
        .collect();
    members.sort();
    for member in &members {
        let layer = member.strip_prefix(layout.prefix);
        if !layer.is_some_and(is_layer) && !layout.others.iter().any(|(other, _)| other == member) {
            return Err(format!(
                "{}/{member} is neither a layer nor listed as something else: add it to LAYERS or \
                 LAYOUT in xtask/src/lint/layers.rs, and a layer to CLAUDE.md",
                layout.parent
            ));
        }
    }
    for (other, _) in layout.others {
        if !members.iter().any(|member| member == other) {
            return Err(format!(
                "{}/{other} does not exist; update LAYOUT in xtask/src/lint/layers.rs",
                layout.parent
            ));
        }
    }
    Ok(())
}

fn is_layer(name: &str) -> bool {
    LAYERS.iter().any(|(layer, _)| *layer == name)
}

/// Whether `other` is below `layer`, directly or through another layer.
fn is_below(layer: &str, other: &str) -> bool {
    LAYERS
        .iter()
        .filter(|(name, _)| *name == layer)
        .flat_map(|(_, below)| *below)
        .any(|below| *below == other || is_below(below, other))
}

/// The path, from the root of the library, of the module in `file`: its path in the source of
/// `layer`, or `None` for the layer's own file beside its directory.
fn module_of(layer: &str, file: Option<&Path>) -> Vec<String> {
    let mut module = vec![layer.to_string()];
    let path = file.map(|file| file.with_extension("")).unwrap_or_default();
    module.extend(path.iter().map(|part| part.to_string_lossy().into_owned()));
    let is_root = module.len() == 2 && module[1] == "lib";
    if is_root || (module.len() > 1 && module.last().is_some_and(|name| name == "mod")) {
        module.pop();
    }
    module
}

/// The paths in `text`, the file of `module` in `layer`, that the layering refuses: the line of
/// each, and why.
fn check(
    layer: &str,
    layer_is_crate: bool,
    module: Vec<String>,
    text: &str,
) -> Vec<(usize, String)> {
    let mut reader = Reader {
        tokens: tokens(text),
        layer,
        layer_is_crate,
        module,
        refused: Vec::new(),
    };
    reader.read();
    reader.refused
}

/// How far a path has been followed.
#[derive(Clone)]
enum At {
    /// Before its first segment.
    Start,
    /// In a module of the reader's own layer, or, with no segment, at the root of the library.
    Module(Vec<String>),
    /// Where the rest of it does not matter: in a layer already judged, or outside the library.
    Settled,
}

/// Follows the paths in the tokens of one file.
struct Reader<'a> {
    tokens: Vec<Token>,
    layer: &'a str,
    layer_is_crate: bool,
    /// The module the reader is in, from the root of the library: that of the file, and the inline
    /// modules around the current token.
    module: Vec<String>,
    refused: Vec<(usize, String)>,
}

impl Reader<'_> {
    /// The text of token `i`, empty past the end.
    fn text(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |token| &token.text)
    }

    fn line(&self, i: usize) -> usize {
        self.tokens.get(i).map_or(0, |token| token.line)
    }

    /// Whether a variable of a macro, `$name`, is at token `i`. `$crate` is none: it is `crate`.
    fn is_variable(&self, i: usize) -> bool {
        self.text(i) == "$" && is_name(self.text(i + 1)) && self.text(i + 1) != "crate"
    }

    fn read(&mut self) {
        // For each open brace, whether it opened an inline module.
        let mut braces = Vec::new();
        let mut i = 0;
        while i < self.tokens.len() {
            match self.text(i) {
                "mod" if is_name(self.text(i + 1)) && self.text(i + 2) == "{" => {
                    self.module.push(plain(self.text(i + 1)).to_string());
                    braces.push(true);
                    i += 3;
                }
                // The same in the body of a macro, named by a variable of it.
                "mod" if self.is_variable(i + 1) && self.text(i + 3) == "{" => {
                    self.module.push(format!("${}", self.text(i + 2)));
                    braces.push(true);
                    i += 4;
                }
                _ if self.is_variable(i) => i += 2,
                "{" => {
                    braces.push(false);
                    i += 1;
                }
                "}" => {
                    if braces.pop() == Some(true) {
                        self.module.pop();
                    }
                    i += 1;
                }
                // Not the `use<'a, T>` of a type's captures.
                "use" if self.text(i + 1) != "<" => i = self.path(i + 1, At::Start, true),
                "extern" if self.text(i + 1) == "crate" => {
                    if self.text(i + 2) == "self" {
                        self.end(&self.crate_root(), i + 2);
                        i += 3;
                    } else {
                        i = self.path(i + 2, At::Start, true);
                    }
                }
                name if is_head(plain(name)) && self.text(i + 1) == "::" => {
                    i = self.path(i, At::Start, false);
                }
                _ => i += 1,
            }
        }
    }

    /// Follows the path at token `i` from `at`, with every branch of its groups, and returns the
    /// token after it. `import`: whether it is one of a `use`.
    fn path(&mut self, mut i: usize, mut at: At, import: bool) -> usize {
        loop {
            match self.text(i) {
                "::" => i += 1,
                "{" => return self.branches(i + 1, "}", &at, import),
                "$" if self.text(i + 1) == "crate" => i += 1,
                // What a variable of a macro stands for is not known, nor where it leads.
                "$" if self.is_variable(i) => {
                    at = At::Settled;
                    i += 1;
                }
                // A repetition, `$(…),*`: its separator, if any, and its operator end it.
                "$" if self.text(i + 1) == "(" => {
                    i = self.branches(i + 2, ")", &at, import);
                    i += if matches!(self.text(i), "*" | "+" | "?") {
                        1
                    } else {
                        2
                    };
                    at = At::Settled;
                    if self.text(i) != "::" {
                        return i;
                    }
                }
                name if name == "*" || is_name(name) => {
                    at = self.step(at, i);
                    i += 1;
                    if self.text(i) != "::" {
                        if import {
                            self.end(&at, i - 1);
                            if self.text(i) == "as" {
                                i += if self.is_variable(i + 1) { 3 } else { 2 };
                            }
                        }
                        return i;
                    }
                }
                _ => return i,
            }
        }
    }

    /// Follows each path from token `i` to the `close` of their group, and returns the token after
    /// it.
    fn branches(&mut self, mut i: usize, close: &str, at: &At, import: bool) -> usize {
        while i < self.tokens.len() && self.text(i) != close {
            // Past a comma, or a token that starts no path.
            i = self.path(i, at.clone(), import).max(i + 1);
        }
        i + 1
    }

    /// Follows the segment at token `i`, and judges the layer it leads to.
    fn step(&mut self, at: At, i: usize) -> At {
        let segment = plain(self.text(i)).to_string();
        match (at, segment.as_str()) {
            (At::Start, "crate") => self.crate_root(),
            (At::Start, "self") => At::Module(self.module.clone()),
            (At::Start, "super") => parent(self.module.clone()),
            // The library under its own name; above a layer that is a crate.
            (At::Start, "dcmkit") if !self.layer_is_crate => At::Module(Vec::new()),
            (At::Start, name) => {
                if is_head(name) && !HELPERS.iter().any(|(helper, _)| *helper == name) {
                    let layer = name.strip_prefix("dcmkit_").filter(|layer| is_layer(layer));
                    self.judge(layer.unwrap_or(name), i);
                }
                At::Settled
            }
            (At::Module(module), "self") => At::Module(module),
            (At::Module(module), "super") => parent(module),
            (At::Module(module), "*") if module.is_empty() => At::Module(module),
            (At::Module(module), name) => {
                if module.is_empty() {
                    self.judge(name, i);
                }
                At::Settled
            }
            (At::Settled, _) => At::Settled,
        }
    }

    /// The root of the crate the layer is in.
    fn crate_root(&self) -> At {
        At::Module(if self.layer_is_crate {
            vec![self.layer.to_string()]
        } else {
            Vec::new()
        })
    }

    /// Refuses `name`, a member of the library named by token `i`, unless it is this layer or one
    /// below it.
    fn judge(&mut self, name: &str, i: usize) {
        if name == self.layer || is_below(self.layer, name) {
            return;
        }
        let why = if is_layer(name) {
            "which is not below it in the layering"
        } else {
            "which is no layer"
        };
        self.refuse(i, format!("`{}` uses `{name}`, {why}", self.layer));
    }

    /// Refuses an import that ends at the root of the library, with token `i`.
    fn end(&mut self, at: &At, i: usize) {
        if matches!(at, At::Module(module) if module.is_empty()) {
            let message = format!(
                "`{}` imports the root of the library, which leads to every layer",
                self.layer
            );
            self.refuse(i, message);
        }
    }

    fn refuse(&mut self, i: usize, message: String) {
        self.refused.push((self.line(i), message));
    }
}

/// The module `module` is in.
fn parent(mut module: Vec<String>) -> At {
    module.pop();
    At::Module(module)
}

/// Whether a path that starts with `name` may lead to a layer: the keywords, and the crates of
/// this repository.
fn is_head(name: &str) -> bool {
    matches!(name, "crate" | "self" | "super" | "dcmkit") || name.starts_with("dcmkit_")
}

/// Whether a token is an identifier or keyword.
fn is_name(token: &str) -> bool {
    token.starts_with(is_name_start)
}

/// An identifier without the `r#` of a raw one.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn is_name_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_name_part(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// An identifier or keyword (a raw one with its `r#`), `::`, or another character of the source.
struct Token {
    text: String,
    line: usize,
}

/// The tokens of `text` with their lines, without what holds no path: comments, literals and
/// lifetimes.
fn tokens(text: &str) -> Vec<Token> {
    let mut source = Source {
        chars: text.chars().collect(),
        at: 0,
        line: 1,
    };
    let mut tokens = Vec::new();
    while let Some(c) = source.peek(0) {
        let line = source.line;
        let text = match (c, source.peek(1)) {
            ('/', Some('/')) => {
                source.skip_while(|c| c != '\n');
                continue;
            }
            ('/', Some('*')) => {
                source.skip_block_comment();
                continue;
            }
            ('"', _) => {
                source.skip_quoted('"');
                continue;
            }
            ('\'', next) => {
                // A lifetime has no closing quote: `'a`, unlike `'a'` and `'\n'`.
                if next == Some('\\') || source.peek(2) == Some('\'') {
                    source.skip_quoted('\'');
                } else {
                    source.skip(1);
                    source.skip_while(is_name_part);
                }
                continue;
            }
            (':', Some(':')) => {
                source.skip(2);
                "::".to_string()
            }
            _ if c.is_ascii_digit() => {
                source.skip_while(is_name_part);
                continue;
            }
            _ if is_name_start(c) => {
                let name = source.skip_while(is_name_part);
                match source.after_name(&name) {
                    AfterName::Literal => continue,
                    AfterName::RawName => {
                        source.skip(1);
                        format!("r#{}", source.skip_while(is_name_part))
                    }
                    AfterName::Other => name,
                }
            }
            _ => {
                source.skip(1);
                if c.is_whitespace() {
                    continue;
                }
                c.to_string()
            }
        };
        tokens.push(Token { text, line });
    }
    tokens
}

/// What follows a name that may be the prefix of a literal.
enum AfterName {
    /// The name was the prefix of a literal, now skipped.
    Literal,
    /// The name was the `r` of a raw identifier.
    RawName,
    Other,
}

/// The characters of a file, and the place in it.
struct Source {
    chars: Vec<char>,
    at: usize,
    line: usize,
}

impl Source {
    /// The character `ahead` of the next one.
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn skip(&mut self, count: usize) {
        for _ in 0..count {
            if self.peek(0) == Some('\n') {
                self.line += 1;
            }
            self.at += 1;
        }
    }

    /// Skips the characters that `skipped` accepts, and returns them.
    fn skip_while(&mut self, skipped: impl Fn(char) -> bool) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek(0).filter(|c| skipped(*c)) {
            text.push(c);
            self.skip(1);
        }
        text
    }

    /// Skips a block comment, and those nested in it.
    fn skip_block_comment(&mut self) {
        let mut depth = 0;
        while self.peek(0).is_some() {
            match (self.peek(0), self.peek(1)) {
                (Some('/'), Some('*')) => {
                    depth += 1;
                    self.skip(2);
                }
                (Some('*'), Some('/')) => {
                    depth -= 1;
                    self.skip(2);
                    if depth == 0 {
                        return;
                    }
                }
                _ => self.skip(1),
            }
        }
    }

    /// Skips a string or character literal from its opening `quote`, escapes included.
    fn skip_quoted(&mut self, quote: char) {
        self.skip(1);
        while let Some(c) = self.peek(0) {
            self.skip(if c == '\\' { 2 } else { 1 });
            if c == quote {
                return;
            }
        }
    }

    /// Skips the literal that `name`, just read, is the prefix of (`b'x'`, `c"…"`, `br#"…"#`), or
    /// tells whether it starts a raw identifier.
    fn after_name(&mut self, name: &str) -> AfterName {
        match (name, self.peek(0)) {
            ("b", Some('\'')) => self.skip_quoted('\''),
            ("b" | "c", Some('"')) => self.skip_quoted('"'),
            ("r" | "br" | "cr", Some('"' | '#')) => {
                let hashes = (0..).take_while(|i| self.peek(*i) == Some('#')).count();
                if self.peek(hashes) != Some('"') {
                    return if name == "r" && self.peek(1).is_some_and(is_name_start) {
                        AfterName::RawName
                    } else {
                        AfterName::Other
                    };
                }
                self.skip(hashes + 1);
                // To the quote with as many hashes as the opening one.
                while let Some(c) = self.peek(0) {
                    self.skip(1);
                    if c == '"' && (0..hashes).all(|i| self.peek(i) == Some('#')) {
                        self.skip(hashes);
                        break;
                    }
                }
            }
            _ => return AfterName::Other,
        }
        AfterName::Literal
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{LAYERS, LAYOUT, Layout, check, is_below, module_of, scan, tokens};
    use crate::lint::tests::scratch_repo;

    /// The layers as crates of their own, as they were, and as one of them may be again (ADR 0009,
    /// point 7).
    const CRATES: Layout = Layout {
        parent: "crates",
        prefix: "dcmkit-",
        source: "src",
        layer_is_crate: true,
        others: &[
            ("dcmkit", "the facade, which re-exports every layer"),
            (
                "dcmkit-edit-oracle",
                "a test helper, built on the layers up to the parser",
            ),
            ("dcmkit-test-support", "a test helper, built on no layer"),
        ],
    };

    /// The line of each path refused in `text`, a file of `module`, and the layer or other thing
    /// it leads to (`*` for the root of the library).
    fn refused(layer_is_crate: bool, module: &str, text: &str) -> Vec<(usize, String)> {
        let module: Vec<String> = module.split("::").map(str::to_string).collect();
        let layer = module[0].clone();
        check(&layer, layer_is_crate, module, text)
            .into_iter()
            .map(|(line, message)| {
                let names: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
                assert_eq!(names[0], layer, "{message}");
                (line, (*names.get(1).unwrap_or(&"*")).to_string())
            })
            .collect()
    }

    fn in_crate(module: &str, text: &str) -> Vec<(usize, String)> {
        refused(true, module, text)
    }

    fn in_module(module: &str, text: &str) -> Vec<(usize, String)> {
        refused(false, module, text)
    }

    fn found(expected: &[(usize, &str)]) -> Vec<(usize, String)> {
        expected
            .iter()
            .map(|(line, name)| (*line, (*name).to_string()))
            .collect()
    }

    /// The table puts below each layer what `CLAUDE.md` does.
    #[test]
    fn the_table_is_the_layering_of_claude_md() {
        let expected: &[(&str, &[&str])] = &[
            ("core", &[]),
            ("dictionary", &["core"]),
            ("encoding", &["core", "dictionary"]),
            ("object", &["core", "dictionary", "encoding"]),
            ("parser", &["core", "dictionary", "encoding", "object"]),
            ("iod", &["core", "dictionary"]),
            (
                "codecs",
                &["core", "dictionary", "encoding", "object", "parser", "iod"],
            ),
            (
                "net",
                &["core", "dictionary", "encoding", "object", "parser"],
            ),
            (
                "validate",
                &["core", "dictionary", "encoding", "object", "iod"],
            ),
            (
                "query",
                &["core", "dictionary", "encoding", "object", "iod"],
            ),
            (
                "services",
                &[
                    "core",
                    "dictionary",
                    "encoding",
                    "object",
                    "parser",
                    "iod",
                    "codecs",
                    "net",
                    "query",
                ],
            ),
            (
                "deid",
                &["core", "dictionary", "encoding", "object", "parser", "iod"],
            ),
            (
                "fileset",
                &["core", "dictionary", "encoding", "object", "parser", "iod"],
            ),
        ];
        assert_eq!(expected.len(), LAYERS.len());
        for (i, (layer, direct)) in LAYERS.iter().enumerate() {
            // A layer comes after those below it, so `is_below` ends.
            for below in *direct {
                assert!(
                    LAYERS[..i].iter().any(|(name, _)| name == below),
                    "{layer} is before {below}"
                );
            }
            let below: Vec<&str> = LAYERS
                .iter()
                .map(|(other, _)| *other)
                .filter(|other| is_below(layer, other))
                .collect();
            assert_eq!((*layer, below.as_slice()), expected[i]);
        }
    }

    #[test]
    fn refuses_a_crate_that_is_not_below() {
        let text = "use dcmkit_core::Tag;\n\
                    use dcmkit_parser::{ReadOptions, read_file};\n\
                    fn f() -> dcmkit_net::Pdu { ::dcmkit_validate::validate() }\n\
                    use dcmkit_query as q;\n\
                    use {std::fmt, dcmkit_deid};\n\
                    extern crate dcmkit_fileset as f;\n\
                    pub use ::dcmkit_services::*;\n\
                    fn g() { r#dcmkit_net::g() }\n";
        assert_eq!(
            in_crate("object::element", text),
            found(&[
                (2, "parser"),
                (3, "net"),
                (3, "validate"),
                (4, "query"),
                (5, "deid"),
                (6, "fileset"),
                (7, "services"),
                (8, "net"),
            ])
        );
        // Beside each other, neither below the other.
        assert_eq!(
            in_crate("iod", "use dcmkit_encoding::Vr;"),
            found(&[(1, "encoding")])
        );
        assert_eq!(
            in_crate("encoding", "use dcmkit_iod::Iod;"),
            found(&[(1, "iod")])
        );
    }

    #[test]
    fn allows_the_crates_below_and_what_is_no_layer() {
        // The layers directly below, those below these, its own modules, whatever their name,
        // Rust's `core`, and the helper of the unit tests.
        let text = "use dcmkit_net::Pdu;\n\
                    use dcmkit_iod::{Iod, query::Level};\n\
                    use crate::{net::Local, validate};\n\
                    use super::{deid, super::fileset};\n\
                    use core::fmt;\n\
                    #[cfg(test)] mod tests { use dcmkit_test_support::cases; use super::*; }\n\
                    extern crate self as dcmkit_services;\n\
                    pub(crate) fn f() { let dcmkit_deid = 1; g(dcmkit_deid) }\n";
        assert_eq!(in_crate("services::store::scu", text), found(&[]));
    }

    #[test]
    fn refuses_the_facade_the_oracle_and_an_unknown_crate() {
        let text = "use dcmkit::core::Tag;\n\
                    use dcmkit_edit_oracle::changes;\n\
                    use dcmkit_unlisted::Rle;\n";
        assert_eq!(
            in_crate("deid", text),
            found(&[
                (1, "dcmkit"),
                (2, "dcmkit_edit_oracle"),
                (3, "dcmkit_unlisted")
            ])
        );
    }

    #[test]
    fn refuses_a_module_that_is_not_below() {
        let text = "use crate::core::Tag;\n\
                    use crate::parser::{ReadOptions, read_file};\n\
                    fn f() -> crate::net::Pdu { dcmkit::validate::validate() }\n\
                    use crate::query as q;\n\
                    macro_rules! m { () => { $crate::deid::apply() } }\n\
                    use crate::r#fileset::Record;\n";
        assert_eq!(
            in_module("object::element", text),
            found(&[
                (2, "parser"),
                (3, "net"),
                (3, "validate"),
                (4, "query"),
                (5, "deid"),
                (6, "fileset"),
            ])
        );
    }

    /// `$crate` is the library's root in an import too, at its start and in a group.
    #[test]
    fn follows_the_crate_of_a_macro() {
        let text = "macro_rules! m { () => {\n\
                    use $crate::*;\n\
                    use $crate::{self as r};\n\
                    use $crate::net as n;\n\
                    use {$crate::parser::X, std::fmt, $crate::core::Tag};\n\
                    use $crate::{core as c, dictionary::X as Y};\n\
                    } }\n";
        assert_eq!(
            in_module("object", text),
            found(&[(2, "*"), (3, "*"), (4, "net"), (5, "parser")])
        );
        assert_eq!(in_crate("object", text), found(&[]));
    }

    /// What a variable of a macro stands for is not judged, and what follows it is.
    #[test]
    fn skips_the_variables_of_a_macro() {
        let text = "macro_rules! m { ($name:ident, $($item:ident),*) => {\n\
                    use $name::{a, b as c};\n\
                    use crate::$name::X;\n\
                    use crate::{$name::X, core as $name, encoding::Y, $($item),*};\n\
                    use crate::{$($item as d,)* net::Z};\n\
                    use crate::{$(parser::$item),+};\n\
                    use $($item)::*;\n\
                    $name::net::f(); crate::query::g();\n\
                    } }\n";
        assert_eq!(
            in_module("object", text),
            found(&[(5, "net"), (6, "parser"), (8, "query")])
        );
    }

    /// A module that a macro names is one all the same.
    #[test]
    fn counts_the_module_a_macro_names() {
        let text = "macro_rules! m { ($name:ident) => { mod $name {\n\
                    use super::net::A;\n\
                    use super::super::net::B;\n\
                    } } }\n\
                    use super::net::C;\n";
        assert_eq!(in_module("object", text), found(&[(3, "net"), (5, "net")]));
    }

    #[test]
    fn allows_the_modules_below_and_its_own() {
        let text = "use crate::net::Pdu;\n\
                    use crate::{core::{Tag, Uid}, iod::query::Level, services::store};\n\
                    use super::{deid, super::object::Dataset};\n\
                    pub(crate) mod a;\n\
                    pub(in crate::services) struct S;\n\
                    pub(in super::super) struct T;\n\
                    pub(super) fn f<'a>() -> impl Sized + use<'a> {}\n";
        assert_eq!(in_module("services::store", text), found(&[]));
    }

    /// A path of a nested group is named by the line of its layer.
    #[test]
    fn follows_nested_groups_over_lines() {
        let group = "{\n    core::{Tag, Uid},\n    net::{\n        self,\n        pdu::{A, B},\n    \
                     },\n    object::*,\n    query::{Key as K, Level}, services\n};\n";
        assert_eq!(
            in_module("parser", &format!("use crate::{group}")),
            found(&[(3, "net"), (8, "query"), (8, "services")])
        );
        assert_eq!(
            in_module(
                "parser::read",
                &format!("pub(crate) use super::super::{group}")
            ),
            found(&[(3, "net"), (8, "query"), (8, "services")])
        );
        assert_eq!(
            in_crate(
                "parser",
                "use {\n    dcmkit_core::{Tag, Uid},\n    dcmkit_net::{self, pdu::{A, B}},\n    \
                 std::{fmt, io},\n    dcmkit_query,\n};\n"
            ),
            found(&[(3, "net"), (5, "query")])
        );
    }

    /// `super` leaves the layer only from its root, counted through the inline modules.
    #[test]
    fn follows_super_out_of_the_layer() {
        let text = "use super::net::A;\n\
                    use super::super::net::B;\n\
                    mod inline {\n\
                        fn f() { if true { super::super::super::net::c() } }\n\
                        use super::super::net::D;\n\
                    }\n\
                    fn g() { self::super::super::net::e(); super::super::object::f() }\n";
        assert_eq!(
            in_module("parser::read", text),
            found(&[(2, "net"), (4, "net"), (7, "net")])
        );
        assert_eq!(in_crate("parser::read", "use super::net::A;"), found(&[]));
    }

    /// An import of the library's root, or of an item there, would hide the layer that is used.
    #[test]
    fn refuses_the_root_of_the_library() {
        let text = "use crate::*;\n\
                    use super as root;\n\
                    use crate::{self as all, core::Tag};\n\
                    extern crate self as me;\n\
                    use crate::read_file;\n\
                    use dcmkit::*;\n";
        assert_eq!(
            in_module("object", text),
            found(&[
                (1, "*"),
                (2, "*"),
                (3, "*"),
                (4, "*"),
                (5, "read_file"),
                (6, "*")
            ])
        );
        // The root of a crate that is one layer leads to that layer only.
        let text = "use crate::*;\nuse crate::{self as all};\nmod a { use super::*; }\n";
        assert_eq!(in_crate("object", text), found(&[]));
    }

    #[test]
    fn skips_comments_and_literals() {
        let text = r####"//! [`dcmkit_net::Pdu`]
/// crate::net::A
/* dcmkit_net::B /* crate::net::C */ dcmkit_net::D */
const S: &str = "dcmkit_net::E \" crate::net::F \\";
const R: &str = r#"dcmkit_net::G " crate::net::H"#;
const B: &[u8] = b"crate::net::I"; const C: &CStr = c"crate::net::J";
const BR: &[u8] = br##"crate::net::K "# crate::net::L"##;
const Q: [char; 3] = ['"', '\'', '\u{22}']; const N: u8 = b'"';
fn f<'a>(x: &'a str, c: char) -> bool { c == 'a' || 1usize == 0x1F }
const M: &str = "over
lines"; use crate::net::Found;
"####;
        assert_eq!(in_module("object", text), found(&[(11, "net")]));
        assert_eq!(in_crate("object", text), found(&[]));
    }

    #[test]
    fn reads_the_tokens_of_a_path() {
        let text = |source: &str| {
            let tokens = tokens(source).into_iter().map(|token| token.text);
            tokens.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(
            text("a::<'b, T>::r#use(r, 1.0e3, 'c')"),
            "a :: < , T > :: r#use ( r , . , )"
        );
        // Text that ends inside a literal or comment ends there.
        for open in ["a \"b", "a 'b", "a '\\", "a r#\"b\"", "a /* /* */ b"] {
            assert_eq!(text(open), "a", "{open}");
        }
    }

    #[test]
    fn finds_the_module_of_a_file() {
        let module = |file| module_of("object", file).join("::");
        assert_eq!(module(None), "object");
        for (file, expected) in [
            ("lib.rs", "object"),
            ("mod.rs", "object"),
            ("json.rs", "object::json"),
            ("json/mod.rs", "object::json"),
            ("json/lib.rs", "object::json::lib"),
            ("json/decode/tests.rs", "object::json::decode::tests"),
        ] {
            assert_eq!(module(Some(Path::new(file))), expected, "{file}");
        }
    }

    /// The files of a complete library in the layout of this repository ([`LAYOUT`]), or in
    /// [`CRATES`].
    fn library(modules: bool) -> Vec<(String, String)> {
        let mut files = Vec::new();
        for (layer, _) in LAYERS {
            if modules {
                files.push((format!("crates/dcmkit/src/{layer}/mod.rs"), String::new()));
            } else {
                files.push((format!("crates/dcmkit-{layer}/Cargo.toml"), String::new()));
                files.push((format!("crates/dcmkit-{layer}/src/lib.rs"), String::new()));
            }
        }
        if modules {
            files.push(("crates/dcmkit/src/lib.rs".into(), "pub mod net;".into()));
        } else {
            for (other, _) in CRATES.others {
                files.push((format!("crates/{other}/Cargo.toml"), String::new()));
            }
        }
        files
    }

    /// What the lint refuses in `files` under a scratch root, or its error.
    fn scan_files(
        name: &str,
        layout: &Layout,
        files: &[(String, String)],
    ) -> Result<Vec<String>, String> {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let root = scratch_repo(name, &files);
        let result = scan(&root, layout);
        let _ = fs::remove_dir_all(&root);
        result.map(|scan| scan.offenders)
    }

    #[test]
    fn names_the_file_the_line_and_both_layers() {
        let mut files = library(false);
        files.extend(
            [
                ("dcmkit-object/src/json/decode.rs", "\nuse dcmkit_net::Pdu;"),
                // Applications of the layer.
                ("dcmkit-object/tests/t.rs", "use dcmkit_net::Pdu;"),
                ("dcmkit-object/benches/b.rs", "use dcmkit_net::Pdu;"),
                ("dcmkit-object/examples/e.rs", "use dcmkit_net::Pdu;"),
            ]
            .map(|(path, text)| (format!("crates/{path}"), text.to_string())),
        );
        assert_eq!(
            scan_files("layers-crates", &CRATES, &files),
            Ok(vec![
                "crates/dcmkit-object/src/json/decode.rs:2: `object` uses `net`, which is not \
                 below it in the layering"
                    .to_string()
            ])
        );

        let mut files = library(true);
        files.extend(
            [
                (
                    "object/json/decode.rs",
                    "\nuse super::super::super::net::Pdu;",
                ),
                // A layer whose own file is beside its directory.
                ("iod.rs", "use super::{core::Tag, object::Dataset};"),
            ]
            .map(|(path, text)| (format!("crates/dcmkit/src/{path}"), text.to_string())),
        );
        assert_eq!(
            scan_files("layers-modules", &LAYOUT, &files),
            Ok(vec![
                "crates/dcmkit/src/object/json/decode.rs:2: `object` uses `net`, which is not \
                 below it in the layering"
                    .to_string(),
                "crates/dcmkit/src/iod.rs:1: `iod` uses `object`, which is not below it in the \
                 layering"
                    .to_string(),
            ])
        );
    }

    #[test]
    fn a_crate_or_module_missing_from_the_table_is_an_error() {
        for (name, layout, new, member) in [
            (
                "layers-new-crate",
                &CRATES,
                "crates/dcmkit-unlisted/Cargo.toml",
                "crates/dcmkit-unlisted",
            ),
            (
                "layers-new-module",
                &LAYOUT,
                "crates/dcmkit/src/unlisted/mod.rs",
                "crates/dcmkit/src/unlisted",
            ),
            (
                "layers-new-file",
                &LAYOUT,
                "crates/dcmkit/src/unlisted.rs",
                "crates/dcmkit/src/unlisted",
            ),
        ] {
            let mut files = library(!layout.layer_is_crate);
            files.push((new.to_string(), String::new()));
            let error = scan_files(name, layout, &files).expect_err("an unknown member");
            assert!(
                error.starts_with(&format!("{member} is neither a layer")),
                "{error}"
            );
        }
    }

    #[test]
    fn an_entry_that_does_not_exist_is_an_error() {
        for (name, layout, gone) in [
            ("layers-gone-crate", &CRATES, "crates/dcmkit-deid"),
            ("layers-gone-other", &CRATES, "crates/dcmkit-edit-oracle"),
            ("layers-gone-module", &LAYOUT, "crates/dcmkit/src/deid"),
        ] {
            let mut files = library(!layout.layer_is_crate);
            files.retain(|(path, _)| !path.starts_with(gone));
            let error = scan_files(name, layout, &files).expect_err("a stale entry");
            assert!(error.contains(gone), "{error}");
        }
    }

    /// This repository follows its layering.
    #[test]
    fn the_layers_of_this_repository_pass() {
        let scan = scan(&crate::repo_root(), &LAYOUT).expect("every layer is there");
        assert!(scan.offenders.is_empty(), "{:#?}", scan.offenders);
        assert!(scan.files > LAYERS.len());
    }
}
