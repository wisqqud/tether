// Tool registry: every capability Tether exposes, with its JSON schema.
// Platform-specific implementations live in tools/{input,screen,fs,shell,sys}.rs
// and register themselves into a ToolRegistry at startup.

pub mod fs;
pub mod input;
pub mod screen;
pub mod shell;
pub mod sys;

use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON schema for the `args` object
    pub schema: Value,
    /// Execute with the parsed args; returns the JSON result
    pub run: fn(&Value) -> Result<Value, String>,
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<&'static str, Tool>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        let mut r = Self {
            tools: BTreeMap::new(),
        };
        crate::tools::input::register(&mut r);
        crate::tools::screen::register(&mut r);
        crate::tools::fs::register(&mut r);
        crate::tools::shell::register(&mut r);
        crate::tools::sys::register(&mut r);
        r
    }

    pub fn insert(&mut self, tool: Tool) {
        self.tools.insert(tool.name, tool);
    }

    pub fn get(&self, name: &str) -> Option<&Tool> {
        self.tools.get(name)
    }

    pub fn catalog(&self, allow: Option<&Vec<String>>) -> Value {
        let list: Vec<Value> = self
            .tools
            .values()
            .filter(|t| allow.is_none_or(|a| a.iter().any(|n| n == t.name)))
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "args": t.schema,
                })
            })
            .collect();
        json!({ "tools": list, "count": list.len() })
    }
}
