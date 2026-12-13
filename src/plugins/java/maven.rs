//! Maven plugin
//! Provides support for analyzing Java/Maven projects

pub mod analyzer;
pub mod parser;

pub use analyzer::MavenAnalyzer;
