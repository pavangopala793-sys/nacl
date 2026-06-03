#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::arithmetic_side_effects)]
#![allow(clippy::must_use_candidate)]
#![allow(dead_code)]

use crate::compiler::tokenizer::{Token, TokenKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AstNode<'a> {
    Literal { value: &'a str, span: Span },
    Identifier { name: &'a str, span: Span },
    BinaryOp { left: NodeId, operator: u8, right: NodeId, span: Span },
    Table { name: NodeId, body: Option<NodeId>, next: Option<NodeId>, span: Span },
    Column { name: NodeId, data_type: NodeId, next: Option<NodeId>, span: Span },
}

const _: () = assert!(
    std::mem::size_of::<AstNode>() <= 32,
    "AstNode exceeded 32 bytes. CPU cache locality compromised."
);

#[derive(Debug, Default)]
pub struct AstArena<'a> {
    nodes: Vec<AstNode<'a>>,
}

impl<'a> AstArena<'a> {
    pub fn new(capacity: usize) -> Self {
        Self { nodes: Vec::with_capacity(capacity) }
    }

    pub fn push(&mut self, node: AstNode<'a>) -> Result<NodeId, ParseError> {
        let id = u32::try_from(self.nodes.len()).map_err(|_| ParseError::ArenaExhausted)?;
        self.nodes.push(node);
        Ok(NodeId(id))
    }

    pub fn get(&self, id: NodeId) -> Option<&AstNode<'a>> {
        self.nodes.get(id.0 as usize)
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut AstNode<'a>> {
        self.nodes.get_mut(id.0 as usize)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    UnexpectedEOF,
    UnexpectedToken { expected: TokenKind, found: TokenKind, span: Span },
    InvalidSyntax { message: String, span: Span },
    RecursionLimitExceeded(Span),
    TooManyErrors,
    ArenaExhausted,
    LexicalError(String),
}

#[derive(Debug)]
pub struct ParseResult<'a> {
    pub arena: AstArena<'a>,
    pub root_nodes: Vec<NodeId>,
    pub errors: Vec<ParseError>,
}

const MAX_PARSE_DEPTH: u16 = 128;
const MAX_ERRORS: usize = 100;

pub struct Parser<'a> {
    tokenizer: crate::compiler::tokenizer::Tokenizer<'a>,
    peeked: Option<Token<'a>>,
    pub arena: AstArena<'a>,
    pub errors: Vec<ParseError>,
}

impl<'a> Parser<'a> {
    pub fn new(mut tokenizer: crate::compiler::tokenizer::Tokenizer<'a>, estimated_tokens: usize) -> Result<Self, crate::error::LedgerError> {
        let peeked = tokenizer.next_token()?;
        Ok(Self {
            tokenizer,
            peeked,
            arena: AstArena::new(estimated_tokens / 2),
            errors: Vec::new(),
        })
    }

