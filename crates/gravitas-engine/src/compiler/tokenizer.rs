#![allow(clippy::arithmetic_side_effects)]
use crate::error::LedgerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TokenKind {
    // Keywords
    Table,
    Column,
    Index,
    Type,

    // Symbols
    Assign,       // =
    Colon,        // :
    Comma,        // ,
    LeftBrace,    // {
    RightBrace,   // }
    LeftParen,    // (
    RightParen,   // )
    Semicolon,    // ;
    LeftBracket,  // [
    RightBracket, // ]
    LessThan,     // <
    GreaterThan,  // >
    Minus,        // -
    Dot,          // .

    // Valid Core Annotations
    AllowDataLoss,
    BreakGlassEmergencyBypass,

    // Zero-Allocation Dynamic Payloads
    Identifier,
    StringLiteral,
    NumericLiteral,

    // Error Handling Token (Preserves span for downstream diagnostics)
    UnknownAnnotation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: TokenKind,
    pub lexeme: &'a str,
    pub start_pos: usize,
    pub end_pos: usize,
}

pub struct Tokenizer<'a> {
    source: &'a str,
    cursor: usize,
}

impl<'a> Tokenizer<'a> {
    #[must_use]
    pub fn new(source: &'a str) -> Self {
        Self { source, cursor: 0 }
    }

    /// Advances the scanning offset and extracts the next sequential zero-allocation Token.
    #[allow(clippy::too_many_lines)]
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>, LedgerError> {
        self.skip_whitespace_and_comments()?;

        let remaining = match self.source.get(self.cursor..) {
            Some(text) if !text.is_empty() => text,
            _ => return Ok(None),
        };

        let start = self.cursor;
        let first_char = remaining.chars().next().ok_or_else(|| {
            LedgerError::Governance("Failed to read character stream slice boundary".into())
        })?;

        let char_len = first_char.len_utf8();

        macro_rules! yield_symbol {
            ($self:expr, $start:expr, $len:expr, $kind:expr, $lexeme:expr) => {{
                $self.cursor += $len;
                return Ok(Some(Token {
                    kind: $kind,
                    lexeme: $lexeme,
                    start_pos: $start,
                    end_pos: $self.cursor,
                }));
            }};
        }

        // 1. Structural Glyph Splicing with Hygienic yield_symbol! Macro
        match first_char {
            '=' => yield_symbol!(self, start, char_len, TokenKind::Assign, "="),
            ':' => yield_symbol!(self, start, char_len, TokenKind::Colon, ":"),
            ',' => yield_symbol!(self, start, char_len, TokenKind::Comma, ","),
            '{' => yield_symbol!(self, start, char_len, TokenKind::LeftBrace, "{"),
            '}' => yield_symbol!(self, start, char_len, TokenKind::RightBrace, "}"),
            '(' => yield_symbol!(self, start, char_len, TokenKind::LeftParen, "("),
            ')' => yield_symbol!(self, start, char_len, TokenKind::RightParen, ")"),
            ';' => yield_symbol!(self, start, char_len, TokenKind::Semicolon, ";"),
            '[' => yield_symbol!(self, start, char_len, TokenKind::LeftBracket, "["),
            ']' => yield_symbol!(self, start, char_len, TokenKind::RightBracket, "]"),
            '<' => yield_symbol!(self, start, char_len, TokenKind::LessThan, "<"),
            '>' => yield_symbol!(self, start, char_len, TokenKind::GreaterThan, ">"),
            '"' => return self.tokenize_string_literal(),
            '-' => {
                let is_negative_num = remaining
                    .get(char_len..)
                    .and_then(|t| t.chars().next())
                    .is_some_and(|c| c.is_ascii_digit() || c == '.');
                if !is_negative_num {
                    yield_symbol!(self, start, char_len, TokenKind::Minus, "-");
                }
            }
            '.' => {
                let is_float = remaining
                    .get(char_len..)
                    .and_then(|t| t.chars().next())
                    .is_some_and(|c| c.is_ascii_digit());
                if !is_float {
                    yield_symbol!(self, start, char_len, TokenKind::Dot, ".");
                }
            }
            _ => {}
        }

        // 2. Numeric Literal Scanning (Supports decimals and negative numbers with suffix iteration optimization)
        let is_negative_num = first_char == '-'
            && remaining
                .get(char_len..)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| c.is_ascii_digit() || c == '.');

