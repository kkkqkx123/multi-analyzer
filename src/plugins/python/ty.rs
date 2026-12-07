//! Ty plugin
//! Provides support for analyzing Python projects with the ty type checker.

pub mod analyzer;
pub mod parser;

pub use analyzer::TyAnalyzer;
