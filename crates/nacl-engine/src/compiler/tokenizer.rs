#![allow(clippy::arithmetic_side_effects)]
use crate::error::LedgerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TokenKind {
    // Keywords
    Table,
    Column,
    Index,
    Type,
    Update,
    Set,
    Where,
    Limit,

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
    Plus,    // +
    Star,    // *
    Slash,   // /
    Percent, // %

    // Valid Core Annotations
    AllowDataLoss,
    BreakGlassEmergencyBypass,

    // Zero-Allocation Dynamic Payloads
    Identifier,
    StringLiteral,
    NumericLiteral,

    // Error Handling Token (Preserves span for downstream diagnostics)
    // Fix #7: Callers should never silently propagate this; treat as a hard
    // parse error or emit a diagnostic immediately after receiving this token.
    UnknownAnnotation,
}

impl TokenKind {
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Column => "column",
            Self::Index => "index",
            Self::Type => "type",
            Self::Update => "update",
            Self::Set => "set",
            Self::Where => "where",
            Self::Limit => "limit",
            Self::Assign => "=",
            Self::Colon => ":",
            Self::Comma => ",",
            Self::LeftBrace => "{",
            Self::RightBrace => "}",
            Self::LeftParen => "(",
            Self::RightParen => ")",
            Self::Semicolon => ";",
            Self::LeftBracket => "[",
            Self::RightBracket => "]",
            Self::LessThan => "<",
            Self::GreaterThan => ">",
            Self::Minus => "-",
            Self::Dot => ".",
            Self::Plus => "+",
            Self::Star => "*",
            Self::Slash => "/",
            Self::Percent => "%",
            Self::AllowDataLoss => "@allow_data_loss",
            Self::BreakGlassEmergencyBypass => "@break_glass_emergency_bypass",
            Self::Identifier => "identifier",
            Self::StringLiteral => "string literal",
            Self::NumericLiteral => "numeric literal",
            Self::UnknownAnnotation => "unknown annotation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: TokenKind,
    pub lexeme: &'a str,
    pub start_pos: usize,
    pub end_pos: usize,
    // Fix #6: Track line and column for human-readable diagnostics.
    // Both are 1-based. `col` is a byte offset within the line, not a
    // Unicode grapheme cluster count, which is sufficient for error
    // messages pointing at ASCII-dominant DDL source.
    pub line: usize,
    pub col: usize,
}

pub struct Tokenizer<'a> {
    source: &'a str,
    cursor: usize,
    // Fix #6: Maintained incrementally so every token carries its origin.
    line: usize,
    col: usize,
}

impl<'a> Tokenizer<'a> {
    #[must_use]
    pub const fn new(source: &'a str) -> Self {
        Self { source, cursor: 0, line: 1, col: 1 }
    }

    // Fix #6: Advance line/col counters over a just-consumed slice.
    // Called after every cursor advancement so the counters stay in sync.
    fn advance_position(&mut self, consumed: &str) {
        for b in consumed.bytes() {
            if b == b'\n' {
                self.line += 1;
                self.col = 1;
            } else {
                self.col += 1;
            }
        }
    }