    pub fn peek(&self) -> Option<&Token<'a>> {
        self.peeked.as_ref()
    }

    fn advance(&mut self) -> Result<Token<'a>, ParseError> {
        let current = self.peeked.take().ok_or(ParseError::UnexpectedEOF)?;
        self.peeked = self.tokenizer.next_token().map_err(|e| ParseError::LexicalError(e.to_string()))?;
        Ok(current)
    }

    fn expect(&mut self, expected: TokenKind) -> Result<Token<'a>, ParseError> {
        let token = self.advance()?;
        if token.kind == expected {
            Ok(token)
        } else {
            Err(ParseError::UnexpectedToken {
                expected,
                found: token.kind,
                span: Span { start: token.start_pos as u32, end: token.end_pos as u32 },
            })
        }
    }

    fn expect_name(&mut self) -> Result<Token<'a>, ParseError> {
        let peeked = self.peek().map(|t| t.kind);
        match peeked {
            Some(TokenKind::StringLiteral | TokenKind::Identifier) => self.advance(),
            Some(found) => {
                let token = self.advance()?;
                Err(ParseError::UnexpectedToken {
                    expected: TokenKind::Identifier,
                    found,
                    span: Span { start: token.start_pos as u32, end: token.end_pos as u32 },
                })
            }
            None => Err(ParseError::UnexpectedEOF),
        }
    }

    pub fn push_error(&mut self, error: ParseError) -> bool {
        if self.errors.len() >= MAX_ERRORS {
            if self.errors.len() == MAX_ERRORS {
                self.errors.push(ParseError::TooManyErrors);
            }
            return true;
        }
        self.errors.push(error);
        false
    }

    pub fn synchronize(&mut self) {
        while let Some(token) = self.peek() {
            if token.kind == TokenKind::Semicolon {
                let _ = self.advance();
                break;
            }
            let _ = self.advance();
        }
    }

    pub fn parse_schema(&mut self) -> Result<Option<NodeId>, ParseError> {
        let mut first_table = None;
        let mut last_table = None;

        while let Some(token) = self.peek().copied() {
            if token.kind == TokenKind::Table {
                let table_token = match self.advance() {
                    Ok(t) => t,
                    Err(e) => {
                        self.push_error(e);
                        self.synchronize();
                        continue;
                    }
                };
                let span_start = table_token.start_pos as u32;
                
                let name_token = match self.expect_name() {
                    Ok(t) => t,
                    Err(e) => {
                        self.push_error(e);
                        self.synchronize();
                        continue;
                    }
                };
                let name_span = Span { start: name_token.start_pos as u32, end: name_token.end_pos as u32 };
                let name_id = self.arena.push(AstNode::Identifier {
                    name: name_token.lexeme.trim_matches('"').trim_matches('\''),
                    span: name_span,
                })?;

                let mut first_col = None;
                let mut last_col = None;
                if self.expect(TokenKind::LeftBrace).is_ok() {
                    while let Some(tok) = self.peek().copied() {
                        if tok.kind == TokenKind::RightBrace {
                            let _ = self.advance();
                            break;
                        } else if tok.kind == TokenKind::Column {
                            let _ = self.advance();
                            match self.expect_name() {
                                Ok(col_name_tok) => {
                                    let col_name_span = Span {
                                        start: col_name_tok.start_pos as u32,
                                        end: col_name_tok.end_pos as u32,
                                    };
                                    let col_name_id = self.arena.push(AstNode::Identifier {
                                        name: col_name_tok.lexeme.trim_matches('"').trim_matches('\''),
                                        span: col_name_span,
                                    })?;
                                    let col_id = self.arena.push(AstNode::Column {
                                        name: col_name_id,
                                        data_type: NodeId(0),
                                        next: None,
                                        span: col_name_span,
                                    })?;
                                    if first_col.is_none() {
                                        first_col = Some(col_id);
                                    }
                                    if let Some(last_id) = last_col {
                                        if let Some(AstNode::Column { next, .. }) =
                                            self.arena.get_mut(last_id)
                                        {
                                            *next = Some(col_id);
                                        }
                                    }
                                    last_col = Some(col_id);
                                }
                                Err(e) => {
                                    self.push_error(e);
                                    while let Some(t) = self.peek() {
                                        if t.kind == TokenKind::Column || t.kind == TokenKind::RightBrace {
                                            break;
                                        }
                                        let _ = self.advance();
                                    }
                                }
                            }
                        } else {
                            let bad_tok = match self.advance() {
                                Ok(t) => t,
                                Err(e) => {
                                    self.push_error(e);
                                    break;
                                }
                            };
                            self.push_error(ParseError::UnexpectedToken {
                                expected: TokenKind::Column,
                                found: bad_tok.kind,
                                span: Span { start: bad_tok.start_pos as u32, end: bad_tok.end_pos as u32 },
                            });
                        }
                    }
                }
                
                let span_end = self.peek().map_or(name_span.end, |t| t.start_pos as u32);
                let span = Span { start: span_start, end: span_end };
                
                let table_id = self.arena.push(AstNode::Table {
                    name: name_id,
                    body: first_col,
                    next: None,
                    span,
                })?;
                if first_table.is_none() {
                    first_table = Some(table_id);
                }
                if let Some(last_id) = last_table {
                    if let Some(AstNode::Table { next, .. }) = self.arena.get_mut(last_id) {
                        *next = Some(table_id);
                    }
                }
                last_table = Some(table_id);
            } else {
                let bad_tok = match self.advance() {
                    Ok(t) => t,
                    Err(e) => {
                        self.push_error(e);
                        self.synchronize();
                        continue;
                    }
                };
                self.push_error(ParseError::UnexpectedToken {
                    expected: TokenKind::Table,
                    found: bad_tok.kind,
                    span: Span { start: bad_tok.start_pos as u32, end: bad_tok.end_pos as u32 },
                });
                self.synchronize();
            }
        }
        Ok(first_table)
    }

    pub fn finish(self, root_nodes: Vec<NodeId>) -> ParseResult<'a> {
        ParseResult { arena: self.arena, root_nodes, errors: self.errors }
    }

    pub fn parse_expression(&mut self, binding_power: u8) -> Result<NodeId, ParseError> {
        self.parse_expr_internal(binding_power, 0)
    }

    fn parse_expr_internal(&mut self, binding_power: u8, depth: u16) -> Result<NodeId, ParseError> {
        if depth > MAX_PARSE_DEPTH {
            let span = self.peek().map_or(Span { start: 0, end: 0 }, |t| Span {
                start: t.start_pos as u32,
                end: t.end_pos as u32,
            });
            return Err(ParseError::RecursionLimitExceeded(span));
        }

        let mut left = self.parse_prefix(depth)?;

        while let Some(token) = self.peek() {
            let next_bp = Self::infix_binding_power(token.kind);
            if binding_power >= next_bp {
                break;
            }
            left = self.parse_infix(left, next_bp, depth + 1)?;
        }

        Ok(left)
    }

    const fn infix_binding_power(kind: TokenKind) -> u8 {
        match kind {
            TokenKind::Plus | TokenKind::Minus => 10,
            TokenKind::Star | TokenKind::Slash | TokenKind::Percent => 20,
            _ => 0,
        }
    }

    fn parse_prefix(&mut self, depth: u16) -> Result<NodeId, ParseError> {
        if depth > MAX_PARSE_DEPTH {
            return Err(ParseError::RecursionLimitExceeded(Span { start: 0, end: 0 }));
        }

        let token = self.advance()?;
        let span = Span { start: token.start_pos as u32, end: token.end_pos as u32 };

        match token.kind {
            TokenKind::Identifier => {
                self.arena.push(AstNode::Identifier { name: token.lexeme, span })
            }
            TokenKind::NumericLiteral | TokenKind::StringLiteral => {
                self.arena.push(AstNode::Literal { value: token.lexeme, span })
            }
            _ => Err(ParseError::InvalidSyntax {
                message: "Expected identifier or literal".to_string(),
                span,
            }),
        }
    }

    fn parse_infix(&mut self, left: NodeId, _bp: u8, depth: u16) -> Result<NodeId, ParseError> {
        if depth > MAX_PARSE_DEPTH {
            return Err(ParseError::RecursionLimitExceeded(Span { start: 0, end: 0 }));
        }

        let token = self.advance()?;
        let operator = match token.kind {
            TokenKind::Plus => 1,
            TokenKind::Star => 2,
            TokenKind::Minus => 3,
            TokenKind::Slash => 4,
            TokenKind::Percent => 5,
            _ => 0,
        };

        let right = self.parse_expr_internal(Self::infix_binding_power(token.kind), depth)?;
        let right_node = self.arena.get(right).ok_or(ParseError::UnexpectedEOF)?;
        let right_span = match right_node {
            AstNode::Literal { span, .. }
            | AstNode::Identifier { span, .. }
            | AstNode::BinaryOp { span, .. }
            | AstNode::Table { span, .. }
            | AstNode::Column { span, .. } => *span,
        };

        let left_node = self.arena.get(left).ok_or(ParseError::UnexpectedEOF)?;
        let left_span = match left_node {
            AstNode::Literal { span, .. }
            | AstNode::Identifier { span, .. }
            | AstNode::BinaryOp { span, .. }
            | AstNode::Table { span, .. }
            | AstNode::Column { span, .. } => *span,
        };

        let span = Span { start: left_span.start, end: right_span.end };

        self.arena.push(AstNode::BinaryOp { left, operator, right, span })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    #![allow(clippy::panic)]
    use super::*;

    #[test]
    fn test_topology() {
        let tokens = vec![
            Token {
                kind: TokenKind::Identifier,
                lexeme: "a",
                start_pos: 0,
                end_pos: 1,
                line: 1,
                col: 1,
            },
            Token { kind: TokenKind::Plus, lexeme: "+", start_pos: 2, end_pos: 3, line: 1, col: 3 },
            Token {
                kind: TokenKind::Identifier,
                lexeme: "b",
                start_pos: 4,
                end_pos: 5,
                line: 1,
                col: 5,
            },
            Token { kind: TokenKind::Star, lexeme: "*", start_pos: 6, end_pos: 7, line: 1, col: 7 },
            Token {
                kind: TokenKind::Identifier,
                lexeme: "c",
                start_pos: 8,
                end_pos: 9,
                line: 1,
                col: 9,
            },
        ];

        let mut parser = Parser::new(tokens.into_iter(), 5);
        let root = parser.parse_expression(0).unwrap();

        let result = parser.finish(vec![root]);

        assert_eq!(result.arena.nodes.len(), 5);
        assert!(matches!(result.arena.get(root), Some(AstNode::BinaryOp { operator: 1, .. })));
    }

    #[test]
    fn test_errors() {
        // Unexpected token
        let tokens = vec![Token {
            kind: TokenKind::Plus,
            lexeme: "+",
            start_pos: 0,
            end_pos: 1,
            line: 1,
            col: 1,
        }];
        let mut parser = Parser::new(tokens.into_iter(), 5);
        let err = parser.parse_expression(0).unwrap_err();
        assert!(matches!(err, ParseError::InvalidSyntax { .. }));

        let tokens2 = vec![
            Token {
                kind: TokenKind::Identifier,
                lexeme: "a",
                start_pos: 0,
                end_pos: 1,
                line: 1,
                col: 1,
            },
            Token { kind: TokenKind::Plus, lexeme: "+", start_pos: 2, end_pos: 3, line: 1, col: 3 },
        ];
        let mut parser2 = Parser::new(tokens2.into_iter(), 5);
        let err2 = parser2.parse_expression(0).unwrap_err();
        assert!(matches!(err2, ParseError::UnexpectedEOF));

        // Depth limit
        let mut parser3 = Parser::new(std::iter::empty(), 5);
        let err3 = parser3.parse_expr_internal(0, 1000).unwrap_err();
        assert!(matches!(err3, ParseError::RecursionLimitExceeded(_)));

        // expect() and push_error()
        let mut parser4 = Parser::new(
            vec![Token {
                kind: TokenKind::Plus,
                lexeme: "+",
                start_pos: 0,
                end_pos: 1,
                line: 1,
                col: 1,
            }]
            .into_iter(),
            5,
        );
        assert!(parser4.expect(TokenKind::Identifier).is_err());

        for _ in 0..101 {
            parser4.push_error(ParseError::UnexpectedEOF);
        }
        assert_eq!(parser4.errors.last().unwrap(), &ParseError::TooManyErrors);

        parser4.synchronize();
    }

    #[test]
    fn test_missing_coverage_parser() {
        let tokens = vec![
            Token {
                kind: TokenKind::Identifier,
                lexeme: "a",
                start_pos: 0,
                end_pos: 1,
                line: 1,
                col: 1,
            },
            Token {
                kind: TokenKind::Minus,
                lexeme: "-",
                start_pos: 1,
                end_pos: 2,
                line: 1,
                col: 2,
            }, // this will be skipped by synchronize!
            Token {
                kind: TokenKind::Semicolon,
                lexeme: ";",
                start_pos: 2,
                end_pos: 3,
                line: 1,
                col: 3,
            },
            Token {
                kind: TokenKind::Identifier,
                lexeme: "b",
                start_pos: 3,
                end_pos: 4,
                line: 1,
                col: 4,
            },
        ];

        let mut parser = Parser::new(tokens.into_iter(), 100);

        assert!(parser.expect(TokenKind::Identifier).is_ok());

        parser.synchronize();
        let b = parser.advance().unwrap();
        assert_eq!(b.lexeme, "b");

        let res = parser.parse_expression(0);
        assert!(res.is_err()); // Will fail to parse complete expression properly, but hits the operators
    }

    #[test]
    fn test_missing_coverage_parser_part2() {
        let mut parser3 = Parser::new(
            vec![Token {
                kind: TokenKind::Identifier,
                lexeme: "a",
                start_pos: 0,
                end_pos: 1,
                line: 1,
                col: 1,
            }]
            .into_iter(),
            100,
        );
        let res3 = parser3.parse_expr_internal(0, 1000);
        assert!(matches!(res3, Err(ParseError::RecursionLimitExceeded(_))));

        let mut parser5 = Parser::new(
            vec![
                Token {
                    kind: TokenKind::Identifier,
                    lexeme: "a",
                    start_pos: 0,
                    end_pos: 1,
                    line: 1,
                    col: 1,
                },
                Token {
                    kind: TokenKind::Minus,
                    lexeme: "-",
                    start_pos: 1,
                    end_pos: 2,
                    line: 1,
                    col: 2,
                },
                Token {
                    kind: TokenKind::Identifier,
                    lexeme: "b",
                    start_pos: 2,
                    end_pos: 3,
                    line: 1,
                    col: 3,
                },
                Token {
                    kind: TokenKind::Slash,
                    lexeme: "/",
                    start_pos: 3,
                    end_pos: 4,
                    line: 1,
                    col: 4,
                },
                Token {
                    kind: TokenKind::Identifier,
                    lexeme: "c",
                    start_pos: 4,
                    end_pos: 5,
                    line: 1,
                    col: 5,
                },
                Token {
                    kind: TokenKind::Percent,
                    lexeme: "%",
                    start_pos: 5,
                    end_pos: 6,
                    line: 1,
                    col: 6,
                },
                Token {
                    kind: TokenKind::Identifier,
                    lexeme: "d",
                    start_pos: 6,
                    end_pos: 7,
                    line: 1,
                    col: 7,
                },
            ]
            .into_iter(),
            100,
        );
        let res5 = parser5.parse_expression(0);
        assert!(res5.is_ok());
    }

    #[test]
    fn test_infix_coverage_parser() {
        let mut parser4 = Parser::new(
            vec![
                Token {
                    kind: TokenKind::Plus,
                    lexeme: "+",
                    start_pos: 1,
                    end_pos: 2,
                    line: 1,
                    col: 2,
                },
                Token {
                    kind: TokenKind::NumericLiteral,
                    lexeme: "2",
                    start_pos: 2,
                    end_pos: 3,
                    line: 1,
                    col: 3,
                },
            ]
            .into_iter(),
            100,
        );
        let res4 = parser4.parse_infix(NodeId(0), 0, 1000);
        assert!(matches!(res4, Err(ParseError::RecursionLimitExceeded(_))));

        let mut parser6 = Parser::new(
            vec![
                Token {
                    kind: TokenKind::NumericLiteral,
                    lexeme: "1",
                    start_pos: 0,
                    end_pos: 1,
                    line: 1,
                    col: 1,
                },
                Token {
                    kind: TokenKind::Plus,
                    lexeme: "+",
                    start_pos: 1,
                    end_pos: 2,
                    line: 1,
                    col: 2,
                },
                Token {
                    kind: TokenKind::NumericLiteral,
                    lexeme: "2",
                    start_pos: 2,
                    end_pos: 3,
                    line: 1,
                    col: 3,
                },
                Token {
                    kind: TokenKind::Semicolon,
                    lexeme: ";",
                    start_pos: 3,
                    end_pos: 4,
                    line: 1,
                    col: 4,
                },
            ]
            .into_iter(),
            100,
        );
        let res6 = parser6.parse_expression(0);
        assert!(res6.is_ok());

        let mut parser7 = Parser::new(
            vec![
                Token {
                    kind: TokenKind::Plus,
                    lexeme: "+",
                    start_pos: 0,
                    end_pos: 1,
                    line: 1,
                    col: 1,
                },
                Token {
                    kind: TokenKind::Semicolon,
                    lexeme: ";",
                    start_pos: 1,
                    end_pos: 2,
                    line: 1,
                    col: 2,
                },
            ]
            .into_iter(),
            100,
        );
        assert_eq!(
            Parser::<std::vec::IntoIter<Token>>::infix_binding_power(TokenKind::Semicolon),
            0
        );
        let res7 = parser7.parse_infix(NodeId(0), 0, 0);
        assert!(res7.is_err());
    }
}
