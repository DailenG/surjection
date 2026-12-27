//! Finds the MCP server scripts of a Python project that declares no
//! `[project.scripts]`, by reading its files: a script counts when it
//! creates a server of an MCP SDK and starts it. Nothing is executed or
//! imported. The source is read by a small lexer ([`logical_lines`]), not
//! a full parser: strings and comments are blanked, so an example in a
//! docstring is no evidence.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::skills::SkillFiles;

/// The distributions (and import names) of the Python MCP SDKs.
const SDKS: [&str; 2] = ["mcp", "fastmcp"];
/// SDK classes that are a server; `Server` is the low-level one, which is
/// started on streams the script opens itself (`stdio_server`).
const HIGH_LEVEL: [&str; 2] = ["FastMCP", "MCPServer"];
const LOW_LEVEL: &str = "Server";
const STDIO_HELPER: &str = "stdio_server";
/// Folders whose scripts are not the project's server.
const OTHER_FOLDERS: [&str; 15] = [
    "test",
    "tests",
    "testing",
    "example",
    "examples",
    "sample",
    "samples",
    "demo",
    "demos",
    "doc",
    "docs",
    "benchmark",
    "benchmarks",
    "fixtures",
    "site-packages",
];

static IMPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*import\s+(.+)$").expect("a valid pattern"));
static FROM_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*from\s+(\.*)\s*([\w.]*)\s+import\s+(.+)$").expect("a valid pattern")
});
static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z_][\w.]*)\s*\(").expect("a valid pattern"));
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z_]\w*").expect("a valid pattern"));
static MAIN_GUARD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^if\b.*\b__name__\b").expect("a valid pattern"));
static FUNCTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:async\s+)?def\s+(\w+)").expect("a valid pattern"));
/// `target = callee(`, with an optional annotation.
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*([\w.]+)\s*(?::[^=]+)?=\s*(?:await\s+)?([A-Za-z_][\w.]*)\s*\(")
        .expect("a valid pattern")
});
/// `name: Type`, as in a parameter.
static ANNOTATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\w+)\s*:\s*([A-Za-z_][\w.]*)").expect("a valid pattern"));
static TRANSPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*(?:transport\s*=\s*)?["']([\w-]+)["']|,\s*transport\s*=\s*["']([\w-]+)["']"#)
        .expect("a valid pattern")
});
static INLINE_METADATA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^# /// script\s*$").expect("a valid pattern"));

/// A script that is an MCP server.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Script {
    /// Its path in the folder.
    pub path: String,
    /// Why `uv run <script>` would not give a stdio server, if it would
    /// not.
    pub problem: Option<String>,
}

/// Whether `[project] dependencies` name an MCP SDK. Optional and
/// development dependencies do not count: the launch does not install
/// them.
pub(super) fn depends_on_sdk(project: Option<&toml::Table>) -> bool {
    project
        .and_then(|project| project.get("dependencies"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .any(|requirement| {
            let requirement = requirement.trim();
            let end = requirement
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || "-_.".contains(ch)))
                .unwrap_or(requirement.len());
            SDKS.iter()
                .any(|sdk| requirement[..end].eq_ignore_ascii_case(sdk))
        })
}

/// Whether uv installs the project itself, so its own packages can be
/// imported from anywhere.
fn installs_itself(doc: &toml::Table) -> bool {
    doc.get("tool")
        .and_then(|tool| tool.get("uv"))
        .and_then(|uv| uv.get("package"))
        .and_then(toml::Value::as_bool)
        .unwrap_or_else(|| doc.contains_key("build-system"))
}

/// The MCP server scripts of the project `doc` (its `pyproject.toml`) in
/// `files`, by path. Tests, examples, hidden folders and folders that are
/// projects of their own are left out.
pub(super) fn server_scripts(files: &SkillFiles, doc: &toml::Table) -> Vec<Script> {
    let nested: Vec<&str> = files
        .keys()
        .filter_map(|path| path.strip_suffix("pyproject.toml"))
        .filter(|folder| folder.ends_with('/'))
        .collect();
    files
        .iter()
        .filter(|(path, _)| {
            is_own_script(path) && !nested.iter().any(|folder| path.starts_with(folder))
        })
        .filter_map(|(path, bytes)| {
            let source = std::str::from_utf8(bytes).ok()?;
            // Cheap first: most files never name an SDK.
            if !source.contains("mcp") {
                return None;
            }
            let problem = inspect(files, doc, path, source)?;
            Some(Script {
                path: path.clone(),
                problem,
            })
        })
        .collect()
}

