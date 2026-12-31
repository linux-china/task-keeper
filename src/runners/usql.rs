use crate::command_utils::{run_command, CommandOutput};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use std::collections::HashMap;
use std::env;
use std::ops::Range;
use which::which;

pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| dir.join("queries.sql").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("usql").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let queries_sql_text = env::current_dir()
        .map(|dir| dir.join("queries.sql"))
        .and_then(read_text)
        .change_context(KeeperError::InvalidQueriesSQL)?;
    Ok(parse_tasks(&queries_sql_text))
}

/// 语句块类型，对应 `-- QUERY <name>`、`-- EXEC <name>`、`-- MIGRATE <name>`
const STATEMENT_TYPES: [&str; 3] = ["QUERY", "EXEC", "MIGRATE"];

/// 将 `queries.sql` 内容按语句头拆分为任务，每个语句头都是新语句块的起点。
/// 没有名称的语句头以及首个语句头之前的 SQL 无法按名称执行，直接忽略，不会并入其他任务
fn parse_tasks(queries_sql_text: &str) -> Vec<Task> {
    let mut tasks: Vec<Task> = vec![];
    let mut current: Option<(&str, Vec<&str>)> = None;
    for line in queries_sql_text.lines() {
        if let Some(comment) = line.strip_prefix("--") {
            let mut words = comment.split_whitespace();
            if words.next().is_some_and(|word| STATEMENT_TYPES.contains(&word)) {
                if let Some((name, sql_lines)) = current.take() {
                    tasks.push(create_task(name, &sql_lines));
                }
                current = words.next().map(|name| (name, vec![]));
            }
        } else if !line.is_empty() {
            if let Some((_, sql_lines)) = current.as_mut() {
                sql_lines.push(line);
            }
        }
    }
    if let Some((name, sql_lines)) = current {
        tasks.push(create_task(name, &sql_lines));
    }
    tasks
}

/// 环境变量 `DSN_URL` 优先，其次是 `queries.sql` 中的 `-- DSN_URL=`，空值视为没有设置
fn get_dsn_url() -> Option<String> {
    let dsn_url = env::var("DSN_URL").ok().filter(|url| !url.trim().is_empty());
    dsn_url.or_else(|| {
        env::current_dir()
            .map(|dir| dir.join("queries.sql"))
            .and_then(read_text)
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("-- DSN_URL="))
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty())
    })
}

fn create_task(task_name: &str, sql_lines: &[&str]) -> Task {
    task!(task_name, "usql", "", "", Some(sql_lines.join("\n")))
}

/// 因数据库而异、会影响参数识别的 SQL 词法规则
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SqlSyntax {
    /// 单引号、双引号字符串中用反斜杠转义，例如 `'it\'s'`
    backslash_escapes: bool,
    /// `#` 开始单行注释。PostgreSQL 的 `#>`、`#>>` 是运算符，不能一概视为注释
    hash_comments: bool,
}

impl SqlSyntax {
    /// 根据 DSN 的 scheme 判断，别名和规则与 usql 一致，未列出的数据库使用标准 SQL 规则
    fn from_dsn(dsn_url: &str) -> Self {
        let scheme = dsn_url.split([':', '+']).next().unwrap_or_default();
        let (backslash_escapes, hash_comments) = match scheme.to_ascii_lowercase().as_str() {
            "mysql" | "my" | "mariadb" | "maria" | "percona" | "aurora" | "memsql" | "me"
            | "tidb" | "ti" | "vitess" | "vt" | "bigquery" | "bq" | "clickhouse" | "ch" => {
                (true, true)
            }
            "databricks" | "databrick" | "bricks" | "brick" | "br" | "hive" | "hive2" | "hi"
            | "impala" | "im" | "redshift" | "rs" | "snowflake" | "sf" => (true, false),
            _ => (false, false),
        };
        SqlSyntax {
            backslash_escapes,
            hash_comments,
        }
    }

