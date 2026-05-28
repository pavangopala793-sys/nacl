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
    Assign,     // =
    Colon,      // :
    Comma,      // ,
    LeftBrace,  // {
    RightBrace, // }
    LeftParen,  // (
    RightParen, // )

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
        self.skip_whitespace_and_comments();

        let remaining = match self.source.get(self.cursor..) {
            Some(text) if !text.is_empty() => text,
            _ => return Ok(None),
        };

        let start = self.cursor;
        let first_char = remaining.chars().next().ok_or_else(|| {
            LedgerError::Governance("Failed to read character stream slice boundary".into())
        })?;

        let char_len = first_char.len_utf8();

        // 1. Structural Glyph Splicing
        match first_char {
            '=' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::Assign,
                    lexeme: "=",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            ':' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::Colon,
                    lexeme: ":",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            ',' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::Comma,
                    lexeme: ",",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            '{' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::LeftBrace,
                    lexeme: "{",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            '}' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::RightBrace,
                    lexeme: "}",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            '(' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::LeftParen,
                    lexeme: "(",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            ')' => {
                self.cursor += char_len;
                return Ok(Some(Token {
                    kind: TokenKind::RightParen,
                    lexeme: ")",
                    start_pos: start,
                    end_pos: self.cursor,
                }));
            }
            '"' => {
                return self.tokenize_string_literal();
            }
            _ => {}
        }

        // 2. Numeric Literal Scanning (Unblocks precision parameters like varchar(255))
        if first_char.is_ascii_digit() {
            let mut end = start + char_len;
            while let Some(c) = self.source.get(end..).and_then(|t| t.chars().next()) {
                if c.is_ascii_digit() {
                    end += c.len_utf8();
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

        // 3. Identifiers, Keywords, and Macro Munch Handling
        if first_char == '@' || first_char.is_alphabetic() || first_char == '_' {
            let mut end = start + char_len;

            while let Some(c) = self.source.get(end..).and_then(|t| t.chars().next()) {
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

            let kind = match lexeme {
                "table" => TokenKind::Table,
                "column" => TokenKind::Column,
                "index" => TokenKind::Index,
                "type" => TokenKind::Type,
                "@allow_data_loss" => TokenKind::AllowDataLoss,
                "@break_glass_emergency_bypass" => TokenKind::BreakGlassEmergencyBypass,
                _ if lexeme.starts_with('@') => TokenKind::UnknownAnnotation,
                _ => TokenKind::Identifier,
            };

            return Ok(Some(Token { kind, lexeme, start_pos: start, end_pos: self.cursor }));
        }

        Err(LedgerError::Governance(format!(
            "Lexical identification error at memory offset: {start}"
        )))
    }

    /// Hardened string scanner supporting escaped quote marks (\") and consistent spatial spans.
    fn tokenize_string_literal(&mut self) -> Result<Option<Token<'a>>, LedgerError> {
        let start = self.cursor;
        self.cursor += 1; // Step past opening double quote

        let mut escaped = false;
        let mut closed = false;
        let mut end_pos = self.cursor;

        while let Some(c) = self.source.get(end_pos..).and_then(|t| t.chars().next()) {
            if escaped {
                escaped = false;
                end_pos += c.len_utf8();
            } else if c == '\\' {
                escaped = true;
                end_pos += c.len_utf8();
            } else if c == '"' {
                closed = true;
                end_pos += c.len_utf8(); // Capture trailing quote inside token range
                break;
            } else {
                end_pos += c.len_utf8();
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

    fn skip_whitespace_and_comments(&mut self) {
        while let Some(remaining) = self.source.get(self.cursor..) {
            if remaining.starts_with("//") {
                if let Some(line_end) = remaining.find('\n') {
                    self.cursor += line_end + 1;
                } else {
                    self.cursor = self.source.len();
                }
            } else if let Some(c) = remaining.chars().next() {
                if c.is_whitespace() {
                    self.cursor += c.len_utf8();
                } else {
                    break;
                }
            } else {
                break;
            }
        }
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
            "=: ,{}() table column index type @allow_data_loss @break_glass_emergency_bypass";
        let mut tokenizer = Tokenizer::new(source);

        let expected_kinds = vec![
            TokenKind::Assign,
            TokenKind::Colon,
            TokenKind::Comma,
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            TokenKind::LeftParen,
            TokenKind::RightParen,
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
}
