//! Kotlin Analyzer Module
//! Provides analysis support for the Kotlin toolchain (kotlinc / Gradle / Maven).

pub mod analyzer;
pub mod parser;

pub use analyzer::KotlinAnalyzer;