fn is_own_script(path: &str) -> bool {
    let Some(stem) = path.strip_suffix(".py") else {
        return false;
    };
    let mut parts: Vec<&str> = stem.split('/').collect();
    let name = parts.pop().unwrap_or_default().to_ascii_lowercase();
    let other_file = name == "conftest"
        || ["test", "example", "demo"].iter().any(|word| {
            name == *word
                || name.starts_with(&format!("{word}_"))
                || name.ends_with(&format!("_{word}"))
        });
    !other_file
        && !parts.iter().any(|folder| {
            folder.starts_with('.')
                || OTHER_FOLDERS
                    .iter()
                    .any(|other| folder.eq_ignore_ascii_case(other))
        })
}

/// One logical line: brackets and backslashes joined, strings and
/// comments blanked. `code` has the byte offsets of the source.
struct Line<'a> {
    code: &'a str,
    source: &'a str,
}

/// `source` with comments and the contents of strings as spaces, and the
/// line ends inside brackets, strings and after a backslash too: what is
/// left between two line ends is one logical line. Byte offsets are kept.
fn blank(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = bytes.to_vec();
    let mut depth = 0usize;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'#' => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    out[at] = b' ';
                    at += 1;
                }
            }
            quote @ (b'"' | b'\'') => {
                let triple = bytes[at..].starts_with(&[quote; 3]);
                let width = if triple { 3 } else { 1 };
                at += width;
                while at < bytes.len() {
                    if bytes[at..].starts_with(&[quote; 3][..width]) {
                        at += width;
                        break;
                    }
                    if bytes[at] == b'\n' && !triple {
                        // Unterminated: the next line is code again.
                        break;
                    }
                    if bytes[at] == b'\\' && at + 1 < bytes.len() {
                        out[at] = b' ';
                        at += 1;
                    }
                    out[at] = b' ';
                    at += 1;
                }
            }
            b'\\' if matches!(bytes.get(at + 1), Some(b'\n' | b'\r')) => {
                out[at] = b' ';
                at += 1;
                while matches!(bytes.get(at), Some(b'\r' | b'\n')) {
                    let end = bytes[at] == b'\n';
                    out[at] = b' ';
                    at += 1;
                    if end {
                        break;
                    }
                }
            }
            byte => {
                match byte {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                    b'\n' if depth > 0 => out[at] = b' ',
                    _ => {}
                }
                at += 1;
            }
        }
    }
    // Only whole characters were replaced (ASCII, or all of a string).
    String::from_utf8(out).unwrap_or_default()
}

fn logical_lines<'a>(source: &'a str, code: &'a str) -> Vec<Line<'a>> {
    let mut start = 0;
    code.split('\n')
        .map(|line| {
            let range = start..start + line.len();
            start = range.end + 1;
            Line {
                code: line,
                source: &source[range],
            }
        })
        .collect()
}

impl Line<'_> {
    fn indent(&self) -> usize {
        self.code.len() - self.code.trim_start().len()
    }

    fn is_blank(&self) -> bool {
        self.code.trim().is_empty()
    }
}

/// Each function with the lines from its `def` to its end.
fn functions<'a>(lines: &[Line<'a>]) -> Vec<(&'a str, Range<usize>)> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| {
            let name = FUNCTION.captures(line.code)?.get(1)?.as_str();
            let end = (at + 1..lines.len())
                .find(|&next| !lines[next].is_blank() && lines[next].indent() <= line.indent())
                .unwrap_or(lines.len());
            Some((name, at..end))
        })
        .collect()
}

