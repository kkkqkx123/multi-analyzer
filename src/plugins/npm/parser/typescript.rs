//! TypeScript compiler (tsc) diagnostic parsing.

use crate::core::{Issue, Location};
use super::NpmParser;

impl NpmParser {
    pub(super) fn parse_typescript_format(&self, line: &str) -> Option<Issue> {
        self.base.parse_parentheses_format(line).or_else(|| {
            let parts: Vec<&str> = line.splitn(4, ':').collect();
            if parts.len() >= 3 {
                let file_path = parts[0].trim();
                let line_num = parts[1].trim().parse::<u32>().ok()?;
                let rest = parts[2..].join(":");

                let rest_parts: Vec<&str> = rest.splitn(2, ['-', ':']).collect();
                if rest_parts.len() >= 2 {
                    let col_num = rest_parts[0].trim().parse::<u32>().ok()?;
                    let level_msg = rest_parts[1].trim();

                    let level = self.base.detect_level(level_msg)?;

                    let message = if let Some(colon_pos) = level_msg.find(':') {
                        level_msg[colon_pos + 1..].trim().to_string()
                    } else {
                        level_msg.to_string()
                    };

                    let location = Location::new(file_path.to_string())
                        .with_line(line_num)
                        .with_column(col_num);

                    return Some(Issue::new(level, message, location));
                }
            }
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::IssueLevel;

    #[test]
    fn test_parse_typescript_parentheses() {
        let parser = NpmParser::new();
        let line = "src/file.ts(10,5): error TS1234: Message";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Failed to parse");

        assert_eq!(issue.location.file_path, "src/file.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert_eq!(issue.message, "Message");
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.code.is_some());
    }
    #[test]
    fn test_parse_eslint_compact_format() {
        let parser = NpmParser::new();

        // Test ESLint compact format: file:line:col: level message
        let line = "src/index.js:1:1: error: Missing semicolon semi";
        let issue = parser.parse_typescript_format(line);

        assert!(issue.is_some(), "Should parse ESLint compact format");
        let issue = issue.unwrap();
        assert_eq!(issue.location.file_path, "src/index.js");
        assert_eq!(issue.location.line_number, Some(1));
        assert_eq!(issue.location.column_number, Some(1));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Missing semicolon"));
    }
    #[test]
    fn test_parse_eslint_compact_format_warning() {
        let parser = NpmParser::new();

        // Test ESLint compact format with warning
        let line = "src/index.js:2:5: warning: Unused variable 'foo' no-unused-vars";
        let issue = parser.parse_typescript_format(line);

        assert!(
            issue.is_some(),
            "Should parse ESLint compact format warning"
        );
        let issue = issue.unwrap();
        assert_eq!(issue.location.file_path, "src/index.js");
        assert_eq!(issue.location.line_number, Some(2));
        assert_eq!(issue.location.column_number, Some(5));
        assert!(matches!(issue.level, IssueLevel::Warning));
        assert!(issue.message.contains("Unused variable"));
    }
    #[test]
    fn test_parse_tsc_native_format() {
        let parser = NpmParser::new();
        // tsc native format: file.ts(line,col): error TS2345: message
        let line = "src/app.ts(10,5): error TS2345: Type 'X' is not assignable to type 'Y'";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc native format");

        assert_eq!(issue.location.file_path, "src/app.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Type 'X' is not assignable"));
    }
    #[test]
    fn test_parse_tsc_flag_format() {
        let parser = NpmParser::new();
        // tsc flag format: file.ts:line:col - error TS2345: message
        let line =
            "src/app.ts:5:3 - error TS2322: Type 'string' is not assignable to type 'number'";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc flag format");

        assert_eq!(issue.location.file_path, "src/app.ts");
        assert_eq!(issue.location.line_number, Some(5));
        assert_eq!(issue.location.column_number, Some(3));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Type 'string' is not assignable"));
    }
    #[test]
    fn test_parse_tsc_warning_flag_format() {
        let parser = NpmParser::new();
        // tsc with warning: file.ts:line:col - warning TS6133: message
        let line = "src/util.ts:10:7 - warning TS6133: 'unusedVar' is declared but its value is never read";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc warning format");

        assert_eq!(issue.location.file_path, "src/util.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(7));
        assert!(matches!(issue.level, IssueLevel::Warning));
        assert!(issue.message.contains("unusedVar"));
    }
}
