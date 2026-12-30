use crate::command_utils::{
    is_command_available, run_command, run_command_by_cmd, run_command_with_input, unsupported_args, CommandOutput,
};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{IntoReport, Report, ResultExt};
use logos::Logos;
use std::collections::HashMap;
use std::io::prelude::*;
use std::process::ExitStatus;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("README.md").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_tasks(&read_readme()?.0))
}

/// Text of README.md, and whether characters are lost, see `decode_text`.
fn read_readme() -> Result<(String, bool), Report<KeeperError>> {
    std::env::current_dir()
        .map(|dir| dir.join("README.md"))
        .and_then(std::fs::read)
        .map(decode_text)
        .change_context(KeeperError::InvalidReadmeMd)
}

/// Decode UTF-8, or UTF-16 with BOM, which is written by `>` of Windows PowerShell. README.md is a document, so other
/// encodings, such as GBK, are not an error: invalid characters are replaced by U+FFFD, and `true` is returned.
fn decode_text(bytes: Vec<u8>) -> (String, bool) {
    let to_u16: fn([u8; 2]) -> u16 = match bytes[..] {
        [0xFF, 0xFE, ..] => u16::from_le_bytes,
        [0xFE, 0xFF, ..] => u16::from_be_bytes,
        _ => {
            return match String::from_utf8(bytes) {
                Ok(text) => (text, false),
                Err(error) => (String::from_utf8_lossy(error.as_bytes()).into_owned(), true),
            };
        }
    };
    let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|unit| to_u16([unit[0], unit[1]])).collect();
    match String::from_utf16(&units) {
        Ok(text) => (text, false),
        Err(_) => (String::from_utf16_lossy(&units), true),
    }
}

fn parse_tasks(readme_md: &str) -> Vec<Task> {
    let mut tasks: Vec<Task> = vec![];
    for (info, code) in find_fenced_code_blocks(readme_md) {
        // format as {#name first=second} {#name}
        let Some(brace) = info.find('{') else { continue };
        let markdown_attributes = info[brace..].trim();
        if !(markdown_attributes.ends_with('}') && markdown_attributes.contains('#')) {
            continue;
        }
        let language = info[..brace].trim();
        let attributes = parse_markdown_attributes(markdown_attributes);
        let Some(name) = attributes.get("id") else { continue };
        let classes = attributes.get("class").cloned().unwrap_or("".to_string());
        let description = attributes.get("desc").cloned().unwrap_or("".to_string());
        if code.trim().is_empty() {
            continue;
        }
        let runner2 = match language {
            "javascript" | "typescript" => find_js_engine(&classes),
            "shell" | "sh" => "sh".to_owned(),
            // not `sh`, which may be dash without `[[ ]]`, arrays etc.
            "bash" => "bash".to_owned(),
            "java" | "jshelllanguage" => "java".to_owned(),
            "kotlin" => "kt".to_owned(),
            "groovy" => "groovy".to_owned(),
            _ => continue,
        };
        // the code is passed as it is: the indentation of its first line is needed to dedent the block
        tasks.push(parse_task_from_code_block(name, &code, &runner2, &description));
    }
    tasks
}

/// JS/TS engine of a code block: the first class that is an engine. Other classes, such as `.copy` for
/// a site generator, are ignored, and the code never goes to `sh`.
fn find_js_engine(classes: &str) -> String {
    let engine = classes
        .split(' ')
        .find(|class| matches!(*class, "node" | "deno" | "bun"));
    if let Some(engine) = engine {
        engine.to_owned()
    } else if which::which("bun").is_ok() {
        // make bun as default JS/TS engine
        "bun".to_owned()
    } else {
        "node".to_owned()
    }
}

/// Fenced code blocks of the markdown text in document order, as (info string, code).
/// Lines are scanned so that a block is matched by its whole language, i.e. `java` never matches `javascript`.
fn find_fenced_code_blocks(text: &str) -> Vec<(&str, String)> {
    let mut blocks = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let fence_char = match trimmed.chars().next() {
            Some(c @ ('`' | '~')) => c,
            _ => continue,
        };
        let fence_len = trimmed.chars().take_while(|c| *c == fence_char).count();
        if fence_len < 3 {
            continue;
        }
        let info = trimmed[fence_len..].trim();
        // a backtick fence can't have backticks in its info string, so it's inline code
        if fence_char == '`' && info.contains('`') {
            continue;
        }
        let mut code = String::new();
        for line in lines.by_ref() {
            let trimmed = line.trim();
            let closing_len = trimmed.chars().take_while(|c| *c == fence_char).count();
            if closing_len >= fence_len && closing_len == trimmed.len() {
                break;
            }
            code.push_str(line);
            code.push('\n');
        }
        // an unclosed block runs to the end of the document, as in CommonMark
        blocks.push((info, code));
    }
    blocks
}