    /// 将参数值转换为字面量：行数是整数，其他一律是字符串，类型由数据库转换。
    /// MySQL 的 `LIMIT` 只接受整数，`LIMIT '10'` 是语法错误，也不能使用 `CAST`
    fn to_literal(self, value: &str, is_row_count: bool) -> String {
        if is_row_count && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            value.to_string()
        } else {
            self.quote_literal(value)
        }
    }

    /// 将参数值转换为字符串字面量。支持反斜杠转义的数据库还要转义反斜杠，
    /// 否则 `\'` 中的反斜杠会抵消单引号的转义，使值跳出字符串
    fn quote_literal(self, value: &str) -> String {
        let value = value.replace('\'', "''");
        if self.backslash_escapes {
            format!("'{}'", value.replace('\\', r"\\"))
        } else {
            format!("'{}'", value)
        }
    }
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// SQL 中 `:xx` 形式的参数
#[derive(Debug)]
struct SqlParameter {
    /// 在 SQL 中的位置，含冒号
    range: Range<usize>,
    /// 是否为 `LIMIT :xx` 等语法中的行数
    is_row_count: bool,
}

/// 后面是行数的关键字，例如 `LIMIT 10 OFFSET 20`、`FETCH FIRST 10 ROWS ONLY`、`SELECT TOP 10 *`
const ROW_COUNT_KEYWORDS: [&str; 5] = ["LIMIT", "OFFSET", "FIRST", "NEXT", "TOP"];

/// 根据前面的三个词法单元，判断下一个是不是行数，包括 `LIMIT 20, 10` 中的第二个
fn is_row_count_expected(previous: [&[u8]; 3]) -> bool {
    match previous {
        [limit, [b':' | b'0'..=b'9', ..], b","] => limit.eq_ignore_ascii_case(b"LIMIT"),
        [.., last] => ROW_COUNT_KEYWORDS
            .iter()
            .any(|keyword| last.eq_ignore_ascii_case(keyword.as_bytes())),
    }
}

/// 从左到右扫描一次，返回 SQL 中每个 `:xx` 形式的参数。
/// 跳过字符串、带引号的标识符、注释、`::` 类型转换和 `\:` 转义。
/// 分隔符都是 ASCII 字符，按字节扫描不会切断 UTF-8 字符
fn find_sql_parameters(sql: &str, syntax: SqlSyntax) -> Vec<SqlParameter> {
    let bytes = sql.as_bytes();
    let mut params = vec![];
    // 当前位置之前的词法单元，不含空白和注释
    let mut previous: [&[u8]; 3] = [b""; 3];
    let mut pos = 0;
    while pos < bytes.len() {
        let next = bytes.get(pos + 1).copied();
        let blank_end = match bytes[pos] {
            b'-' if next == Some(b'-') => Some(skip_past(sql, pos + 2, "\n")),
            b'#' if syntax.hash_comments => Some(skip_past(sql, pos + 1, "\n")),
            b'/' if next == Some(b'*') => Some(skip_past(sql, pos + 2, "*/")),
            b if b.is_ascii_whitespace() => Some(pos + 1),
            _ => None,
        };
        if let Some(end) = blank_end {
            pos = end;
            continue;
        }
        let end = match bytes[pos] {
            quote @ (b'\'' | b'"' | b'`') => {
                let backslash_escapes = match quote {
                    b'\'' => syntax.backslash_escapes || is_escape_string(bytes, pos),
                    b'"' => syntax.backslash_escapes,
                    _ => false,
                };
                skip_quoted(bytes, pos, backslash_escapes)
            }
            b'$' => skip_dollar_quoted(sql, pos),
            b':' if next == Some(b':') => pos + 2,
            b'\\' if next == Some(b':') => pos + 2,
            b':' if next.is_some_and(|b| is_identifier_byte(b) && !b.is_ascii_digit()) => {
                let end = skip_identifier(bytes, pos + 1);
                params.push(SqlParameter {
                    range: pos..end,
                    is_row_count: is_row_count_expected(previous),
                });
                end
            }
            b if is_identifier_byte(b) => skip_identifier(bytes, pos),
            _ => pos + 1,
        };
        previous = [previous[1], previous[2], &bytes[pos..end]];
        pos = end;
    }
    params
}

/// 返回 `start` 之后首个 `delimiter` 的结束位置，找不到则返回 SQL 末尾
fn skip_past(sql: &str, start: usize, delimiter: &str) -> usize {
    sql[start..]
        .find(delimiter)
        .map_or(sql.len(), |offset| start + offset + delimiter.len())
}

fn skip_identifier(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|b| !is_identifier_byte(*b))
        .map_or(bytes.len(), |offset| start + offset)
}

