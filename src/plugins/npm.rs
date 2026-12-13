//! NPM Plugin
//! Provide support for analyzing Node.js/npm/pnpm/yarn projects

pub mod analyzer;
pub mod parser;
pub mod scripts;

pub use analyzer::NpmAnalyzer;
pub use scripts::{
    resolve_command_tools, resolve_primary_tool, split_args, strip_exec_prefixes, test_override,
    NpmTool, ResolvedScript, ScriptResolver,
};