    /// Constructs a single-character symbol token at `start` and advances the cursor by `len`
    /// bytes.
    ///
    /// `start..start + len` must be a valid UTF-8 sub-slice boundary of `self.source`.
    /// All callers supply `len = first_char.len_utf8()` for an ASCII character (len == 1),
    /// so this invariant always holds in practice.
    fn symbol_token(&mut self, start: usize, len: usize, kind: TokenKind) -> Token<'a> {
        let line = self.line;
        let col = self.col;
        self.cursor += len;
        let lexeme = self.source.get(start..self.cursor).unwrap_or("");
        self.advance_position(lexeme);
        Token { kind, lexeme, start_pos: start, end_pos: self.cursor, line, col }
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
            LedgerError::Governance(
                // Fix #9: Use a static &str via .into() only where the message is truly static.
                // Dynamic positions are kept in the error for the cases that need them.
                "Failed to read character stream slice boundary".into(),
            )
        })?;

        let char_len = first_char.len_utf8();

        // Pre-compute numeric lookaheads to avoid duplication.
        let is_negative_num = first_char == '-'
            && remaining.get(char_len..).is_some_and(|t| {
                let mut chars = t.chars();
                match chars.next() {
                    Some(c) if c.is_ascii_digit() => true,
                    // Fix #3: For `-.5`, the next char is '.' and the char after that must be
                    // a digit. Previously this path was incidentally correct only because
                    // `is_starting_dot_float` would be false (first_char is '-', not '.'),
                    // but the inner numeric loop's dot-handling would then need `has_decimal`
                    // to be false and the byte after the dot to be a digit. That happened to
                    // work, but is now made explicit: we accept `-` followed by `.digit` here.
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
        // Supports decimals and negative numbers, including leading-dot floats (`.5`)
        // and negative leading-dot floats (`-.5`).
        //
        // Scientific notation (e.g. `1e5`, `2.3E-4`) is explicitly NOT supported. Exponent
        // suffixes are not part of the .infra DDL numeric grammar. If encountered, the integer
        // or decimal part tokenizes as NumericLiteral and the exponent suffix tokenizes as a
        // separate Identifier, which will produce a parser-level syntax error rather than a
        // silent misparse.
        //
        // Performance: iterate bytes directly. All numeric characters (digits, '.', '-') are
        // single-byte ASCII, so byte indexing is safe and avoids UTF-8 decoding overhead.
        //
        // Fix #8: Loop termination is now explicit in comments. The while loop exits when:
        //   (a) all remaining bytes are exhausted (i >= remaining_bytes.len()), or
        //   (b) a non-digit, non-dot byte is encountered (the final `else { break }`), or
        //   (c) a '.' is found but is not followed by a digit (trailing dot: emit what we
        //       have so far, leave the dot for the next token).
        if first_char.is_ascii_digit() || is_negative_num || is_starting_dot_float {
            let mut end = start + char_len;
            let mut has_decimal = first_char == '.';

            // For `-.5`: the '-' is first_char; the '.' will be encountered as the first byte
            // of remaining_bytes and handled by the dot branch below.
            let remaining_bytes = self.source.get(end..).unwrap_or("").as_bytes();
            let mut i = 0;

            while let Some(&b) = remaining_bytes.get(i) {
                if b.is_ascii_digit() {
                    end += 1;
                    i += 1;
                } else if b == b'.' && !has_decimal {
                    // Only consume the '.' if it is followed by a digit, so that a trailing
                    // dot (e.g. `5.`) is left in the stream as a separate Dot token rather
                    // than being silently swallowed into the numeric literal.
                    if remaining_bytes.get(i + 1).is_some_and(|&nb| nb.is_ascii_digit()) {
                        has_decimal = true;
                        end += 1; // consume the dot
                        i += 1; // i now points at the confirmed digit; next iteration consumes it
                    } else {
                        // Trailing dot: stop here, emit the integer portion.
                        break;
                    }
                } else {
                    break;
                }
            }

            let lexeme = self.source.get(start..end).ok_or_else(|| {
                LedgerError::Governance("Numeric slice boundary alignment failure".into())
            })?;
            let line = self.line;
            let col = self.col;
            self.cursor = end;
            self.advance_position(lexeme);
            return Ok(Some(Token {
                kind: TokenKind::NumericLiteral,
                lexeme,
                start_pos: start,
                end_pos: self.cursor,
                line,
                col,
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

            let line = self.line;
            let col = self.col;
            self.cursor = end;
            self.advance_position(lexeme);

            let kind = if lexeme.eq_ignore_ascii_case("table") {
                TokenKind::Table
            } else if lexeme.eq_ignore_ascii_case("column") {
                TokenKind::Column
            } else if lexeme.eq_ignore_ascii_case("index") {
                TokenKind::Index
            } else if lexeme.eq_ignore_ascii_case("type") {
                TokenKind::Type
            } else if lexeme.eq_ignore_ascii_case("update") {
                TokenKind::Update
            } else if lexeme.eq_ignore_ascii_case("set") {
                TokenKind::Set
            } else if lexeme.eq_ignore_ascii_case("where") {
                TokenKind::Where
            } else if lexeme.eq_ignore_ascii_case("limit") {
                TokenKind::Limit
            } else if lexeme.eq_ignore_ascii_case("@allow_data_loss") {
                TokenKind::AllowDataLoss
            } else if lexeme.eq_ignore_ascii_case("@break_glass_emergency_bypass") {
                TokenKind::BreakGlassEmergencyBypass
            } else if lexeme.starts_with('@') {
                TokenKind::UnknownAnnotation
            } else {
                TokenKind::Identifier
            };


            return Ok(Some(Token {
                kind,
                lexeme,
                start_pos: start,
                end_pos: self.cursor,
                line,
                col,
            }));
        }

        let err = LedgerError::Governance(format!(
            "Lexical identification error at {line}:{col} (byte offset {start}): unexpected character {first_char:?}",
            line = self.line,
            col = self.col,
        ));
        self.cursor += char_len;
        self.col += char_len;
        Err(err)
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
    ///
    /// # Panics
    /// Does not panic. Returns `Err` for unclosed literals.
    fn tokenize_string_literal(&mut self, quote: char) -> Result<Option<Token<'a>>, LedgerError> {
        // Fix #4: Reject non-ASCII quote characters before casting to u8, since
        // `char as u8` silently truncates any char whose codepoint exceeds 0xFF.
        // In practice the grammar only produces '"' or '\'' as quote, both ASCII,
        // but this guard makes the invariant explicit and safe.
        if !quote.is_ascii() {
            return Err(LedgerError::Governance(format!(
                "Non-ASCII string delimiter {quote:?} at {line}:{col} is not supported",
                line = self.line,
                col = self.col,
            )));
        }

        let start = self.cursor;
        let line = self.line;
        let col = self.col;
        self.cursor += quote.len_utf8(); // Step past opening quote safely

        // Safe: quote is ASCII (verified above), so the cast is lossless.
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
                "Unclosed string literal starting at {line}:{col} (byte offset {start})",
            )));
        }

        let lexeme = self.source.get(start..end_pos).ok_or_else(|| {
            LedgerError::Governance("String sub-slice memory tracking violation".into())
        })?;
        self.advance_position(lexeme);
        self.cursor = end_pos;

        Ok(Some(Token {
            kind: TokenKind::StringLiteral,
            lexeme,
            start_pos: start,
            end_pos,
            line,
            col,
        }))
    }

    /// Skipping utility supporting multiple comment styles: `//`, `--`, and `/* block comments */`.
    ///
    /// Uses `str::trim_start()` which handles Unicode whitespace including U+00A0 (non-breaking
    /// space). Do NOT replace with `trim_ascii_start()`; see the note in `next_token`.
    ///
    /// Fix #2: Nested block comments (`/* outer /* inner */ ... */`) are NOT supported.
    /// The scanner closes on the first `*/` it encounters, which matches the behaviour of
    /// SQL dialects (`PostgreSQL`, `MySQL`) and C. Callers should not nest block comments.
    fn skip_whitespace_and_comments(&mut self) -> Result<(), LedgerError> {
        while let Some(remaining) = self.source.get(self.cursor..) {
            let trimmed = remaining.trim_start();
            let whitespace_len = remaining.len() - trimmed.len();
            if whitespace_len > 0 {
                // Fix #6: advance line/col over consumed whitespace.
                let ws = &remaining[..whitespace_len];
                self.advance_position(ws);
                self.cursor += whitespace_len;
                continue;
            }

            if trimmed.starts_with("//") || trimmed.starts_with("--") || trimmed.starts_with('#') {
                if let Some(line_end) = trimmed.find('\n') {
                    // Fix #1: `trimmed` is a sub-slice of `self.source` starting at
                    // `self.cursor` (after whitespace was already consumed above and
                    // cursor advanced). Advance by `line_end + 1` bytes, which is the
                    // offset *within trimmed* to the char after '\n'. Since
                    // whitespace_len == 0 here (we only reach this branch after the
                    // whitespace block above found nothing to trim), cursor already
                    // points at the first char of `trimmed`, so the arithmetic is exact.
                    let consumed = &trimmed[..=line_end];
                    self.advance_position(consumed);
                    self.cursor += line_end + 1;
                } else {
                    // Comment runs to EOF; consume the rest.
                    let consumed = trimmed;
                    self.advance_position(consumed);
                    self.cursor = self.source.len();
                }
            } else if let Some(stripped) = trimmed.strip_prefix("/*") {
                // Fix #1: `stripped` starts 2 bytes into `trimmed` (past "/*"). When we
                // find "*/" at offset `block_end` within `stripped`, the total bytes
                // consumed from `self.cursor` are: 2 ("/*") + block_end + 2 ("*/").
                // Previously this was correct when cursor == trimmed start, but was
                // fragile because it relied on whitespace_len being 0 at this point.
                // The comment and structure now make this contract explicit.
                //
                // Fix #2: Nested "/*" inside the comment body are intentionally ignored;
                // the scanner closes on the first "*/", matching SQL/C semantics.
                if let Some(block_end) = stripped.find("*/") {
                    let total = 2 + block_end + 2;
                    let consumed = &trimmed[..total];
                    self.advance_position(consumed);
                    self.cursor += total;
                } else {
                    return Err(LedgerError::Governance(format!(
                        "Unclosed block comment starting at {line}:{col} (byte offset {cursor})",
                        line = self.line,
                        col = self.col,
                        cursor = self.cursor,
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
        let mut tokenizer = Tokenizer::new("!invalid");
        let res = tokenizer.next_token();
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(matches!(err, LedgerError::Governance(ref msg)
                if msg.contains("Lexical identification error") && msg.contains('!')));

        // Assert that the cursor was advanced past '!' and we can read the next token
        let token = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(token.kind, TokenKind::Identifier);
        assert_eq!(token.lexeme, "invalid");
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

    // --- New tests for fixes ---

    // Fix #3: leading-dot float and negative leading-dot float
    #[test]
    fn test_leading_dot_float() {
        let mut tokenizer = Tokenizer::new(".5");
        let t = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t.kind, TokenKind::NumericLiteral);
        assert_eq!(t.lexeme, ".5");
        assert!(tokenizer.next_token().unwrap().is_none());
    }

    #[test]
    fn test_negative_leading_dot_float() {
        let mut tokenizer = Tokenizer::new("-.5");
        let t = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t.kind, TokenKind::NumericLiteral);
        assert_eq!(t.lexeme, "-.5");
        assert!(tokenizer.next_token().unwrap().is_none());
    }

    // Fix #8: trailing dot must not be consumed into the numeric literal
    #[test]
    fn test_trailing_dot_splits_into_two_tokens() {
        let mut tokenizer = Tokenizer::new("5.");
        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::NumericLiteral);
        assert_eq!(t1.lexeme, "5");
        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::Dot);
        assert!(tokenizer.next_token().unwrap().is_none());
    }

    // Fix #6: line and column numbers are correctly tracked
    #[test]
    fn test_line_and_column_tracking() {
        let source = "table\ncolumn";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::Table);
        assert_eq!(t1.line, 1);
        assert_eq!(t1.col, 1);

        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::Column);
        assert_eq!(t2.line, 2);
        assert_eq!(t2.col, 1);
    }

    #[test]
    fn test_line_and_column_mid_line() {
        let source = "table column";
        let mut tokenizer = Tokenizer::new(source);

        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.line, 1);
        assert_eq!(t1.col, 1);

        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.line, 1);
        assert_eq!(t2.col, 7); // "table " is 6 bytes, so column starts at 7
    }

    // Fix #1: block comment cursor math
    #[test]
    fn test_block_comment_cursor_accuracy() {
        let source = "/* comment */ table";
        let mut tokenizer = Tokenizer::new(source);
        let t = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t.kind, TokenKind::Table);
        assert_eq!(t.lexeme, "table");
    }

    #[test]
    fn test_block_comment_inline() {
        let source = "column /* skip this */ type";
        let mut tokenizer = Tokenizer::new(source);
        let t1 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t1.kind, TokenKind::Column);
        let t2 = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t2.kind, TokenKind::Type);
        assert!(tokenizer.next_token().unwrap().is_none());
    }

    // Fix #2: nested block comments close on first */
    #[test]
    fn test_nested_block_comment_closes_on_first_end() {
        // "/* outer /* inner */ still-here */" — closes at first */
        // so "still-here" becomes tokens, then "*/" is a Star + GreaterThan...
        // actually "/" is Slash. Let's just check the first token after is an identifier.
        let source = "/* outer /* inner */ still_here";
        let mut tokenizer = Tokenizer::new(source);
        let t = tokenizer.next_token().unwrap().unwrap();
        assert_eq!(t.kind, TokenKind::Identifier);
        assert_eq!(t.lexeme, "still_here");
    }

    // Fix #2: unclosed block comment error includes position
    #[test]
    fn test_unclosed_block_comment_error() {
        let mut tokenizer = Tokenizer::new("/* unclosed");
        let res = tokenizer.next_token();
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(
            matches!(err, LedgerError::Governance(ref msg) if msg.contains("Unclosed block comment"))
        );
    }
}