/// Remove the shell prompt `$ ` copied from a terminal session, but keep `$VAR` and `${VAR}`,
/// and keep the indentation of other lines, such as the content of a heredoc.
fn strip_prompt(line: &str) -> &str {
    match line.trim_start().strip_prefix('$') {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => rest.trim(),
        _ => line.trim_end(),
    }
}

/// Remove the indentation shared by all non-blank lines, e.g. a code block nested in a list item,
/// while the relative indentation inside the block is kept.
/// Only spaces and tabs are indentation: a full-width space is content.
fn dedent(lines: Vec<&str>) -> Vec<&str> {
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| &line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
        .reduce(|shared, indent| {
            let len = shared.bytes().zip(indent.bytes()).take_while(|(a, b)| a == b).count();
            &shared[..len]
        })
        .unwrap_or("")
        .len();
    lines
        .into_iter()
        .map(|line| if line.trim().is_empty() { "" } else { &line[indent..] })
        .collect()
}

/// Commands of a shell script without blank lines and comments, and with `\` continuation lines joined,
/// for the task description and the cmd fallback on Windows, which has no heredoc or multi-line syntax.
fn shell_command_lines(script: &str) -> Vec<String> {
    let mut command_lines: Vec<String> = vec![];
    let mut line_escape = false;
    script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("#"))
        .for_each(|line| {
            let temp_line = line.strip_suffix('\\').unwrap_or(line);
            if line_escape {
                command_lines.last_mut().unwrap().push_str(temp_line);
            } else {
                command_lines.push(temp_line.to_string());
            }
            line_escape = line.ends_with('\\');
        });
    command_lines
}

fn parse_task_from_code_block(
    task_name: &str,
    code_block: &str,
    runner2: &str,
    description: &str,
) -> Task {
    // the script runs as it's written: blank lines, comments and indentation matter in a heredoc
    // dedent first: a stripped prompt has no indentation, so nothing would be shared with the other lines
    let mut lines = dedent(code_block.lines().collect());
    if matches!(runner2, "sh" | "bash") {
        // `$` is code in other languages, e.g. `$ = cheerio.load(html)`, or text of a multi-line string
        lines = lines.into_iter().map(strip_prompt).collect();
    }
    let script = lines.join("\n").trim_matches('\n').to_string();
    let command_lines = shell_command_lines(&script);
    let task_desc = if description.is_empty() {
        command_lines.join("\n")
    } else {
        description.to_string()
    };
    // only comments or prompts: nothing to run
    let code_block = if command_lines.is_empty() { String::new() } else { script };
    task!(task_name, "markdown", runner2, task_desc, Some(code_block))
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let (readme_md, is_lossy) = read_readme()?;
    let tasks = parse_tasks(&readme_md);
    let task = tasks
        .iter()
        .find(|t| t.name == task)
        .ok_or_else(|| KeeperError::TaskNotFound(task.to_string()))?;
    let runner2 = task.runner2.clone().unwrap_or("sh".to_owned());
    let code_block = task.code_block.clone().unwrap_or("".to_string());
    if is_lossy && code_block.contains(char::REPLACEMENT_CHARACTER) {
        // it's not the code written by the user, such as another path for `rm`
        return Err(KeeperError::FailedToRunTasks(format!(
            "code block of {} has characters that can't be decoded. Please save README.md as UTF-8",
            task.name
        ))
        .into_report());
    }
    // global options are those of the engine, and arguments after `-` or the file are passed to the code
    if runner2 == "node" {
        run_command_with_input("node", &[global_args, &["-"], task_args].concat(), &code_block, verbose)
    } else if matches!(runner2.as_str(), "deno" | "bun" | "java") {
        let engine = if runner2 == "java" { "jbang" } else { &runner2 };
        let args = [&["run"], global_args, &["-"], task_args].concat();
        run_command_with_input(engine, &args, &code_block, verbose)
    } else if runner2 == "groovy" || runner2 == "kt" {
        // jbang picks the language by the file extension; the file is removed when it's dropped
        let mut file = tempfile::Builder::new()
            .prefix("tk_")
            .suffix(&format!(".{}", runner2))
            .tempfile()
            .change_context(KeeperError::FailedToRunTasks(task.name.clone()))?;
        file.write_all(code_block.as_bytes())
            .and_then(|_| file.flush())
            .change_context(KeeperError::FailedToRunTasks(task.name.clone()))?;
        let script = file.path().to_string_lossy().to_string();
        run_command("jbang", &[&["run"], global_args, &[&script], task_args].concat(), verbose)
    } else if code_block.trim().is_empty() {
        // empty code block, such as only comments: nothing to run
        Ok(CommandOutput {
            status: ExitStatus::default(),
            stdout: None,
            stderr: None,
        })
    } else {
        run_shell_code_block(&runner2, &code_block, task_args, global_args, verbose)
    }
}

