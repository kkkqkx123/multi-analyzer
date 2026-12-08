//! Scala Analyzer Module
//! Provides analysis support for the Scala toolchain (scalac / sbt / scala-cli).

pub mod analyzer;
pub mod parser;

pub use analyzer::ScalaAnalyzer;