/// Whether a failure of the import on line `at` does not stop the script:
/// it is in a `try` whose own `except` takes an import error, in such an
/// `except` as the second way to import the same module, or only for type
/// checkers.
fn is_protected(lines: &[Line<'_>], at: usize) -> bool {
    let takes_import_error = |line: &str| {
        line.strip_prefix("except").is_some_and(|what| {
            what.trim_start().starts_with(':')
                || ["ImportError", "ModuleNotFoundError", "Exception"]
                    .iter()
                    .any(|error| what.contains(error))
        })
    };
    let mut indent = lines[at].indent();
    for outer in (0..at).rev() {
        let line = &lines[outer];
        if line.is_blank() || line.indent() >= indent {
            continue;
        }
        indent = line.indent();
        let code = line.code.trim();
        if FUNCTION.is_match(code) {
            return false;
        }
        let handled = code == "try:"
            && lines[at..]
                .iter()
                .filter(|line| !line.is_blank() && line.indent() <= indent)
                .map(|line| (line.indent(), line.code.trim()))
                .take_while(|(at, code)| *at == indent && code.starts_with("except"))
                .any(|(_, code)| takes_import_error(code));
        let for_types = code
            .strip_prefix("if ")
            .and_then(|test| test.strip_suffix(':'))
            .is_some_and(|test| last_part(test.trim()) == "TYPE_CHECKING");
        if handled
            || for_types
            || (takes_import_error(code) && is_second_way(&lines[..outer], indent, &lines[at]))
        {
            return true;
        }
    }
    false
}

/// Whether the `try` (at `indent`) that ends with `before` imports by its
/// plain name the module that `import` takes from the package.
fn is_second_way(before: &[Line<'_>], indent: usize, import: &Line<'_>) -> bool {
    let wanted = imported_modules(import);
    before
        .iter()
        .rev()
        .filter(|line| !line.is_blank())
        .take_while(|line| line.indent() > indent)
        .filter(|line| {
            FROM_IMPORT
                .captures(line.code)
                .is_none_or(|found| found[1].is_empty())
        })
        .any(|line| {
            imported_modules(line)
                .iter()
                .any(|name| wanted.contains(name))
        })
}

/// The top-level modules an import line names: `tools` for `import tools`,
/// `from tools import x`, `from .tools import x` and `from . import tools`.
fn imported_modules<'a>(line: &Line<'a>) -> Vec<&'a str> {
    let names = |list: &'a str| imported(list).map(|(name, _)| first_part(name)).collect();
    if let Some(found) = FROM_IMPORT.captures(line.code) {
        let part = |index: usize| found.get(index).map_or("", |m| m.as_str());
        if part(2).is_empty() {
            names(part(3))
        } else {
            vec![first_part(part(2))]
        }
    } else if let Some(found) = IMPORT.captures(line.code) {
        names(found.get(1).map_or("", |m| m.as_str()))
    } else {
        Vec::new()
    }
}

fn first_part(dotted: &str) -> &str {
    dotted.split('.').next().unwrap_or(dotted)
}

fn last_part(dotted: &str) -> &str {
    dotted.rsplit('.').next().unwrap_or(dotted)
}

/// `name as alias` items: each name with what it is bound to.
fn imported(list: &str) -> impl Iterator<Item = (&str, Option<&str>)> {
    list.split([',', ';']).filter_map(|item| {
        let mut words = item
            .split(|ch: char| ch.is_whitespace() || "()".contains(ch))
            .filter(|word| !word.is_empty());
        let name = words.next()?;
        let alias = words.next().filter(|word| *word == "as").and(words.next());
        Some((name, alias))
    })
}

/// What a script imports.
#[derive(Default)]
struct Imports<'a> {
    /// Names bound to the SDK's high-level and low-level server classes.
    high: BTreeSet<&'a str>,
    low: BTreeSet<&'a str>,
    /// Names bound to the helper that opens the stdio streams.
    stdio: BTreeSet<&'a str>,
    /// Names bound to an SDK module.
    modules: BTreeSet<&'a str>,
    /// Top-level names of every other absolute import that must work
    /// ([`is_protected`]).
    others: Vec<&'a str>,
    /// A relative import that must work.
    relative: bool,
}

