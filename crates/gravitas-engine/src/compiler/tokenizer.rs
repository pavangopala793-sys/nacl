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

    // Arithmetic Operators
    Plus,     // +
    Star,     // *
    Slash,    // /
    Percent,  // %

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

    /// Constructs a single-character symbol token at `start` and advances the cursor by `len`
    /// bytes. Replaces the `yield_symbol!` macro to eliminate hidden early-return control flow
    /// and make call sites transparent to readers.
    ///
    /// # Safety
    /// `start..start + len` must be a valid UTF-8 sub-slice boundary of `self.source`.
    /// All callers supply `len = first_char.len_utf8()` for an ASCII character (len == 1),
    /// so this invariant always holds.
    fn symbol_token(&mut self, start: usize, len: usize, kind: TokenKind) -> Token<'a> {
        self.cursor += len;
        Token {
            kind,
            lexeme: self.source.get(start..self.cursor).unwrap_or(""),
            start_pos: start,
            end_pos: self.cursor,
        }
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

        // Pre-compute numeric lookaheads to avoid duplication
        let is_negative_num = first_char == '-'
            && remaining.get(char_len..).is_some_and(|t| {
                let mut chars = t.chars();
                match chars.next() {
                    Some(c) if c.is_ascii_digit() => true,
                    Some('.') => chars.next().is_some_and(|c| c.is_ascii_digit()),
                    _ => false,
                }
            });

        let is_starting_dot_float = first_char == '.'
            && remaining
                .get(char_len..)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| c.is_ascii_digit());

        // 1. Structural Glyph Dispatch
        // Note: trim_start() (used in skip_whitespace_and_comments) handles Unicode whitespace
        // including non-breaking spaces (U+00A0). Do NOT replace it with trim_ascii_start(),
        // which would regress on DDL copy-pasted from rich-text editors.
        match first_char {
            '=' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Assign))),
            ':' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Colon))),
            ',' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Comma))),
            '{' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::LeftBrace))),
            '}' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::RightBrace))),
            '(' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::LeftParen))),
            ')' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::RightParen))),
            ';' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Semicolon))),
            '[' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::LeftBracket))),
            ']' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::RightBracket))),
            '<' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::LessThan))),
            '>' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::GreaterThan))),
            '+' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Plus))),
            '*' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Star))),
            '/' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Slash))),
            '%' => return Ok(Some(self.symbol_token(start, char_len, TokenKind::Percent))),
            // Single-quote string literals follow standard SQL semantics: single quotes delimit
            // string values and double quotes delimit identifiers. Both are routed through the
            // same scanner; the opening delimiter is forwarded so the scanner knows which quote
            // to close on.
            '"' | '\'' => return self.tokenize_string_literal(first_char),
            '-' if !is_negative_num => {
                return Ok(Some(self.symbol_token(start, char_len, TokenKind::Minus)));
            }
            '.' if !is_starting_dot_float => {
                return Ok(Some(self.symbol_token(start, char_len, TokenKind::Dot)));
            }
            _ => {}
        }

        // 2. Numeric Literal Scanning
        // Supports decimals and negative numbers.
        //
        // Scientific notation (e.g. `1e5`, `2.3E-4`) is explicitly NOT supported. Exponent
        // suffixes are not part of the .infra DDL numeric grammar. If encountered, the integer
        // or decimal part tokenizes as NumericLiteral and the exponent suffix tokenizes as a
        // separate Identifier, which will produce a parser-level syntax error rather than a
        // silent misparse.
        //
        // Performance: iterate bytes directly. All numeric characters (digits, '.', '-') are
        // single-byte ASCII, so byte indexing is safe and avoids UTF-8 decoding overhead.
        if first_char.is_ascii_digit() || is_negative_num || is_starting_dot_float {
            let mut end = start + char_len;
            let mut has_decimal = first_char == '.';
            let remaining_bytes = self.source.get(end..).unwrap_or("").as_bytes();
            let mut i = 0;

            while i < remaining_bytes.len() {
                let b = remaining_bytes[i];
                if b.is_ascii_digit() {
                    end += 1;
                    i += 1;
                } else if b == b'.' && !has_decimal {
                    // Only accept '.' as part of a float if followed by a digit.
                    if remaining_bytes.get(i + 1).is_some_and(|&nb| nb.is_ascii_digit()) {
                        has_decimal = true;
                        end += 1;
                        
                        // Advance past the dot; the confirmed digit is now at `i` and will be
                        // consumed by the next loop iteration via the is_ascii_digit() branch.
                        i += 1;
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

        // 3. Identifiers, Keywords, and Annotation Handling
        //
        // Performance: iterate bytes directly. Alphanumeric ASCII and '_' / '@' are all
        // single-byte, so byte-level suffix scanning avoids UTF-8 decoding overhead while
        // remaining safe for multi-byte content (which cannot start an identifier and will
        // halt the loop at the first non-ASCII byte).
        if first_char == '@' || first_char.is_ascii_alphabetic() || first_char == '_' {
            let mut end = start + char_len;
            let remaining_bytes = self.source.get(end..).unwrap_or("").as_bytes();

            for &b in remaining_bytes {
                if b.is_ascii_alphanumeric() || b == b'_' {
                    end += 1;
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
            "Lexical identification error at memory offset {start}: unexpected character {:?}",
            first_char
        )))
    }

    /// Hardened string scanner supporting both double-quoted (`"`) and single-quoted (`'`)
    /// string literals, with escaped quote marks (`\"` / `\'`) and consistent spatial spans.
    ///
    /// `quote` must be either `'"'` or `'\''` and must match the character already consumed
    /// as the opening delimiter by the caller.
    ///
    /// # Design Note (Zero-Copy)
    /// Escaped quote marks inside string literals (e.g., `\"`) are captured literally inside the
    /// zero-copy `lexeme` slice. The underlying allocation is never modified, meaning downstream
    /// parsers or AST code are responsible for unescaping the string slice.
    ///
    /// # Performance
    /// Iterates bytes directly to avoid UTF-8 decoding overhead. Both delimiter characters and 
    /// `\\` are single-byte ASCII, making byte-level scanning safe and highly performant.
    fn tokenize_string_literal(
        &mut self,
        quote: char,
    ) -> Result<Option<Token<'a>>, LedgerError> {
        let start = self.cursor;
        self.cursor += quote.len_utf8(); // Step past opening quote safely

        let quote_byte = quote as u8;
        let mut escaped = false;
        let mut closed = false;
        let mut end_pos = self.cursor;

        for &b in self.source.get(end_pos..).unwrap_or("").as_bytes() {
            end_pos += 1;
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == quote_byte {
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
    ///
    /// Uses `str::trim_start()` which handles Unicode whitespace including U+00A0 (non-breaking
    /// space). Do NOT replace with `trim_ascii_start()`; see the note in `next_token`.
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
    fn test_arithmetic_operators() {
        let source = "+ * / %";
        let mut tokenizer = Tokenizer::new(source);

        let expected = vec![
            (TokenKind::Plus, "+"),
            (TokenKind::Star, "*"),
            (TokenKind::Slash, "/"),
            (TokenKind::Percent, "%"),
        ];

        for (kind, lexeme) in expected {
            let token = tokenizer.next_token().unwrap().unwrap();
            assert_eq!(token.kind, kind);
            assert_eq!(token.lexeme, lexeme);
        }

        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_arithmetic_in_default_expression() {
        let source = "( price * 10 )";
        let mut tokenizer = Tokenizer::new(source);

        let expected_kinds = vec![
            TokenKind::LeftParen,
            TokenKind::Identifier,
            TokenKind::Star,
            TokenKind::NumericLiteral,
            TokenKind::RightParen,
        ];

        for kind in expected_kinds {
            let token = tokenizer.next_token().unwrap().unwrap();
            assert_eq!(token.kind, kind);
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
    fn test_double_quoted_string_literal() {
        let mut tokenizer = Tokenizer::new("\"workspace \\\"admin\\\" default\"");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::StringLiteral);
        assert_eq!(token.lexeme, "\"workspace \\\"admin\\\" default\"");
        assert_eq!(token.end_pos - token.start_pos, token.lexeme.len());
    }

    #[test]
    fn test_single_quoted_string_literal() {
        let mut tokenizer = Tokenizer::new("'hello world'");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::StringLiteral);
        assert_eq!(token.lexeme, "'hello world'");
        assert_eq!(token.end_pos - token.start_pos, token.lexeme.len());
    }

    #[test]
    fn test_single_quoted_escaped_string_literal() {
        let mut tokenizer = Tokenizer::new("'it\\'s fine'");
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::StringLiteral);
        assert_eq!(token.lexeme, "'it\\'s fine'");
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
    fn test_scientific_notation_splits_to_two_tokens() {
        let mut tokenizer = Tokenizer::new("1e5");
        let t1 = tokenizer.next_token().unwrap().unwrap();
        let t2 = tokenizer.next_token().unwrap().unwrap();

        assert_eq!(t1.kind, TokenKind::NumericLiteral);
        assert_eq!(t1.lexeme, "1");
        assert_eq!(t2.kind, TokenKind::Identifier);
        assert_eq!(t2.lexeme, "e5");

        assert!(tokenizer.next_token().unwrap().is_none());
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
    fn test_lexical_identification_error_includes_character() {
        let mut tokenizer = Tokenizer::new("#invalid");
        let res = tokenizer.next_token();
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(
            matches!(err, LedgerError::Governance(ref msg)
                if msg.contains("Lexical identification error") && msg.contains('#'))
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
        let source = "-1.5 42 -0.99 3.0 3.14159 -2.718";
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

        let t5 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t5.kind, TokenKind::NumericLiteral);
        assert_eq!(t5.lexeme, "3.14159");

        let t6 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t6.kind, TokenKind::NumericLiteral);
        assert_eq!(t6.lexeme, "-2.718");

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