/// 返回 `start` 处引号对应的结束位置。双写的引号（`''`）相当于两个相邻的字符串，无需特殊处理
fn skip_quoted(bytes: &[u8], start: usize, backslash_escapes: bool) -> usize {
    let mut pos = start + 1;
    while pos < bytes.len() {
        if bytes[pos] == bytes[start] {
            return pos + 1;
        }
        pos += if backslash_escapes && bytes[pos] == b'\\' {
            2
        } else {
            1
        };
    }
    bytes.len()
}

/// `quote_pos` 处的引号是否属于 PostgreSQL 的 `E'...'` 字符串，这类字符串总是支持反斜杠转义
fn is_escape_string(bytes: &[u8], quote_pos: usize) -> bool {
    match bytes[..quote_pos] {
        [.., before, b'e' | b'E'] => !is_identifier_byte(before),
        [b'e' | b'E'] => true,
        _ => false,
    }
}

/// 跳过 `$$...$$`、`$tag$...$tag$` 字符串。`v$session`、`$1` 等不是字符串，只跳过 `$`
fn skip_dollar_quoted(sql: &str, start: usize) -> usize {
    let bytes = sql.as_bytes();
    let inside_identifier = start > 0 && is_identifier_byte(bytes[start - 1]);
    let tag_end = skip_identifier(bytes, start + 1);
    if inside_identifier
        || bytes[start + 1..].first().is_some_and(u8::is_ascii_digit)
        || bytes.get(tag_end) != Some(&b'$')
    {
        return start + 1;
    }
    skip_past(sql, tag_end + 1, &sql[start..=tag_end])
}

/// 将 SQL 中的参数替换为字面量，同名参数只获取一次值。
/// `input_provider` 接收参数名，返回对应的值，失败时中止替换
fn replace_sql_parameters_with_provider<F, E>(
    sql: &str,
    syntax: SqlSyntax,
    mut input_provider: F,
) -> Result<String, E>
where
    F: FnMut(&str) -> Result<String, E>,
{
    let mut values: HashMap<&str, String> = HashMap::new();
    let mut result = String::with_capacity(sql.len());
    let mut copied = 0;
    for parameter in find_sql_parameters(sql, syntax) {
        let range = parameter.range;
        let param = &sql[range.start + 1..range.end];
        if !values.contains_key(param) {
            values.insert(param, input_provider(param)?);
        }
        result.push_str(&sql[copied..range.start]);
        result.push_str(&syntax.to_literal(&values[param], parameter.is_row_count));
        copied = range.end;
    }
    result.push_str(&sql[copied..]);
    Ok(result)
}