impl<'a> Imports<'a> {
    fn read(lines: &[Line<'a>]) -> Self {
        let mut imports = Self::default();
        for (at, line) in lines.iter().enumerate() {
            if let Some(found) = FROM_IMPORT.captures(line.code) {
                let part = |index: usize| found.get(index).map_or("", |m| m.as_str());
                let module = part(2);
                if !part(1).is_empty() {
                    imports.relative |= !is_protected(lines, at);
                } else if SDKS.contains(&first_part(module)) {
                    for (name, alias) in imported(part(3)) {
                        let bound = alias.unwrap_or(name);
                        if HIGH_LEVEL.contains(&name) {
                            imports.high.insert(bound);
                        } else if name == LOW_LEVEL {
                            imports.low.insert(bound);
                        } else if name == STDIO_HELPER {
                            imports.stdio.insert(bound);
                        } else {
                            imports.modules.insert(bound);
                        }
                    }
                } else if !is_protected(lines, at) {
                    imports.others.push(first_part(module));
                }
            } else if let Some(found) = IMPORT.captures(line.code) {
                for (name, alias) in imported(found.get(1).map_or("", |m| m.as_str())) {
                    if SDKS.contains(&first_part(name)) {
                        imports.modules.insert(alias.unwrap_or(first_part(name)));
                    } else if !is_protected(lines, at) {
                        imports.others.push(first_part(name));
                    }
                }
            }
        }
        imports
    }

    /// Whether `callee` is a high-level server class (or a constructor
    /// method of one).
    fn is_high(&self, callee: &str) -> bool {
        self.high.contains(first_part(callee))
            || (self.is_of_module(callee) && HIGH_LEVEL.contains(&last_part(callee)))
    }

    fn is_low(&self, callee: &str) -> bool {
        self.low.contains(first_part(callee))
            || (self.is_of_module(callee) && last_part(callee) == LOW_LEVEL)
    }

    fn is_of_module(&self, callee: &str) -> bool {
        callee.contains('.') && self.modules.contains(first_part(callee))
    }
}

/// The names that hold a high-level server: assigned from its class or
/// from a function here that creates one, or annotated with the class. For
/// an attribute (`self.mcp`) its last part.
fn server_names<'a>(
    lines: &[Line<'a>],
    imports: &Imports<'_>,
    functions: &[(&'a str, Range<usize>)],
) -> BTreeSet<&'a str> {
    let creates = |line: &Line<'_>| {
        CALL.captures_iter(line.code)
            .any(|call| imports.is_high(&call[1]))
    };
    let factories: BTreeSet<&str> = functions
        .iter()
        .filter(|(_, body)| lines[body.clone()].iter().any(creates))
        .map(|(name, _)| *name)
        .collect();
    let mut names = BTreeSet::new();
    for line in lines {
        if let Some(found) = ASSIGNED.captures(line.code)
            && (imports.is_high(&found[2]) || factories.contains(last_part(&found[2])))
            && let Some(target) = found.get(1)
        {
            names.insert(last_part(target.as_str()));
        }
        for found in ANNOTATED.captures_iter(line.code) {
            if imports.is_high(&found[2])
                && let Some(name) = found.get(1)
            {
                names.insert(name.as_str());
            }
        }
    }
    names
}

/// What a script does with a server when it is run.
#[derive(Default)]
struct Evidence {
    high: bool,
    low: bool,
    /// Started over stdio, or over a transport chosen at run time.
    stdio: bool,
    /// Started over HTTP.
    http: bool,
}

impl Evidence {
    /// A server may be created anywhere; only a start on a `reachable`
    /// line counts.
    fn read(
        lines: &[Line<'_>],
        imports: &Imports<'_>,
        servers: &BTreeSet<&str>,
        reachable: &[bool],
    ) -> Self {
        let mut seen = Self::default();
        for (at, line) in lines.iter().enumerate() {
            for call in CALL.captures_iter(line.code) {
                let (Some(whole), Some(callee)) = (call.get(0), call.get(1)) else {
                    continue;
                };
                let callee = callee.as_str();
                seen.high |= imports.is_high(callee);
                seen.low |= imports.is_low(callee);
                if !reachable[at] {
                    continue;
                }
                let receiver = callee.rsplit('.').nth(1).unwrap_or_default();
                let http = match last_part(callee) {
                    "run" if receiver == "uvicorn" => true,
                    "run" | "run_async" if servers.contains(receiver) => {
                        transport(&line.source[whole.end()..]).is_some_and(|name| name != "stdio")
                    }
                    // A low-level server runs on the streams it is given.
                    "run_stdio_async" | STDIO_HELPER => false,
                    _ if imports.stdio.contains(callee) => false,
                    "run_http_async"
                    | "run_sse_async"
                    | "run_streamable_http_async"
                    | "SseServerTransport"
                    | "StreamableHTTPSessionManager" => true,
                    _ => continue,
                };
                seen.http |= http;
                seen.stdio |= !http;
            }
        }
        seen
    }
}

/// The lines that running the file can reach: every line outside a
/// function, and the functions named from there (called, or handed to a
/// runner such as `anyio.run(main)`). In a file with a `__main__` block
/// also the decorated ones: a command line library calls them.
fn reachable_lines(lines: &[Line<'_>], functions: &[(&str, Range<usize>)]) -> Vec<bool> {
    let mut reachable = vec![true; lines.len()];
    for (_, body) in functions {
        reachable[body.clone()].fill(false);
    }
    let is_main = lines.iter().any(|line| MAIN_GUARD.is_match(line.code));
    let is_decorated = |def: usize| {
        lines[..def]
            .iter()
            .rfind(|line| !line.is_blank())
            .is_some_and(|line| line.code.trim_start().starts_with('@'))
    };
    let mut names: BTreeSet<&str> = BTreeSet::new();
    let mut open: Vec<usize> = (0..lines.len()).filter(|&at| reachable[at]).collect();
    let mut entered = vec![false; functions.len()];
    let mut first = true;
    while first || !open.is_empty() {
        for at in open.drain(..) {
            names.extend(NAME.find_iter(lines[at].code).map(|name| name.as_str()));
        }
        for (index, (name, body)) in functions.iter().enumerate() {
            if !entered[index]
                && (names.contains(name) || (first && is_main && is_decorated(body.start)))
            {
                entered[index] = true;
                reachable[body.clone()].fill(true);
                open.extend(body.clone());
            }
        }
        first = false;
    }
    reachable
}

/// The transport a `run(` call names literally, from its arguments on.
fn transport(arguments: &str) -> Option<&str> {
    let found = TRANSPORT.captures(arguments)?;
    found.get(1).or(found.get(2)).map(|name| name.as_str())
}

/// `None`: not an MCP server script. `Some(None)`: one that can be
/// launched; `Some(Some(problem))`: one that cannot, and why.
fn inspect(
    files: &SkillFiles,
    doc: &toml::Table,
    path: &str,
    source: &str,
) -> Option<Option<String>> {
    let code = blank(source);
    let lines = logical_lines(source, &code);
    let imports = Imports::read(&lines);
    let functions = functions(&lines);
    let servers = server_names(&lines, &imports, &functions);
    let reachable = reachable_lines(&lines, &functions);
    let seen = Evidence::read(&lines, &imports, &servers, &reachable);
    if !(seen.high || seen.low) || !(seen.stdio || seen.http) {
        return None;
    }
    let problem = if !seen.stdio {
        Some("it serves over HTTP only, not stdio".to_owned())
    } else if INLINE_METADATA.is_match(source) {
        Some("it lists its own dependencies (inline script metadata)".to_owned())
    } else if imports.relative {
        Some("it uses relative imports, so it only runs as part of its package".to_owned())
    } else {
        imports
            .others
            .iter()
            .find(|name| !installs_itself(doc) && only_elsewhere(files, path, name))
            .map(|name| {
                format!("it imports {name} from another folder, and the project is not installed")
            })
    };
    Some(problem)
}

/// Whether `name` is a module of this project that a script at `path` does
/// not find: Python looks in the script's own folder.
fn only_elsewhere(files: &SkillFiles, path: &str, name: &str) -> bool {
    let here = path.rfind('/').map_or("", |at| &path[..=at]);
    let holds = |folder: &str| {
        let module = format!("{folder}{name}.py");
        let package = format!("{folder}{name}/");
        files.contains_key(&module)
            || files
                .keys()
                .any(|file| file.ends_with(".py") && file.starts_with(&package))
    };
    !holds(here) && (holds("") || holds("src/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIGH: &str = "from mcp.server.fastmcp import FastMCP\nmcp = FastMCP('x')\n";
    const GUARD: &str = "if __name__ == '__main__':\n    ";

    fn check(files: &[(&str, &str)], pyproject: &str) -> Vec<(String, Option<String>)> {
        let files: SkillFiles = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
            .collect();
        server_scripts(&files, &pyproject.parse().unwrap())
            .into_iter()
            .map(|script| (script.path, script.problem))
            .collect()
    }

    fn one(source: &str) -> Option<Option<String>> {
        check(&[("server.py", source)], "")
            .pop()
            .map(|(_, problem)| problem)
    }

    #[test]
    fn a_script_that_creates_and_starts_a_server_is_one() {
        for source in [
            format!("{HIGH}{GUARD}mcp.run()\n"),
            format!("{HIGH}mcp.run()\n"),
            format!("{HIGH}{GUARD}mcp.run(transport='stdio')\n"),
            format!("{HIGH}{GUARD}mcp.run(transport=args.transport)\n"),
            format!("import asyncio\r\n{HIGH}{GUARD}asyncio.run(mcp.run_async())\r\n"),
            "import fastmcp as f\napp = f.FastMCP(\n    'x',\n)\napp.run()\n".to_owned(),
            "from mcp.server import (\n    Server as S,  # low level\n)\n\
             from mcp.server.stdio import stdio_server\nimport asyncio\ns = S('x')\n\
             async def main():\n    async with stdio_server() as (r, w):\n        await s.run(r, w)\n\
             asyncio.run(main())\n"
                .to_owned(),
            "from mcp.server import Server\nfrom mcp.server.stdio import stdio_server as streams\n\
             import anyio\ns = Server('x')\nasync def main():\n    async with streams() as (r, w):\n        await s.run(r, w)\n\
             anyio.run(main)\n"
                .to_owned(),
            format!("import typer\n{HIGH}app = typer.Typer()\n@app.command()\ndef start():\n    mcp.run()\n\n{GUARD}app()\n"),
            // Started through functions of any name, held by other names.
            format!("{HIGH}def go():\n    mcp.run()\n\ndef start_server():\n    go()\n\nstart_server()\n"),
            "from fastmcp import FastMCP\ndef create() -> FastMCP:\n    return FastMCP('x')\n\
             server = create()\nserver.run()\n"
                .to_owned(),
            format!("{HIGH}def serve(server: FastMCP) -> None:\n    server.run()\n\nserve(mcp)\n"),
            format!("{HIGH}class App:\n    def __init__(self):\n        self.srv = FastMCP('y')\n    def start(self):\n        self.srv.run()\n\nApp().start()\n"),
        ] {
            assert_eq!(one(&source), Some(None), "{source}");
        }
    }

    #[test]
    fn other_scripts_are_not() {
        for source in [
            // A client, a library module, a docstring example, another SDK user.
            "from mcp import ClientSession\nimport asyncio\nasyncio.run(main())\n".to_owned(),
            HIGH.to_owned(),
            format!("\"\"\"Example:\n{HIGH}mcp.run()\n\"\"\"\nimport mcp\nmain()\n"),
            format!("# {}\nimport mcp\nmain()\n", HIGH.replace('\n', "\n# ")),
            "import mcp\nfrom uvicorn import Server\nServer(c).run()\n".to_owned(),
            format!("{HIGH}def main():\n    mcp.run()\n"),
            format!("{HIGH}def main():\n    mcp.run()\n\ndef other():\n    pass\n\nother()\n"),
            format!(
                "{HIGH}class Worker:\n    def run(self):\n        pass\n\nworker = Worker()\nworker.run()\n"
            ),
        ] {
            assert_eq!(one(&source), None, "{source}");
        }
    }

    #[test]
    fn servers_that_cannot_be_launched_say_why() {
        let problem = |source: &str| one(source).flatten().unwrap_or_default();
        let run = format!("{GUARD}mcp.run()\n");
        assert!(
            problem(&format!(
                "{HIGH}{GUARD}mcp.run(host='x', transport='streamable-http')\n"
            ))
            .contains("HTTP only")
        );
        assert!(problem(&format!("from . import tools\n{HIGH}{run}")).contains("relative"));
        assert!(
            problem(&format!(
                "# /// script\n# dependencies = []\n# ///\n{HIGH}{run}"
            ))
            .contains("inline")
        );
        // Written to run both ways.
        let both = format!(
            "try:\n    from .tools import t\nexcept ImportError:\n    from tools import t\n{HIGH}{run}"
        );
        assert_eq!(one(&both), Some(None));
        let typing = format!("if TYPE_CHECKING:\n    from .tools import T\n{HIGH}{run}");
        assert_eq!(one(&typing), Some(None));
        // A handler of another import protects nothing.
        let unrelated = format!(
            "try:\n    import uvloop\nexcept ImportError:\n    uvloop = None\n{HIGH}\
             def main():\n    from .tools import t\n    mcp.run()\n\nmain()\n"
        );
        assert!(problem(&unrelated).contains("relative"));
        let other_error =
            format!("try:\n    from .tools import t\nexcept ValueError:\n    pass\n{HIGH}{run}");
        assert!(problem(&other_error).contains("relative"));
        let at_run_time = format!("if not TYPE_CHECKING:\n    from .tools import t\n{HIGH}{run}");
        assert!(problem(&at_run_time).contains("relative"));
        // The second way to the same module, and a handler of another one.
        let second = format!(
            "try:\n    import tools\nexcept ImportError:\n    from . import tools\n{HIGH}{run}"
        );
        assert_eq!(one(&second), Some(None));
        let of_another = format!(
            "try:\n    import uvloop\nexcept ImportError:\n    from .tools import t\n{HIGH}{run}"
        );
        assert!(problem(&of_another).contains("relative"));
        // Only the start that runs decides the transport.
        let http = format!(
            "{HIGH}def over_stdio():\n    mcp.run()\n\ndef over_http():\n    mcp.run(transport='http')\n\nover_http()\n"
        );
        assert!(problem(&http).contains("HTTP only"));
    }

    #[test]
    fn own_packages_need_an_installed_project() {
        let server = format!("import weather.api\n{HIGH}mcp.run()\n");
        let beside = [
            ("src/server.py", server.as_str()),
            ("src/weather/api.py", ""),
        ];
        assert_eq!(check(&beside, ""), [("src/server.py".to_owned(), None)]);
        let apart = [
            ("bin/server.py", server.as_str()),
            ("src/weather/api.py", ""),
        ];
        assert!(check(&apart, "")[0].1.as_ref().unwrap().contains("weather"));
        let installed = "[build-system]\nrequires = []\n";
        assert_eq!(check(&apart, installed)[0].1, None);
        let virtual_project = format!("{installed}[tool.uv]\npackage = false\n");
        assert!(check(&apart, &virtual_project)[0].1.is_some());
    }

    #[test]
    fn tests_examples_and_nested_projects_are_left_out() {
        let server = format!("{HIGH}mcp.run()\n");
        let server = server.as_str();
        let found = check(
            &[
                ("tests/server.py", server),
                ("test_server.py", server),
                ("server_test.py", server),
                ("Examples/server.py", server),
                ("example_server.py", server),
                (".hidden/server.py", server),
                ("servers/other/pyproject.toml", ""),
                ("servers/other/server.py", server),
                ("servers/mine/server.py", server),
                ("latest.py", server),
            ],
            "",
        );
        let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["latest.py", "servers/mine/server.py"]);
    }

    #[test]
    fn only_runtime_dependencies_count() {
        let depends = |text: &str| {
            let doc: toml::Table = text.parse().unwrap();
            depends_on_sdk(doc.get("project").and_then(toml::Value::as_table))
        };
        for requirement in [
            "mcp==2.3.0",
            "mcp[cli]>=1",
            "FastMCP ; python_version>'3'",
            "mcp",
        ] {
            assert!(
                depends(&format!("[project]\ndependencies = [\"{requirement}\"]")),
                "{requirement}"
            );
        }
        assert!(!depends("[project]\ndependencies = [\"mcp-client\"]"));
        assert!(!depends("[dependency-groups]\ndev = [\"mcp\"]"));
        assert!(!depends("[project]\nname = \"x\""));
    }
}
