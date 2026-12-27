//! Finds the MCP server scripts of a Python project that declares no
//! `[project.scripts]`, by reading its files: a script counts when it
//! creates a server of an MCP SDK and starts it. Nothing is executed or
//! imported. The source is read by a small lexer ([`logical_lines`]), not
//! a full parser: strings and comments are blanked, so an example in a
//! docstring is no evidence.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::skills::SkillFiles;

/// The distributions (and import names) of the Python MCP SDKs.
const SDKS: [&str; 2] = ["mcp", "fastmcp"];
/// SDK classes that are a server; `Server` is the low-level one, which is
/// started on streams the script opens itself (`stdio_server`).
const HIGH_LEVEL: [&str; 2] = ["FastMCP", "MCPServer"];
const LOW_LEVEL: &str = "Server";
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
/// Receivers whose `run` starts something else than an MCP server.
const OTHER_RUNNERS: [&str; 6] = ["asyncio", "anyio", "trio", "subprocess", "uvicorn", "loop"];

static IMPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)import\s+(.+)$").expect("a valid pattern"));
static FROM_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\s*)from\s+(\.*)\s*([\w.]*)\s+import\s+(.+)$").expect("a valid pattern")
});
static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z_][\w.]*)\s*\(").expect("a valid pattern"));
static MAIN_GUARD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^if\b.*\b__name__\b").expect("a valid pattern"));
static TOP_LEVEL_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:\w+\.)*(?:run|run_async|run_stdio_async|main|cli|serve)\s*\(")
        .expect("a valid pattern")
});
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
    /// Names bound to an SDK module.
    modules: BTreeSet<&'a str>,
    /// Top-level names of every other absolute import; the flag is
    /// whether it is unconditional (not indented).
    others: Vec<(&'a str, bool)>,
    /// `Some(unconditional)` when it has relative imports.
    relative: Option<bool>,
}

impl<'a> Imports<'a> {
    fn read(lines: &[Line<'a>]) -> Self {
        let mut imports = Self::default();
        for line in lines {
            if let Some(found) = FROM_IMPORT.captures(line.code) {
                let whole = |index: usize| found.get(index).map_or("", |m| m.as_str());
                let unconditional = whole(1).is_empty();
                let module = whole(3);
                if !whole(2).is_empty() {
                    imports.relative = Some(imports.relative.unwrap_or(false) || unconditional);
                } else if SDKS.contains(&first_part(module)) {
                    for (name, alias) in imported(whole(4)) {
                        let bound = alias.unwrap_or(name);
                        if HIGH_LEVEL.contains(&name) {
                            imports.high.insert(bound);
                        } else if name == LOW_LEVEL {
                            imports.low.insert(bound);
                        } else {
                            imports.modules.insert(bound);
                        }
                    }
                } else {
                    imports.others.push((first_part(module), unconditional));
                }
            } else if let Some(found) = IMPORT.captures(line.code) {
                let unconditional = found[1].is_empty();
                for (name, alias) in imported(found.get(2).map_or("", |m| m.as_str())) {
                    if SDKS.contains(&first_part(name)) {
                        imports.modules.insert(alias.unwrap_or(first_part(name)));
                    } else {
                        imports.others.push((first_part(name), unconditional));
                    }
                }
            }
        }
        imports
    }
}

/// What a script does with a server.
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
    fn read(lines: &[Line<'_>], imports: &Imports<'_>) -> Self {
        let mut seen = Self::default();
        let mut runs_stdio = false;
        let mut opens_stdio = false;
        for line in lines {
            for call in CALL.captures_iter(line.code) {
                let (Some(whole), Some(callee)) = (call.get(0), call.get(1)) else {
                    continue;
                };
                let callee = callee.as_str();
                let (first, last) = (first_part(callee), last_part(callee));
                let of_module = imports.modules.contains(first) && callee.contains('.');
                seen.high |=
                    imports.high.contains(first) || (of_module && HIGH_LEVEL.contains(&last));
                seen.low |= imports.low.contains(first) || (of_module && last == LOW_LEVEL);
                opens_stdio |= last == "stdio_server";
                match last {
                    "run" | "run_async" => {
                        let receiver = callee.rsplit('.').nth(1).unwrap_or_default();
                        if receiver == "uvicorn" {
                            seen.http = true;
                        } else if !receiver.is_empty() && !OTHER_RUNNERS.contains(&receiver) {
                            let http = transport(&line.source[whole.end()..])
                                .is_some_and(|name| name != "stdio");
                            seen.http |= http;
                            runs_stdio |= !http;
                        }
                    }
                    "run_stdio_async" => runs_stdio = true,
                    "run_http_async"
                    | "run_sse_async"
                    | "run_streamable_http_async"
                    | "SseServerTransport"
                    | "StreamableHTTPSessionManager" => seen.http = true,
                    _ => {}
                }
            }
        }
        // A low-level server runs on the streams it is given.
        seen.stdio = opens_stdio || (seen.high && runs_stdio);
        seen
    }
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
    let seen = Evidence::read(&lines, &imports);
    let starts_as_script = lines
        .iter()
        .any(|line| MAIN_GUARD.is_match(line.code) || TOP_LEVEL_START.is_match(line.code));
    if !(seen.high || seen.low) || !(seen.stdio || seen.http) || !starts_as_script {
        return None;
    }
    // `try: from .x import y`, `except ImportError: from x import y`: made
    // to run both ways.
    let has_fallback = lines.iter().any(|line| {
        let line = line.code.trim_start();
        line.starts_with("except")
            && (line.contains("ImportError") || line.contains("ModuleNotFoundError"))
    });
    let problem = if !seen.stdio {
        Some("it serves over HTTP only, not stdio".to_owned())
    } else if INLINE_METADATA.is_match(source) {
        Some("it lists its own dependencies (inline script metadata)".to_owned())
    } else if imports
        .relative
        .is_some_and(|always| always || !has_fallback)
    {
        Some("it uses relative imports, so it only runs as part of its package".to_owned())
    } else {
        imports
            .others
            .iter()
            .filter(|(_, unconditional)| *unconditional || !has_fallback)
            .find(|(name, _)| !installs_itself(doc) && only_elsewhere(files, path, name))
            .map(|(name, _)| {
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