        let is_starting_dot_float = first_char == '.'
            && remaining
                .get(char_len..)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| c.is_ascii_digit());

        if first_char.is_ascii_digit() || is_negative_num || is_starting_dot_float {
            let mut end = start + char_len;
            let mut has_decimal = first_char == '.';
            let remaining_suffix = self.source.get(end..).unwrap_or("");

            for (idx, c) in remaining_suffix.char_indices() {
                if c.is_ascii_digit() {
                    end += c.len_utf8();
                } else if c == '.' && !has_decimal {
                    // Only accept '.' as part of float if followed by a digit
                    let after_dot =
                        remaining_suffix.get(idx + c.len_utf8()..).and_then(|t| t.chars().next());
                    if after_dot.is_some_and(|next_c| next_c.is_ascii_digit()) {
                        has_decimal = true;
                        end += c.len_utf8();
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }

            let lexeme = self.source.get(start..end).ok_or_else(|| {
                LedgerError::Governance("Numeric slice boundary alignment failure".into())
            })?;
            self.cursor = end;
            return Ok(Some(Token {
                kind: TokenKind::NumericLiteral,
                lexeme,
                start_pos: start,
                end_pos: self.cursor,
            }));
        }

        // 3. Identifiers, Keywords, and Macro Munch Handling (Optimized suffix iteration)
        if first_char == '@' || first_char.is_alphabetic() || first_char == '_' {
            let mut end = start + char_len;
            let remaining_suffix = self.source.get(end..).unwrap_or("");

            for (_, c) in remaining_suffix.char_indices() {
                if c.is_alphanumeric() || c == '_' {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }

            let lexeme = self.source.get(start..end).ok_or_else(|| {
                LedgerError::Governance("Lexical sub-slice alignment translation error".into())
            })?;

            self.cursor = end;

            let kind = if lexeme.eq_ignore_ascii_case("table") {
                TokenKind::Table
            } else if lexeme.eq_ignore_ascii_case("column") {
                TokenKind::Column
            } else if lexeme.eq_ignore_ascii_case("index") {
                TokenKind::Index
            } else if lexeme.eq_ignore_ascii_case("type") {
                TokenKind::Type
            } else if lexeme.eq_ignore_ascii_case("@allow_data_loss") {
                TokenKind::AllowDataLoss
            } else if lexeme.eq_ignore_ascii_case("@break_glass_emergency_bypass") {
                TokenKind::BreakGlassEmergencyBypass
            } else if lexeme.starts_with('@') {
                TokenKind::UnknownAnnotation
            } else {
                TokenKind::Identifier
            };

            return Ok(Some(Token { kind, lexeme, start_pos: start, end_pos: self.cursor }));
        }

        Err(LedgerError::Governance(format!(
            "Lexical identification error at memory offset: {start}"
        )))
    }

    /// Hardened string scanner supporting escaped quote marks (\") and consistent spatial spans.
    ///
    /// # Design Note (Zero-Copy)
    /// Escaped quote marks inside string literals (e.g., `\"`) are captured literally inside the
    /// zero-copy `lexeme` slice. The underlying allocation is never modified, meaning downstream
    /// parsers or AST code are responsible for unescaping the string slice.
    fn tokenize_string_literal(&mut self) -> Result<Option<Token<'a>>, LedgerError> {
        let start = self.cursor;
        self.cursor += 1; // Step past opening double quote

        let mut escaped = false;
        let mut closed = false;
        let mut end_pos = self.cursor;

        let remaining_suffix = self.source.get(end_pos..).unwrap_or("");
        for (_, c) in remaining_suffix.char_indices() {
            end_pos += c.len_utf8(); // Advance unconditionally
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                closed = true;
                break;
            }
        }

        if !closed {
            return Err(LedgerError::Governance(format!(
                "Unclosed string literal starting at position: {start}"
            )));
        }

        self.cursor = end_pos;
        let lexeme = self.source.get(start..end_pos).ok_or_else(|| {
            LedgerError::Governance("String sub-slice memory tracking violation".into())
        })?;

        Ok(Some(Token { kind: TokenKind::StringLiteral, lexeme, start_pos: start, end_pos }))
    }

    /// Skipping utility supporting multiple comment styles: `//`, `--`, and `/* block comments */`.
    fn skip_whitespace_and_comments(&mut self) -> Result<(), LedgerError> {
        while let Some(remaining) = self.source.get(self.cursor..) {
            let trimmed = remaining.trim_start();
            let whitespace_len = remaining.len() - trimmed.len();
            if whitespace_len > 0 {
                self.cursor += whitespace_len;
                continue;
            }

            if trimmed.starts_with("//") || trimmed.starts_with("--") {
                if let Some(line_end) = trimmed.find('\n') {
                    self.cursor += line_end + 1;
                } else {
                    self.cursor = self.source.len();
                }
            } else if let Some(stripped) = trimmed.strip_prefix("/*") {
                if let Some(block_end) = stripped.find("*/") {
                    self.cursor += 2 + block_end + 2;
                } else {
                    return Err(LedgerError::Governance(format!(
                        "Unclosed block comment starting at position: {}",
                        self.cursor
                    )));
                }
            } else {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic
)]
mod tests {
    use super::*;

    #[test]
    fn test_all_symbols_and_keywords() {
        let source =
            "=: ,{}() ; [] <> table column index type @allow_data_loss @break_glass_emergency_bypass";
        let mut tokenizer = Tokenizer::new(source);

        let expected_kinds = vec![
            TokenKind::Assign,
            TokenKind::Colon,
            TokenKind::Comma,
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            TokenKind::LeftParen,
            TokenKind::RightParen,
            TokenKind::Semicolon,
            TokenKind::LeftBracket,
            TokenKind::RightBracket,
            TokenKind::LessThan,
            TokenKind::GreaterThan,
            TokenKind::Table,
            TokenKind::Column,
            TokenKind::Index,
            TokenKind::Type,
            TokenKind::AllowDataLoss,
            TokenKind::BreakGlassEmergencyBypass,
        ];

        for expected in expected_kinds {
            let token = tokenizer.next_token().unwrap().unwrap();
            assert_eq!(token.kind, expected);
        }

        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_maximal_munch_annotation_collision() {
        let mut tokenizer = Tokenizer::new("@allow_data_loss_mitigation");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::UnknownAnnotation);
        assert_eq!(token.lexeme, "@allow_data_loss_mitigation");
    }

    #[test]
    fn test_escaped_string_literals() {
        let mut tokenizer = Tokenizer::new("\"workspace \\\"admin\\\" default\"");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::StringLiteral);
        assert_eq!(token.lexeme, "\"workspace \\\"admin\\\" default\"");
        assert_eq!(token.end_pos - token.start_pos, token.lexeme.len());
    }

    #[test]
    fn test_numeric_metrics() {
        let mut tokenizer = Tokenizer::new("varchar(255)");
        let t1 = tokenizer.next_token().unwrap().unwrap();
        let t2 = tokenizer.next_token().unwrap().unwrap();
        let t3 = tokenizer.next_token().unwrap().unwrap();
        let t4 = tokenizer.next_token().unwrap().unwrap();

        assert_eq!(t1.kind, TokenKind::Identifier);
        assert_eq!(t1.lexeme, "varchar");
        assert_eq!(t2.kind, TokenKind::LeftParen);
        assert_eq!(t3.kind, TokenKind::NumericLiteral);
        assert_eq!(t3.lexeme, "255");
        assert_eq!(t4.kind, TokenKind::RightParen);
    }

    #[test]
    fn test_comments_and_whitespace() {
        let source = "  // first comment\n  table  // second comment\n  _user_id";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::Table);
        assert_eq!(t1.lexeme, "table");

        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::Identifier);
        assert_eq!(t2.lexeme, "_user_id");

        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_comment_at_eof_no_newline() {
        let source = "table // end comment";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::Table);

        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_unclosed_string_literal_error() {
        let mut tokenizer = Tokenizer::new("\"unclosed string");
        let res = tokenizer.next_token();
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(
            matches!(err, LedgerError::Governance(ref msg) if msg.contains("Unclosed string literal"))
        );
    }

    #[test]
    fn test_lexical_identification_error() {
        let mut tokenizer = Tokenizer::new("#invalid");
        let res = tokenizer.next_token();
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(
            matches!(err, LedgerError::Governance(ref msg) if msg.contains("Lexical identification error"))
        );
    }

    #[test]
    fn test_unknown_annotation_detection() {
        let mut tokenizer = Tokenizer::new("@unsupported_annotation");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::UnknownAnnotation);
        assert_eq!(token.lexeme, "@unsupported_annotation");
    }

    #[test]
    fn test_decimals_and_negatives() {
        let source = "-1.5 42 -0.99 3.0";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::NumericLiteral);
        assert_eq!(t1.lexeme, "-1.5");

        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::NumericLiteral);
        assert_eq!(t2.lexeme, "42");

        let t3 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t3.kind, TokenKind::NumericLiteral);
        assert_eq!(t3.lexeme, "-0.99");

        let t4 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t4.kind, TokenKind::NumericLiteral);
        assert_eq!(t4.lexeme, "3.0");

        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_multiple_comment_styles() {
        let source = "table -- sql style comment\ncolumn /* block style comment */ type";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::Table);

        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::Column);

        let t3 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t3.kind, TokenKind::Type);

        assert!(tokenizer.next_token().unwrap().is_none());
    }
}