/// Run the whole block by one shell, `sh` or `bash`, so that `cd`, `export` and variables carry over to the next
/// lines, and `-e` stops at the first failed line with its exit code.
/// `-c` rather than the block on stdin, which would leave `read` or `cat` in the block reading the rest of the block.
/// Task arguments are the positional parameters `$1`, `$2`, `$@` of the block, and `$0` is `tk`.
/// Global options are those of the shell, such as `-x`.
fn run_shell_code_block(
    shell: &str,
    code_block: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if cfg!(target_os = "windows") && !is_command_available(shell) {
        // no POSIX shell, e.g. without Git for Windows: cmd stops at the first failed line too
        let command_line = shell_command_lines(code_block).join(" && ");
        let args = [task_args, global_args].concat();
        if !args.is_empty() {
            return Err(unsupported_args(&args, &command_line));
        }
        return run_command_by_cmd(&command_line, verbose);
    }
    let args = [global_args, &["-e", "-c", code_block, "tk"], task_args].concat();
    run_command(shell, &args, verbose)
}

#[derive(Logos, Debug, PartialEq)]
#[logos(skip r"[ \t\n\f]+")] // Ignore this regex pattern between tokens
enum MarkdownAttribute<'a> {
    // Tokens can be literal strings, of any length.
    #[token("{")]
    LBRACE,
    // Tokens can be literal strings, of any length.
    #[token("}")]
    RBRACE,
    // up to a blank or `}`: a truncated ID, such as `db` of `db:drop`, would be the name of another task
    #[regex(r"#[^\s}]+")]
    ID(&'a str),
    #[regex(r"\.([a-zA-Z0-9_-]+)")]
    CLASS(&'a str),
    #[regex(r"([a-zA-Z0-9]+)")]
    BooleanKey(&'a str),
    #[regex(r#"([a-zA-Z0-9-_:@.]+)=([^\s"}]+)"#)]
    KV(&'a str),
    #[regex(r#"([a-zA-Z0-9-_:@.]+)="([^"]+)""#)]
    KV2(&'a str),
}

fn parse_markdown_attributes(markdown_attributes: &str) -> HashMap<String, String> {
    let mut attributes = HashMap::new();
    let mut classes = vec![];
    let lex = MarkdownAttribute::lexer(markdown_attributes);
    for token in lex.into_iter() {
        if let Ok(attribute) = token {
            // match for Attribute
            match attribute {
                MarkdownAttribute::ID(id) => {
                    attributes.insert("id".to_string(), id[1..].to_string());
                }
                MarkdownAttribute::CLASS(class) => {
                    classes.push(class[1..].to_string());
                }
                MarkdownAttribute::BooleanKey(key) => {
                    attributes.insert(key.to_string(), "true".to_string());
                }
                MarkdownAttribute::KV(kv) => {
                    let offset = kv.find('=').unwrap();
                    attributes.insert(kv[..offset].to_string(), kv[offset + 1..].to_string());
                }
                MarkdownAttribute::KV2(kv2) => {
                    let offset = kv2.find('=').unwrap();
                    let value = kv2[offset + 2..kv2.len() - 1].to_string();
                    attributes.insert(kv2[..offset].to_string(), value);
                }
                _ => {}
            }
        }
    }
    if classes.len() > 0 {
        attributes.insert("class".to_string(), classes.join(" "));
    }
    return attributes;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_utils::run_command_line;

    #[test]
    fn test_parse_markdown_attributes() {
        let text = r#"{#hello .node .js defer key1=value1 key2="good morning" x-on:click="count++" @click="open = ! open"  @click.outside="open = false"}"#;
        let attributes = parse_markdown_attributes(text);
        let expected = [
            ("id", "hello"),
            ("class", "node js"),
            ("defer", "true"),
            ("key1", "value1"),
            ("key2", "good morning"),
            ("x-on:click", "count++"),
            ("@click", "open = ! open"),
            ("@click.outside", "open = false"),
        ];
        assert_eq!(attributes, HashMap::from(expected.map(|(k, v)| (k.to_string(), v.to_string()))));
    }

    #[test]
    fn test_parse_id_class_and_unquoted_value() {
        // the ID runs up to a blank or `}`
        for id in ["hello", "my-task_2", "db:migrate", "a.b", "docs/build", "c++", "部署", "a#b"] {
            for text in [format!("{{#{id}}}"), format!("{{ #{id} }}"), format!("{{.node #{id} desc=greet}}")] {
                let attributes = parse_markdown_attributes(&text);
                assert_eq!(attributes.get("id").map(String::as_str), Some(id), "{text}");
            }
        }
        // `}` is not a part of an unquoted value, but it's kept in a quoted one
        assert_eq!(parse_markdown_attributes("{#hello desc=greet}")["desc"], "greet");
        assert_eq!(parse_markdown_attributes("{#hello desc=greet .node}")["desc"], "greet");
        assert_eq!(parse_markdown_attributes("{#hello desc=\"run ${X}\"}")["desc"], "run ${X}");
        // a class with `-` or `_` is a single class
        assert_eq!(parse_markdown_attributes("{#hello .line-numbers .a_b}")["class"], "line-numbers a_b");
        let attributes = parse_markdown_attributes("{#hello .no-node}");
        assert_eq!(attributes.len(), 2, "{attributes:?}");
    }

    #[test]
    fn test_parse_tasks_with_namespace() {
        let text = "```shell {#db:migrate}\necho MIGRATE\n```\n```shell {#db:drop}\necho DROP\n```\n```shell {#部署}\necho DEPLOY\n```\n";
        let tasks = parse_tasks(text);
        let tasks: Vec<(&str, &str)> = tasks
            .iter()
            .map(|t| (t.name.as_str(), t.code_block.as_deref().unwrap()))
            .collect();
        assert_eq!(
            tasks,
            vec![("db:migrate", "echo MIGRATE"), ("db:drop", "echo DROP"), ("部署", "echo DEPLOY")]
        );
    }

    #[test]
    fn test_decode_text() {
        let text = "# 项目 🚀\n";
        assert_eq!(decode_text(text.into()), (text.to_owned(), false));
        // U+FFFD written by the user is not an invalid character
        assert_eq!(decode_text("\u{FFFD}".into()), ("\u{FFFD}".to_owned(), false));
        for (bom, to_bytes) in [([0xFF, 0xFE], u16::to_le_bytes as fn(u16) -> [u8; 2]), ([0xFE, 0xFF], u16::to_be_bytes)] {
            let encode = |units: &[u16]| [&bom[..], &units.iter().flat_map(|unit| to_bytes(*unit)).collect::<Vec<u8>>()].concat();
            let units: Vec<u16> = text.encode_utf16().collect();
            assert_eq!(decode_text(encode(&units)), (text.to_owned(), false));
            // a surrogate without the other half
            assert_eq!(decode_text(encode(&[0x61, 0xD83D, 0x62])), ("a\u{FFFD}b".to_owned(), true));
        }
        // `项目` in GBK
        let (text, is_lossy) = decode_text(b"# \xCF\xEE\xC4\xBF\ntext".to_vec());
        assert!(is_lossy && text.starts_with("# \u{FFFD}") && text.ends_with("\ntext"), "{text}");
        assert_eq!(decode_text(vec![]), (String::new(), false));
    }

    #[test]
    fn test_parse_empty_code_block() {
        let task = parse_task_from_code_block("demo", "# only comment\n$\n", "sh", "");
        assert_eq!(task.code_block.as_deref(), Some(""));
        let task = parse_task_from_code_block("demo", "$\n$ echo hi\n", "sh", "");
        assert_eq!(task.code_block.as_deref(), Some("echo hi"));
    }

    #[test]
    fn test_strip_prompt() {
        assert_eq!(strip_prompt("$ echo hi"), "echo hi");
        assert_eq!(strip_prompt("$\techo hi"), "echo hi");
        assert_eq!(strip_prompt("  $ echo hi"), "echo hi");
        assert_eq!(strip_prompt("$"), "");
        assert_eq!(strip_prompt("$EDITOR README.md"), "$EDITOR README.md");
        assert_eq!(strip_prompt("${CC:-cc} -o app main.c"), "${CC:-cc} -o app main.c");
        assert_eq!(strip_prompt("$(pwd)/run.sh"), "$(pwd)/run.sh");
        assert_eq!(strip_prompt("echo $HOME"), "echo $HOME");
        assert_eq!(strip_prompt("  indented line  "), "  indented line");
    }

    #[test]
    fn test_parse_heredoc_keeps_indentation() {
        let code = "$ cat <<EOF\n  indented\n\n# not a comment\nEOF\n";
        let task = parse_task_from_code_block("demo", code, "sh", "");
        assert_eq!(
            task.code_block.as_deref(),
            Some("cat <<EOF\n  indented\n\n# not a comment\nEOF")
        );
        // a block nested in a list item is dedented, the relative indentation is kept
        let code = "   if true; then\n     echo hi\n   fi\n";
        let task = parse_task_from_code_block("demo", code, "sh", "");
        assert_eq!(task.code_block.as_deref(), Some("if true; then\n  echo hi\nfi"));
        // continuation lines are joined for the description only
        let task = parse_task_from_code_block("demo", "cargo build \\\n  --release\n", "sh", "");
        assert_eq!(task.description, "cargo build --release");
        assert_eq!(task.code_block.as_deref(), Some("cargo build \\\n  --release"));
    }

    #[test]
    fn test_dedent() {
        assert_eq!(dedent(vec!["  a", "", "    b", " \t ", "  c"]), vec!["a", "", "  b", "", "c"]);
        assert_eq!(dedent(vec!["\ta", "\t  b"]), vec!["a", "  b"]);
        // tabs and spaces are not mixed up
        assert_eq!(dedent(vec!["\ta", "  b"]), vec!["\ta", "  b"]);
        // a full-width space takes 3 bytes and is not indentation
        assert_eq!(dedent(vec!["  a", "\u{3000}b"]), vec!["  a", "\u{3000}b"]);
        assert_eq!(dedent(vec!["  a", "  \u{3000}b"]), vec!["a", "\u{3000}b"]);
        assert!(dedent(vec![]).is_empty());
    }

    #[test]
    fn test_parse_js_engine() {
        let text = "```javascript {#js1 .deno}\n1\n```\n\n```typescript {#js2 .copy .node}\n1\n```\n";
        let tasks = parse_tasks(text);
        let engines: Vec<(&str, &str)> = tasks
            .iter()
            .map(|t| (t.name.as_str(), t.runner2.as_deref().unwrap()))
            .collect();
        assert_eq!(engines, vec![("js1", "deno"), ("js2", "node")]);
        // an unknown class falls back to the default engine, and never to `sh`
        let default_engine = find_js_engine("");
        assert!(["bun", "node"].contains(&default_engine.as_str()));
        for class in [".copy", ".sh", ".js", ".line-numbers"] {
            let tasks = parse_tasks(&format!("```javascript {{#hello {class}}}\nconsole.log(`a > b`);\n```\n"));
            assert_eq!(tasks[0].runner2.as_deref(), Some(default_engine.as_str()), "{class}");
        }
    }

    #[test]
    fn test_prompt_is_stripped_for_shell_only() {
        let code = "let $;\n$ = 5;\nconsole.log(`\n$ 5.00  \n`);";
        let block = |info: &str, code: &str| {
            let tasks = parse_tasks(&format!("```{info}\n{code}\n```\n"));
            tasks[0].code_block.clone().unwrap()
        };
        for info in ["javascript {#demo .node}", "typescript {#demo}", "java {#demo}", "kotlin {#demo}", "groovy {#demo}"] {
            assert_eq!(block(info, code), code, "{info}");
        }
        for info in ["shell {#demo}", "sh {#demo}", "bash {#demo}"] {
            assert_eq!(block(info, "$ echo hi\n$ echo $HOME"), "echo hi\necho $HOME", "{info}");
        }
    }

    /// From the README text to the output of the script.
    #[test]
    #[cfg(unix)]
    fn test_run_heredoc_nested_in_list() {
        let expected = "  hello\nAFTER\n";
        let blocks = [
            // top level
            "```shell {#demo}\ncat > \"$1\" <<EOF\n  hello\nEOF\necho AFTER >> \"$1\"\n```\n",
            // in a list item
            "- item\n\n  ```shell {#demo}\n  cat > \"$1\" <<EOF\n    hello\n  EOF\n  echo AFTER >> \"$1\"\n  ```\n",
            // in a list item with prompts
            "- item\n\n  ```shell {#demo}\n  $ cat > \"$1\" <<EOF\n    hello\n  EOF\n  $ echo AFTER >> \"$1\"\n  ```\n",
            // indented by tabs, with a blank line at the beginning
            "1. item\n\n\t```shell {#demo}\n\n\tcat > \"$1\" <<EOF\n\t  hello\n\tEOF\n\techo AFTER >> \"$1\"\n\t```\n",
        ];
        for text in blocks {
            let tasks = parse_tasks(text);
            assert_eq!(tasks.len(), 1, "{text}");
            let file = tempfile::NamedTempFile::new().unwrap();
            let path = file.path().to_str().unwrap();
            let output = run_shell_code_block("sh", tasks[0].code_block.as_deref().unwrap(), &[path], &[], false).unwrap();
            assert!(output.status.success(), "{text}");
            assert_eq!(std::fs::read_to_string(path).unwrap(), expected, "{text}");
        }
    }

    #[test]
    fn test_parse_dollar_variable_lines() {
        let code = "$ export NAME=tk\n$EDITOR README.md\n${CC:-cc} -o app main.c";
        let task = parse_task_from_code_block("demo", code, "sh", "");
        assert_eq!(
            task.code_block.as_deref(),
            Some("export NAME=tk\n$EDITOR README.md\n${CC:-cc} -o app main.c")
        );
    }

    #[test]
    fn test_find_fenced_code_blocks_in_order() {
        let text = "```javascript {#js}\nconsole.log(1)\n```\n\n~~~java {#java}\nSystem.out.println(1);\n~~~\n\n````shell {#sh}\necho '```'\n````\n";
        let blocks = find_fenced_code_blocks(text);
        let infos: Vec<&str> = blocks.iter().map(|(info, _)| *info).collect();
        assert_eq!(infos, vec!["javascript {#js}", "java {#java}", "shell {#sh}"]);
        assert_eq!(blocks[2].1, "echo '```'\n");
    }

    #[test]
    #[cfg(unix)]
    fn test_run_shell_code_block() {
        // state carries over between lines
        let output = run_shell_code_block("sh", "cd /\nX=1\ntest \"$(pwd)\" = / && test \"$X\" = 1", &[], &[], false).unwrap();
        assert!(output.status.success());
        // stops at the first failed line with its exit code
        let output = run_shell_code_block("sh", "false\necho should-not-run", &[], &[], false).unwrap();
        assert!(!output.status.success());
        // task arguments are the positional parameters
        let output = run_shell_code_block("sh", "test \"$1\" = x1 && test \"$#\" = 2", &["x1", "a b"], &[], false).unwrap();
        assert!(output.status.success());
        // syntax of bash
        let code = "names=(a \"b c\")\n[[ ${#names[@]} == 2 && $1 == x* ]]";
        let output = run_shell_code_block("bash", code, &["x1"], &[], false).unwrap();
        assert!(output.status.success());
        // heredoc keeps the indentation of its content
        let output = run_shell_code_block("sh", "test \"$(cat <<EOF\n  indented\nEOF\n)\" = \"  indented\"", &[], &[], false).unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn test_run_command_line_invalid() {
        assert!(run_command_line("", false).is_err());
        assert!(run_command_line("echo \"unclosed", false).is_err());
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run_js() {
        if let Ok(output) = run_task("myip", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("http-methods", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
