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
pub struct UpdateFields {
    pub table: NodeId,
    pub assignments: Option<NodeId>,
    pub r#where: Option<NodeId>,
    pub limit: Option<NodeId>,
    pub next: Option<NodeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AstNode<'a> {
    Literal {
        value: &'a str,
        span: Span,
    },
    Identifier {
        name: &'a str,
        span: Span,
    },
    BinaryOp {
        left: NodeId,
        operator: u8,
        right: NodeId,
        span: Span,
    },
    Table {
        name: NodeId,
        body: Option<NodeId>,
        next: Option<NodeId>,
        span: Span,
    },
    Column {
        name: NodeId,
        data_type: NodeId,
        next: Option<NodeId>,
        span: Span,
    },
    Update {
        fields: Box<UpdateFields>,
        span: Span,
    },
    Assignment {
        column: NodeId,
        value: NodeId,
        next: Option<NodeId>,
        span: Span,
    },


}

const _: () = assert!(
    std::mem::size_of::<AstNode>() <= 40,
    "AstNode exceeded 40 bytes. CPU cache locality compromised."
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
    pub fn new(
        mut tokenizer: crate::compiler::tokenizer::Tokenizer<'a>,
        estimated_tokens: usize,
    ) -> Self {
        let mut errors = Vec::new();
        let mut peeked = None;
        loop {
            match tokenizer.next_token() {
                Ok(token_opt) => {
                    peeked = token_opt;
                    break;
                }
                Err(e) => {
                    errors.push(ParseError::LexicalError(e.to_string()));
                    if errors.len() >= 100 {
                        errors.push(ParseError::TooManyErrors);
                        break;
                    }
                }
            }
        }
        Self { tokenizer, peeked, arena: AstArena::new((estimated_tokens / 2).min(8192)), errors }
    }

    pub const fn peek(&self) -> Option<&Token<'a>> {
        self.peeked.as_ref()
    }

    fn advance(&mut self) -> Result<Token<'a>, ParseError> {
        let current = self.peeked.take().ok_or(ParseError::UnexpectedEOF)?;
        loop {
            match self.tokenizer.next_token() {
                Ok(token_opt) => {
                    self.peeked = token_opt;
                    break;
                }
                Err(e) => {
                    if self.push_error(ParseError::LexicalError(e.to_string())) {
                        self.peeked = None;
                        break;
                    }
                }
            }
        }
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
        let peeked_tok = self.peek().copied();
        match peeked_tok {
            Some(t) if t.kind == TokenKind::StringLiteral || t.kind == TokenKind::Identifier => {
                self.advance()
            }
            Some(t) => {
                let found = t.kind;
                if found == TokenKind::RightBrace
                    || found == TokenKind::LeftBrace
                    || found == TokenKind::Semicolon
                {
                    return Err(ParseError::UnexpectedToken {
                        expected: TokenKind::Identifier,
                        found,
                        span: Span { start: t.start_pos as u32, end: t.end_pos as u32 },
                    });
                }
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
            if token.kind == TokenKind::Semicolon
                || token.kind == TokenKind::LeftBrace
                || token.kind == TokenKind::RightBrace
            {
                if let Err(e) = self.advance() {
                    self.push_error(e);
                }
                break;
            }
            if let Err(e) = self.advance() {
                self.push_error(e);
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn parse_schema(&mut self) -> Result<Option<NodeId>, ParseError> {
        let mut first_stmt = None;
        let mut last_stmt = None;

        while let Some(token) = self.peek().copied() {
            if token.kind == TokenKind::Table {
                let table_token = match self.advance() {
                    Ok(t) => t,
                    Err(e) => {
                        if self.push_error(e) {
                            break;
                        }
                        self.synchronize();
                        continue;
                    }
                };
                let span_start = table_token.start_pos as u32;

                let name_token = match self.expect_name() {
                    Ok(t) => t,
                    Err(e) => {
                        if self.push_error(e) {
                            break;
                        }
                        self.synchronize();
                        continue;
                    }
                };
                let name_span =
                    Span { start: name_token.start_pos as u32, end: name_token.end_pos as u32 };
                let name_id = self.arena.push(AstNode::Identifier {
                    name: name_token.lexeme.trim_matches('"').trim_matches('\''),
                    span: name_span,
                })?;

                let mut first_col = None;
                let mut last_col = None;
                let mut table_span_end = name_span.end;
                match self.expect(TokenKind::LeftBrace) {
                    Ok(_) => {
                        while let Some(tok) = self.peek().copied() {
                            if tok.kind == TokenKind::RightBrace {
                                if let Ok(consumed) = self.advance() {
                                    table_span_end = consumed.end_pos as u32;
                                }
                                break;
                            } else if tok.kind == TokenKind::Column {
                                let col_span_start = tok.start_pos as u32;
                                if let Err(e) = self.advance() {
                                    self.push_error(e);
                                }
                                match self.expect_name() {
                                    Ok(col_name_tok) => {
                                        let col_name_span = Span {
                                            start: col_name_tok.start_pos as u32,
                                            end: col_name_tok.end_pos as u32,
                                        };
                                        let col_name_id = self.arena.push(AstNode::Identifier {
                                            name: col_name_tok
                                                .lexeme
                                                .trim_matches('"')
                                                .trim_matches('\''),
                                            span: col_name_span,
                                        })?;

                                        // Parse the column data type
                                        let dt_tok = match self.expect_name() {
                                            Ok(t) => t,
                                            Err(e) => {
                                                if self.push_error(e) {
                                                    break;
                                                }
                                                // Fallback identifier to recover
                                                Token {
                                                    kind: TokenKind::Identifier,
                                                    lexeme: "unknown",
                                                    start_pos: col_name_tok.end_pos,
                                                    end_pos: col_name_tok.end_pos,
                                                    line: col_name_tok.line,
                                                    col: col_name_tok.col,
                                                }
                                            }
                                        };
                                        let dt_span = Span {
                                            start: dt_tok.start_pos as u32,
                                            end: dt_tok.end_pos as u32,
                                        };
                                        let dt_id = self.arena.push(AstNode::Identifier {
                                            name: dt_tok.lexeme,
                                            span: dt_span,
                                        })?;

                                        let mut col_span_end = dt_span.end;

                                        let col_id = self.arena.push(AstNode::Column {
                                            name: col_name_id,
                                            data_type: dt_id,
                                            next: None,
                                            span: Span { start: col_span_start, end: col_span_end },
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

                                        // Safely consume any column modifiers (e.g., 'not null', 'primary key', 'default')
                                        // until we see the start of the next column or the end of the table
                                        while let Some(peeked) = self.peek() {
                                            if peeked.kind == TokenKind::Column
                                                || peeked.kind == TokenKind::RightBrace
                                            {
                                                break;
                                            }
                                            match self.advance() {
                                                Ok(consumed) => {
                                                    col_span_end = consumed.end_pos as u32;
                                                }
                                                Err(e) => {
                                                    self.push_error(e);
                                                }
                                            }
                                        }

                                        if let Some(AstNode::Column { span, .. }) =
                                            self.arena.get_mut(col_id)
                                        {
                                            span.end = col_span_end;
                                        }
                                    }
                                    Err(e) => {
                                        if self.push_error(e) {
                                            break;
                                        }
                                        while let Some(t) = self.peek() {
                                            if t.kind == TokenKind::Column
                                                || t.kind == TokenKind::RightBrace
                                            {
                                                break;
                                            }
                                            if let Err(e) = self.advance() {
                                                self.push_error(e);
                                            }
                                        }
                                    }
                                }
                            } else {
                                let bad_tok = match self.advance() {
                                    Ok(t) => t,
                                    Err(e) => {
                                        if self.push_error(e) {
                                            break;
                                        }
                                        break;
                                    }
                                };
                                if self.push_error(ParseError::UnexpectedToken {
                                    expected: TokenKind::Column,
                                    found: bad_tok.kind,
                                    span: Span {
                                        start: bad_tok.start_pos as u32,
                                        end: bad_tok.end_pos as u32,
                                    },
                                }) {
                                    break;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if self.push_error(e) {
                            break;
                        }
                        self.synchronize();
                    }
                }

                let span = Span { start: span_start, end: table_span_end };

                let table_id = self.arena.push(AstNode::Table {
                    name: name_id,
                    body: first_col,
                    next: None,
                    span,
                })?;
                if first_stmt.is_none() {
                    first_stmt = Some(table_id);
                }
                if let Some(last_id) = last_stmt {
                    match self.arena.get_mut(last_id) {
                        Some(AstNode::Table { next, .. }) => *next = Some(table_id),
                        Some(AstNode::Update { fields, .. }) => fields.next = Some(table_id),
                        _ => {}
                    }
                }
                last_stmt = Some(table_id);
            } else if token.kind == TokenKind::Update {
                let update_id = match self.parse_update() {
                    Ok(id) => id,
                    Err(e) => {
                        if self.push_error(e) {
                            break;
                        }
                        self.synchronize();
                        continue;
                    }
                };
                if first_stmt.is_none() {
                    first_stmt = Some(update_id);
                }
                if let Some(last_id) = last_stmt {
                    match self.arena.get_mut(last_id) {
                        Some(AstNode::Table { next, .. }) => *next = Some(update_id),
                        Some(AstNode::Update { fields, .. }) => fields.next = Some(update_id),
                        _ => {}
                    }
                }
                last_stmt = Some(update_id);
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
        Ok(first_stmt)
    }

    pub fn parse_update(&mut self) -> Result<NodeId, ParseError> {
        let update_tok = self.expect(TokenKind::Update)?;
        let table_name_tok = self.expect_name()?;
        let table_name_span = Span {
            start: table_name_tok.start_pos as u32,
            end: table_name_tok.end_pos as u32,
        };
        let table_id = self.arena.push(AstNode::Identifier {
            name: table_name_tok.lexeme.trim_matches('"').trim_matches('\''),
            span: table_name_span,
        })?;

        self.expect(TokenKind::Set)?;

        let mut first_assign = None;
        let mut last_assign = None;

        loop {
            let col_tok = self.expect_name()?;
            let col_span = Span {
                start: col_tok.start_pos as u32,
                end: col_tok.end_pos as u32,
            };
            let column_id = self.arena.push(AstNode::Identifier {
                name: col_tok.lexeme.trim_matches('"').trim_matches('\''),
                span: col_span,
            })?;

            self.expect(TokenKind::Assign)?;

            let value_id = self.parse_expression(0)?;

            let val_node = self.arena.get(value_id).ok_or(ParseError::UnexpectedEOF)?;
            let val_span = match val_node {
                AstNode::Literal { span, .. }
                | AstNode::Identifier { span, .. }
                | AstNode::BinaryOp { span, .. }
                | AstNode::Table { span, .. }
                | AstNode::Column { span, .. }
                | AstNode::Update { span, .. }
                | AstNode::Assignment { span, .. } => *span,
            };

            let assign_span = Span {
                start: col_span.start,
                end: val_span.end,
            };

            let assign_id = self.arena.push(AstNode::Assignment {
                column: column_id,
                value: value_id,
                next: None,
                span: assign_span,
            })?;

            if first_assign.is_none() {
                first_assign = Some(assign_id);
            }
            if let Some(last_id) = last_assign {
                if let Some(AstNode::Assignment { next, .. }) = self.arena.get_mut(last_id) {
                    *next = Some(assign_id);
                }
            }
            last_assign = Some(assign_id);

            if self.peek().map(|t| t.kind) == Some(TokenKind::Comma) {
                self.advance()?;
            } else {
                break;
            }
        }

        let mut where_id = None;
        if self.peek().map(|t| t.kind) == Some(TokenKind::Where) {
            self.advance()?;
            let expr = self.parse_expression(0)?;
            where_id = Some(expr);
        }

        let mut limit_id = None;
        if self.peek().map(|t| t.kind) == Some(TokenKind::Limit) {
            self.advance()?;
            let lit = self.parse_expression(0)?;
            limit_id = Some(lit);
        }

        if self.peek().map(|t| t.kind) == Some(TokenKind::Semicolon) {
            self.advance()?;
        }

        let mut span_end = table_name_span.end;
        if let Some(l_id) = limit_id {
            if let Some(n) = self.arena.get(l_id) {
                span_end = match n {
                    AstNode::Literal { span, .. }
                    | AstNode::Identifier { span, .. }
                    | AstNode::BinaryOp { span, .. }
                    | AstNode::Table { span, .. }
                    | AstNode::Column { span, .. }
                    | AstNode::Update { span, .. }
                    | AstNode::Assignment { span, .. } => span.end,
                };
            }
        } else if let Some(w_id) = where_id {
            if let Some(n) = self.arena.get(w_id) {
                span_end = match n {
                    AstNode::Literal { span, .. }
                    | AstNode::Identifier { span, .. }
                    | AstNode::BinaryOp { span, .. }
                    | AstNode::Table { span, .. }
                    | AstNode::Column { span, .. }
                    | AstNode::Update { span, .. }
                    | AstNode::Assignment { span, .. } => span.end,
                };
            }
        } else if let Some(a_id) = last_assign {
            if let Some(n) = self.arena.get(a_id) {
                span_end = match n {
                    AstNode::Literal { span, .. }
                    | AstNode::Identifier { span, .. }
                    | AstNode::BinaryOp { span, .. }
                    | AstNode::Table { span, .. }
                    | AstNode::Column { span, .. }
                    | AstNode::Update { span, .. }
                    | AstNode::Assignment { span, .. } => span.end,
                };
            }
        }

        let update_span = Span {
            start: update_tok.start_pos as u32,
            end: span_end,
        };

        let update_node_id = self.arena.push(AstNode::Update {
            fields: Box::new(UpdateFields {
                table: table_id,
                assignments: first_assign,
                r#where: where_id,
                limit: limit_id,
                next: None,
            }),
            span: update_span,
        })?;

        Ok(update_node_id)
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
            | AstNode::Column { span, .. }
            | AstNode::Update { span, .. }
            | AstNode::Assignment { span, .. } => *span,
        };

        let left_node = self.arena.get(left).ok_or(ParseError::UnexpectedEOF)?;
        let left_span = match left_node {
            AstNode::Literal { span, .. }
            | AstNode::Identifier { span, .. }
            | AstNode::BinaryOp { span, .. }
            | AstNode::Table { span, .. }
            | AstNode::Column { span, .. }
            | AstNode::Update { span, .. }
            | AstNode::Assignment { span, .. } => *span,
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
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("a + b * c");
        let mut parser = Parser::new(tokenizer, 5);
        let root = parser.parse_expression(0).unwrap();

        let result = parser.finish(vec![root]);

        assert_eq!(result.arena.nodes.len(), 5);
        assert!(matches!(result.arena.get(root), Some(AstNode::BinaryOp { operator: 1, .. })));
    }

    #[test]
    fn test_errors() {
        // Unexpected token
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("+");
        let mut parser = Parser::new(tokenizer, 5);
        let err = parser.parse_expression(0).unwrap_err();
        assert!(matches!(err, ParseError::InvalidSyntax { .. }));

        let tokenizer2 = crate::compiler::tokenizer::Tokenizer::new("a +");
        let mut parser2 = Parser::new(tokenizer2, 5);
        let err2 = parser2.parse_expression(0).unwrap_err();
        assert!(matches!(err2, ParseError::UnexpectedEOF));

        // Depth limit
        let tokenizer3 = crate::compiler::tokenizer::Tokenizer::new("");
        let mut parser3 = Parser::new(tokenizer3, 5);
        let err3 = parser3.parse_expr_internal(0, 1000).unwrap_err();
        assert!(matches!(err3, ParseError::RecursionLimitExceeded(_)));

        // expect() and push_error()
        let tokenizer4 = crate::compiler::tokenizer::Tokenizer::new("+");
        let mut parser4 = Parser::new(tokenizer4, 5);
        assert!(parser4.expect(TokenKind::Identifier).is_err());

        for _ in 0..101 {
            parser4.push_error(ParseError::UnexpectedEOF);
        }
        assert_eq!(parser4.errors.last().unwrap(), &ParseError::TooManyErrors);

        parser4.synchronize();
    }

    #[test]
    fn test_missing_coverage_parser() {
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("a - ; b");
        let mut parser = Parser::new(tokenizer, 100);

        assert!(parser.expect(TokenKind::Identifier).is_ok());

        parser.synchronize();
        let b = parser.advance().unwrap();
        assert_eq!(b.lexeme, "b");

        let res = parser.parse_expression(0);
        assert!(res.is_err()); // Will fail to parse complete expression properly, but hits the operators
    }

    #[test]
    fn test_missing_coverage_parser_part2() {
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("a");
        let mut parser3 = Parser::new(tokenizer, 100);
        let res3 = parser3.parse_expr_internal(0, 1000);
        assert!(matches!(res3, Err(ParseError::RecursionLimitExceeded(_))));

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("a - b / c % d");
        let mut parser5 = Parser::new(tokenizer, 100);
        let res5 = parser5.parse_expression(0);
        assert!(res5.is_ok());

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("+ 1");
        let mut parser4 = Parser::new(tokenizer, 100);
        let res4 = parser4.parse_infix(NodeId(0), 0, 1000);
        assert!(matches!(res4, Err(ParseError::RecursionLimitExceeded(_))));

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("1 + 2 ;");
        let mut parser6 = Parser::new(tokenizer, 100);
        let _res6 = parser6.parse_expression(0);

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("+ ;");
        let mut parser7 = Parser::new(tokenizer, 100);
        assert_eq!(Parser::infix_binding_power(TokenKind::Semicolon), 0);
        let res7 = parser7.parse_infix(NodeId(0), 0, 0);
        assert!(res7.is_err());
    }
    #[test]
    fn test_parse_schema_coverage() {
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table users { column id }");
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_some());

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new(
            "table users { column id } table posts { column title }",
        );
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_some());

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table users column id"); // missing braces
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_some());

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("invalid_token { }");
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_none()); // Should recover and push error

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table { }"); // no name
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_none());

        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table users { invalid }");
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_some());
    }

    #[test]
    fn test_expect_name_boundary() {
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table }");
        let mut parser = Parser::new(tokenizer, 100);
        let _ = parser.parse_schema();
        assert!(parser.errors.iter().any(|e| matches!(e, ParseError::UnexpectedToken { .. })));

        let tokenizer2 = crate::compiler::tokenizer::Tokenizer::new("table ;");
        let mut parser2 = Parser::new(tokenizer2, 100);
        let _ = parser2.parse_schema();
        assert!(parser2.errors.iter().any(|e| matches!(e, ParseError::UnexpectedToken { .. })));

        let tokenizer3 = crate::compiler::tokenizer::Tokenizer::new("table {");
        let mut parser3 = Parser::new(tokenizer3, 100);
        let _ = parser3.parse_schema();
        assert!(parser3.errors.iter().any(|e| matches!(e, ParseError::UnexpectedToken { .. })));
    }

    #[test]
    fn test_advance_lexical_error() {
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new("table users { column $ id }");
        let mut parser = Parser::new(tokenizer, 100);
        let root = parser.parse_schema().unwrap();
        assert!(root.is_some());
        assert!(parser.errors.iter().any(|e| matches!(e, ParseError::LexicalError(_))));
    }

    #[test]
    fn test_advance_too_many_lexical_errors() {
        let garbage = "$".repeat(101);
        let src = format!("table users {{ {garbage} }}");
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new(&src);
        let mut parser = Parser::new(tokenizer, 100);
        let _ = parser.parse_schema();
        assert_eq!(parser.errors.last().unwrap(), &ParseError::TooManyErrors);
    }
}
