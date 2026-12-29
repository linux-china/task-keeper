use crate::command_utils::{run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use regex::Regex;
use std::collections::HashSet;
use std::env;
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
        .and_then(std::fs::read_to_string)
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

fn get_dsn_url() -> Option<String> {
    if let Ok(url) = env::var("DSN_URL") {
        Some(url)
    } else {
        env::current_dir()
            .map(|dir| dir.join("queries.sql"))
            .and_then(std::fs::read_to_string)
            .ok()?
            .lines()
            .find(|line| line.starts_with("-- DSN_URL="))
            .map(|line| line[line.find('=').unwrap() + 1..].trim().to_string())
    }
}

fn create_task(task_name: &str, sql_lines: &[&str]) -> Task {
    task!(task_name, "usql", "", "", Some(sql_lines.join("\n")))
}

/// 提取 SQL 中的 `:xx` 形式的参数名称
fn extract_sql_parameters(sql: &str) -> Vec<String> {
    let re = Regex::new(r":([a-zA-Z_][a-zA-Z0-9_]*)").unwrap();
    let mut seen = HashSet::new();
    let mut params = Vec::new();
    for cap in re.captures_iter(sql) {
        let param_name = cap.get(1).unwrap().as_str().to_string();
        if seen.insert(param_name.clone()) {
            params.push(param_name);
        }
    }
    params
}

/// 使用给定的参数值替换 SQL 中的占位符
fn replace_sql_with_values(sql: &str, params: &[String], values: &[String]) -> String {
    let mut result = sql.to_string();
    for (param, value) in params.iter().zip(values.iter()) {
        let placeholder = format!(":{}", param);
        let replacement = format!("'{}'", value.replace("'", "''"));
        result = result.replace(&placeholder, &replacement);
    }
    result
}

/// 使用自定义输入提供者替换 SQL 中的占位符
/// `input_provider` 接收参数名，返回对应的值
fn replace_sql_parameters_with_provider<F>(sql: &str, input_provider: F) -> String
where
    F: Fn(&str) -> String,
{
    let params = extract_sql_parameters(sql);
    if params.is_empty() {
        return sql.to_string();
    }
    let values: Vec<String> = params.iter().map(|param| input_provider(param)).collect();
    replace_sql_with_values(sql, &params, &values)
}

/// 提示用户输入参数值并替换 SQL 中的占位符
fn replace_sql_parameters(sql: &str) -> String {
    replace_sql_parameters_with_provider(sql, |param| {
        let prompt = format!("Please input value for '{}': ", param);
        rprompt::prompt_reply(&prompt).unwrap_or_default()
    })
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let dsn_url = get_dsn_url();
    if dsn_url.is_none() {
        return Err(Report::new(KeeperError::TaskNotFound(task.to_string())));
    }
    let dns_url = dsn_url.unwrap();
    let tasks = list_tasks()?;
    let task = tasks
        .iter()
        .find(|t| t.name == task)
        .ok_or_else(|| KeeperError::TaskNotFound(task.to_string()))?;
    let sql = task.code_block.clone().unwrap();
    // 提取 SQL 中的 `:xx` 形式的所有参数，提示用户输入，然后进行替换
    let sql = replace_sql_parameters(&sql);
    let mut args = vec![];
    args.extend(global_args);
    args.extend(task_args);
    args.push("-c");
    args.push(&sql);
    args.push(&dns_url);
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

    #[test]
    fn test_extract_sql_parameters() {
        // 测试基本参数提取
        let sql = "SELECT * FROM users WHERE name = :name AND age > :age";
        let params = extract_sql_parameters(sql);
        assert_eq!(params, vec!["name", "age"]);

        // 测试无参数的 SQL
        let sql_no_params = "SELECT * FROM users";
        let params_empty = extract_sql_parameters(sql_no_params);
        assert!(params_empty.is_empty());

        // 测试重复参数（应该去重）
        let sql_dup = "SELECT * FROM users WHERE name = :name OR nickname = :name";
        let params_dup = extract_sql_parameters(sql_dup);
        assert_eq!(params_dup, vec!["name"]);

        // 测试下划线参数名
        let sql_underscore = "SELECT * FROM users WHERE user_id = :user_id";
        let params_underscore = extract_sql_parameters(sql_underscore);
        assert_eq!(params_underscore, vec!["user_id"]);
    }

    #[test]
    fn test_replace_sql_with_values() {
        // 测试基本替换
        let sql = "SELECT * FROM users WHERE name = :name AND age > :age";
        let params = vec!["name".to_string(), "age".to_string()];
        let values = vec!["Alice".to_string(), "25".to_string()];
        let result = replace_sql_with_values(sql, &params, &values);
        assert_eq!(
            result,
            "SELECT * FROM users WHERE name = 'Alice' AND age > '25'"
        );

        // 测试单引号转义
        let sql_quote = "SELECT * FROM users WHERE name = :name";
        let params_quote = vec!["name".to_string()];
        let values_quote = vec!["O'Brien".to_string()];
        let result_quote = replace_sql_with_values(sql_quote, &params_quote, &values_quote);
        assert_eq!(result_quote, "SELECT * FROM users WHERE name = 'O''Brien'");

        // 测试无参数的 SQL
        let sql_no_params = "SELECT * FROM users";
        let result_no_params = replace_sql_with_values(sql_no_params, &[], &[]);
        assert_eq!(result_no_params, "SELECT * FROM users");

        // 测试重复参数的替换
        let sql_dup = "SELECT * FROM users WHERE name = :name OR nickname = :name";
        let params_dup = vec!["name".to_string()];
        let values_dup = vec!["test".to_string()];
        let result_dup = replace_sql_with_values(sql_dup, &params_dup, &values_dup);
        assert_eq!(
            result_dup,
            "SELECT * FROM users WHERE name = 'test' OR nickname = 'test'"
        );
    }

    #[test]
    fn test_replace_sql_parameters_with_provider() {
        // 测试基本替换 - 使用模拟输入
        let sql = "SELECT * FROM users WHERE name = :name AND age > :age";
        let mock_inputs = std::collections::HashMap::from([
            ("name", "Alice"),
            ("age", "25"),
        ]);
        let sql_replaced = replace_sql_parameters_with_provider(sql, |param| {
            mock_inputs.get(param).unwrap_or(&"").to_string()
        });
        assert_eq!(
            sql_replaced,
            "SELECT * FROM users WHERE name = 'Alice' AND age > '25'"
        );
    
        // 测试无参数的 SQL
        let sql_no_params = "SELECT * FROM users";
        let result_no_params = replace_sql_parameters_with_provider(sql_no_params, |_| String::new());
        assert_eq!(result_no_params, "SELECT * FROM users");
    
        // 测试单引号转义
        let sql_quote = "SELECT * FROM users WHERE name = :name";
        let result_quote = replace_sql_parameters_with_provider(sql_quote, |_| "O'Brien".to_string());
        assert_eq!(result_quote, "SELECT * FROM users WHERE name = 'O''Brien'");
    }
}
