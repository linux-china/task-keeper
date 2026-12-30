//! Commands required by task runners and package managers

use crate::common::{get_npm_command, parse_package_json};

/// Command required to run tasks, such as `just` for `justfile`
#[derive(Clone, Copy)]
pub struct Tool {
    name: &'static str,
    url: &'static str,
    pub is_available: fn() -> bool,
    /// How to install it, or what can be used instead
    hint: &'static str,
}

impl Tool {
    pub const fn new(name: &'static str, url: &'static str, is_available: fn() -> bool) -> Self {
        Tool { name, url, is_available, hint: "" }
    }

    /// Text at the end of the message if the command is not available
    pub const fn with_hint(mut self, hint: &'static str) -> Self {
        self.hint = hint;
        self
    }

    /// Name of the command. It's `pnpm`, `yarn` or `bun` instead of `npm` if the project uses it.
    pub fn command_name(&self) -> &'static str {
        if self.name == "npm" {
            get_npm_command(&parse_package_json().unwrap_or_default())
        } else {
            self.name
        }
    }

    /// Message if the command is not available, and `file` is the file that requires it
    pub fn describe_missing(&self, file: &str) -> String {
        format!("{}({}) command not available for {}{}", self.command_name(), self.url, file, self.hint)
    }
}