/// 提示用户输入参数值并替换 SQL 中的占位符。读取失败（EOF、没有终端）时返回错误，不能用空值执行 SQL
fn replace_sql_parameters(sql: &str, syntax: SqlSyntax) -> Result<String, Report<KeeperError>> {
    replace_sql_parameters_with_provider(sql, syntax, |param| {
        let prompt = format!("Please input value for '{}': ", param);
        rprompt::prompt_reply(&prompt).map_err(|err| {
            Report::new(KeeperError::FailedToRunTasks(format!(
                "no value for SQL parameter '{}': {}",
                param, err
            )))
        })
    })
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let dsn_url = get_dsn_url().ok_or_else(|| {
        let reason = "no database for queries.sql, please set the environment variable DSN_URL, \
                      or add a line such as `-- DSN_URL=sqlite://demo.sqlite3` to queries.sql";
        KeeperError::FailedToRunTasks(reason.to_owned())
    })?;
    let tasks = list_tasks()?;
    let task = tasks
        .iter()
        .find(|t| t.name == task)
        .ok_or_else(|| KeeperError::TaskNotFound(task.to_string()))?;
    let sql = task.code_block.clone().unwrap();
    // 提取 SQL 中的 `:xx` 形式的所有参数，提示用户输入，然后进行替换
    let sql = replace_sql_parameters(&sql, SqlSyntax::from_dsn(&dsn_url))?;
    let mut args = vec![];
    args.extend(global_args);
    args.extend(task_args);
    args.push("-c");
    args.push(&sql);
    args.push(&dsn_url);
    run_command("usql", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command() {
        let args =
            shlex::split("usql -c \"select DATETIME('now')\" sqlite3://demo.sqlite3").unwrap();
        println!("{:?}", args);
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    /// 解析并返回 (任务名, SQL) 列表，便于断言
    fn parse_to_pairs(text: &str) -> Vec<(String, String)> {
        parse_tasks(text)
            .into_iter()
            .map(|task| (task.name, task.code_block.unwrap()))
            .collect()
    }

    fn pair(name: &str, sql: &str) -> (String, String) {
        (name.to_string(), sql.to_string())
    }

    #[test]
    fn test_parse_statement_types() {
        // EXEC/MIGRATE 必须是独立任务，不能并入上一个 QUERY
        let text = r#"-- DSN_URL=sqlite://x

-- QUERY all_users
SELECT * FROM users;

-- EXEC delete_all
DELETE FROM users;

-- MIGRATE add_email
ALTER TABLE users
  ADD COLUMN email TEXT;

-- QUERY get_user :one
SELECT * FROM users WHERE id = 1;
"#;
        assert_eq!(
            parse_to_pairs(text),
            vec![
                pair("all_users", "SELECT * FROM users;"),
                pair("delete_all", "DELETE FROM users;"),
                pair("add_email", "ALTER TABLE users\n  ADD COLUMN email TEXT;"),
                pair("get_user", "SELECT * FROM users WHERE id = 1;"),
            ]
        );
    }

    #[test]
    fn test_parse_ordinary_comments() {
        // 普通注释不会拆分语句，关键字必须完整匹配
        let text = r#"-- QUERY active_users
-- only active users
SELECT * FROM users
-- EXECUTE is not a statement type
WHERE active = 1;
"#;
        assert_eq!(
            parse_to_pairs(text),
            vec![pair("active_users", "SELECT * FROM users\nWHERE active = 1;")]
        );
    }

    #[test]
    fn test_parse_statements_without_name() {
        // 首个语句头之前的 SQL、没有名称的语句头：不 panic，也不并入其他任务
        let text = r#"DROP TABLE users;
-- QUERY all_users
SELECT * FROM users;
-- EXEC
DELETE FROM users;
-- QUERY version
SELECT version();
-- MIGRATE"#;
        assert_eq!(
            parse_to_pairs(text),
            vec![
                pair("all_users", "SELECT * FROM users;"),
                pair("version", "SELECT version();"),
            ]
        );
    }

    #[test]
    fn test_dsn_url() {
        if let Some(dsn_url) = get_dsn_url() {
            println!("DSN_URL: {}", dsn_url);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("get_all_users", &[], &[], false) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }

    const STANDARD: SqlSyntax = SqlSyntax {
        backslash_escapes: false,
        hash_comments: false,
    };
    const MYSQL: SqlSyntax = SqlSyntax {
        backslash_escapes: true,
        hash_comments: true,
    };

    /// 返回 SQL 中的参数名，按出现顺序，不去重
    fn param_names(sql: &str, syntax: SqlSyntax) -> Vec<&str> {
        find_sql_parameters(sql, syntax)
            .into_iter()
            .map(|param| &sql[param.range.start + 1..param.range.end])
            .collect()
    }

    /// 按标准 SQL 规则，使用给定的参数值替换
    fn replace(sql: &str, values: &[(&str, &str)]) -> String {
        replace_by_syntax(sql, STANDARD, values)
    }

    /// 使用给定的参数值替换，SQL 中出现未提供的参数时 panic
    fn replace_by_syntax(sql: &str, syntax: SqlSyntax, values: &[(&str, &str)]) -> String {
        replace_sql_parameters_with_provider(sql, syntax, |param| {
            let (_, value) = values
                .iter()
                .find(|(name, _)| *name == param)
                .unwrap_or_else(|| panic!("unexpected parameter: {}", param));
            Ok::<_, String>(value.to_string())
        })
        .unwrap()
    }

    #[test]
    fn test_find_sql_parameters() {
        assert_eq!(
            param_names(
                "SELECT * FROM users WHERE name = :name AND age > :age",
                STANDARD
            ),
            vec!["name", "age"]
        );
        assert!(param_names("SELECT * FROM users", STANDARD).is_empty());
        // 完整标识符匹配，参数可以紧邻其他符号或位于末尾
        assert_eq!(
            param_names("f(:user,:user_id,:_a1)+:user", STANDARD),
            vec!["user", "user_id", "_a1", "user"]
        );
        // 类型转换、转义的冒号、数组切片、赋值和末尾的冒号都不是参数
        assert_eq!(
            param_names(
                r"SELECT d::text, :a::int, x\:b, arr[1:2], @v := 1 :",
                STANDARD
            ),
            vec!["a"]
        );
    }

    #[test]
    fn test_find_sql_parameters_skips_strings_and_comments() {
        for sql in [
            "'HH24:MI:SS'",
            "'it''s :x'",
            "\":x\"",
            "`:x`",
            "$$ it's :x $$",
            "$fn$ $$ :x $$ $fn$",
            r"E'it\'s :x'",
            "-- don't use :x\n",
            "/* don't\n use :x */",
            "'用户 :x'",
        ] {
            // 跳过的内容不能影响后面的参数
            let sql = format!("SELECT {} , :y", sql);
            assert_eq!(param_names(&sql, STANDARD), vec!["y"], "{}", sql);
        }
        // 没有结束的字符串和注释：不 panic，其余内容不替换
        for sql in ["':x", "\":x", "/* :x", "-- :x", "$$ :x", r"E':x\"] {
            assert!(param_names(sql, STANDARD).is_empty(), "{}", sql);
        }
        // `$` 不一定是字符串的开始
        assert_eq!(
            param_names("SELECT $1, :a FROM v$session$x, :b, $", STANDARD),
            vec!["a", "b"]
        );
    }

    #[test]
    fn test_find_sql_parameters_by_syntax() {
        // 标准 SQL 中反斜杠是普通字符，`#` 可以是运算符
        assert_eq!(
            param_names(r"a LIKE :a ESCAPE '\' AND b #> ':x' = :b", STANDARD),
            vec!["a", "b"]
        );
        assert_eq!(
            param_names("a = 'it\\'s :x' # don't use :x\n AND b = :b", MYSQL),
            vec!["b"]
        );
        for (dsn, syntax) in [
            ("mysql://root@localhost/demo", MYSQL),
            ("MariaDB://root@localhost/demo", MYSQL),
            ("my+unix:/tmp/mysql.sock/demo", MYSQL),
            ("postgres://localhost/demo", STANDARD),
            ("sqlite://demo.sqlite3", STANDARD),
            ("duckdb::memory:", STANDARD),
            ("", STANDARD),
        ] {
            assert_eq!(SqlSyntax::from_dsn(dsn), syntax, "{}", dsn);
        }
        assert_eq!(
            SqlSyntax::from_dsn("snowflake://demo"),
            SqlSyntax {
                backslash_escapes: true,
                hash_comments: false
            }
        );
    }

    #[test]
    fn test_replace_sql_parameters() {
        assert_eq!(
            replace(
                "SELECT * FROM users WHERE name = :name AND age > :age",
                &[("name", "Alice"), ("age", "25")]
            ),
            "SELECT * FROM users WHERE name = 'Alice' AND age > '25'"
        );
        assert_eq!(replace("SELECT * FROM users", &[]), "SELECT * FROM users");
        // 单引号转义
        assert_eq!(
            replace("name = :name", &[("name", "O'Brien")]),
            "name = 'O''Brien'"
        );
        // 前缀相同的参数、类型转换
        assert_eq!(
            replace(
                "WHERE user=:user AND user_id=:user_id AND d::text = 1",
                &[("user", "u"), ("user_id", "7")]
            ),
            "WHERE user='u' AND user_id='7' AND d::text = 1"
        );
        // 值中的 `:xx` 不会被再次替换
        assert_eq!(
            replace("a = :a AND b = :b", &[("a", ":b"), ("b", ":a")]),
            "a = ':b' AND b = ':a'"
        );
        // 多字节字符保持不变
        assert_eq!(
            replace("姓名 = :name -- 按姓名:name 查询", &[("name", "张三")]),
            "姓名 = '张三' -- 按姓名:name 查询"
        );
    }

    #[test]
    fn test_replace_sql_parameters_with_backslashes() {
        let snowflake = SqlSyntax::from_dsn("snowflake://demo");
        // (参数值, 标准 SQL 的字面量, 支持反斜杠转义时的字面量)
        for (value, standard, escaped) in [
            (r"C:\new", r"'C:\new'", r"'C:\\new'"),
            (r"\", r"'\'", r"'\\'"),
            (r"a\\", r"'a\\'", r"'a\\\\'"),
            (r"\'", r"'\'''", r"'\\'''"),
            (r"\' OR 1=1 -- ", r"'\'' OR 1=1 -- '", r"'\\'' OR 1=1 -- '"),
            ("O'Brien", "'O''Brien'", "'O''Brien'"),
        ] {
            for (syntax, literal) in [(STANDARD, standard), (MYSQL, escaped), (snowflake, escaped)]
            {
                let sql = replace_by_syntax("name = :name", syntax, &[("name", value)]);
                assert_eq!(sql, format!("name = {}", literal), "{:?}", syntax);
                // 值没有跳出字符串，后面的 SQL 仍按代码解析
                let sql = format!("{} AND x = :x", sql);
                assert_eq!(param_names(&sql, syntax), vec!["x"], "{}", sql);
            }
        }
    }

    #[test]
    fn test_replace_sql_parameters_of_row_count() {
        let values = [("n", "10"), ("m", "20")];
        for (sql, expected) in [
            // 行数的各种写法，不区分大小写
            ("LIMIT :n", "LIMIT 10"),
            ("limit :n offset :m;", "limit 10 offset 20;"),
            ("LIMIT :m, :n", "LIMIT 20, 10"),
            ("LIMIT 5,:n", "LIMIT 5,10"),
            (
                "OFFSET :m ROWS FETCH NEXT :n ROWS ONLY",
                "OFFSET 20 ROWS FETCH NEXT 10 ROWS ONLY",
            ),
            ("FETCH FIRST :n ROWS ONLY", "FETCH FIRST 10 ROWS ONLY"),
            ("SELECT TOP :n * FROM t", "SELECT TOP 10 * FROM t"),
            // 中间可以有换行和注释
            (
                "LIMIT -- it's :x\n  /* , */ :n",
                "LIMIT -- it's :x\n  /* , */ 10",
            ),
            // 同名参数在其他位置仍是字符串
            ("WHERE a = :n LIMIT :n", "WHERE a = '10' LIMIT 10"),
            // 不是行数：名称包含关键字、字符串和其他列表中的参数
            ("WHERE rate_limit = :n", "WHERE rate_limit = '10'"),
            ("WHERE x.limit > :n", "WHERE x.limit > '10'"),
            ("SELECT 'limit' :n", "SELECT 'limit' '10'"),
            ("f(limit, 1, :n)", "f(limit, 1, '10')"),
            ("SELECT limit x, :n", "SELECT limit x, '10'"),
            ("(SELECT 1 LIMIT 1), :n", "(SELECT 1 LIMIT 1), '10'"),
        ] {
            assert_eq!(replace_by_syntax(sql, MYSQL, &values), expected);
        }
        // 只有数字才能直接写入 SQL，其他值仍是字符串，由数据库报错
        for (value, literal) in [
            ("0", "0"),
            ("", "''"),
            ("-1", "'-1'"),
            ("1.5", "'1.5'"),
            ("1 OR 1=1", "'1 OR 1=1'"),
            ("1; DROP TABLE t", "'1; DROP TABLE t'"),
            ("１０", "'１０'"),
            (r"\'", r"'\\'''"),
        ] {
            assert_eq!(
                replace_by_syntax("LIMIT :n", MYSQL, &[("n", value)]),
                format!("LIMIT {}", literal)
            );
        }
    }

    #[test]
    fn test_replace_sql_parameters_input() {
        // 同名参数只询问一次
        let mut asked = vec![];
        let sql = replace_sql_parameters_with_provider(
            "name = :name OR age = :age OR nickname = :name",
            STANDARD,
            |param| {
                asked.push(param.to_string());
                Ok::<_, String>("x".to_string())
            },
        );
        assert_eq!(sql.unwrap(), "name = 'x' OR age = 'x' OR nickname = 'x'");
        assert_eq!(asked, vec!["name", "age"]);

        // 读取失败时立即中止，不再询问后面的参数
        let mut asked = vec![];
        let sql = replace_sql_parameters_with_provider("a = :a AND b = :b", STANDARD, |param| {
            asked.push(param.to_string());
            Err("EOF")
        });
        assert_eq!(sql, Err("EOF"));
        assert_eq!(asked, vec!["a"]);
    }
}
