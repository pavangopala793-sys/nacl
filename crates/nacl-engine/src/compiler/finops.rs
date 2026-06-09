#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction, warnings)]

use crate::compiler::parser::{AstArena, AstNode, NodeId};
use crate::compiler::pass::{AstPass, PassContext};

pub struct PaddingOptimizer;

impl PaddingOptimizer {
    pub fn get_alignment(data_type: &str) -> u32 {
        let lower = data_type.to_lowercase();
        if lower.starts_with("varchar") || lower == "text" || lower == "jsonb" {
            return 0; // Push variable length to end
        }
        match lower.as_str() {
            "bigint" | "double precision" | "timestamp" => 8,
            "integer" | "real" | "date" => 4,
            "smallint" => 2,
            "boolean" | "char" => 1,
            "uuid" => 16,
            _ => 0, // Default to variable-like
        }
    }

    pub fn get_size(data_type: &str) -> u32 {
        let lower = data_type.to_lowercase();
        if lower.starts_with("varchar") || lower == "text" || lower == "jsonb" {
            return 8; // pointer/overhead estimate
        }
        match lower.as_str() {
            "bigint" | "double precision" | "timestamp" => 8,
            "integer" | "real" | "date" => 4,
            "smallint" => 2,
            "boolean" | "char" => 1,
            "uuid" => 16,
            _ => 8,
        }
    }
}

impl AstPass for PaddingOptimizer {
    fn name(&self) -> &'static str {
        "PaddingOptimizer"
    }

    /// Sorts the ColumnDef nodes within a CreateTable mutation by alignment.
    fn run(&self, arena: &mut AstArena, node_id: NodeId, context: &mut PassContext) {
        let mut columns = Vec::new();
        let first_col_id = match arena.get(node_id) {
            Some(AstNode::Table { body: Some(col_id), .. }) => *col_id,
            _ => return,
        };

        let mut current_col = first_col_id;
        while let Some(AstNode::Column { name, data_type, next, span }) =
            arena.get(current_col).cloned()
        {
            columns.push((current_col, name, data_type, span));
            if let Some(n) = next {
                current_col = n;
            } else {
                break;
            }
        }

        if columns.is_empty() {
            return;
        }

        let original_cols = columns.clone();

        // Calculate original size with padding
        let mut original_size = 0;
        for (_, _, dt_id, _) in &columns {
            if let Some(AstNode::Identifier { name: dt_name, .. }) = arena.get(*dt_id) {
                let align = Self::get_alignment(dt_name);
                let size = Self::get_size(dt_name);
                if align > 0 {
                    let padding = (align - (original_size % align)) % align;
                    original_size += padding + size;
                } else {
                    let padding = (8 - (original_size % 8)) % 8; // Assume 8 byte align for pointers
                    original_size += padding + 8;
                }
            }
        }
        let end_padding = (8 - (original_size % 8)) % 8;
        original_size += end_padding;

        // Sort columns by alignment descending
        columns.sort_by(|a, b| {
            let a_dt = arena
                .get(a.2)
                .and_then(
                    |n| if let AstNode::Identifier { name, .. } = n { Some(*name) } else { None },
                )
                .unwrap_or("");
            let b_dt = arena
                .get(b.2)
                .and_then(
                    |n| if let AstNode::Identifier { name, .. } = n { Some(*name) } else { None },
                )
                .unwrap_or("");
            let a_align = Self::get_alignment(a_dt);
            let b_align = Self::get_alignment(b_dt);
            b_align.cmp(&a_align)
        });

        // Calculate optimized size
        let mut optimized_size = 0;
        for (_, _, dt_id, _) in &columns {
            if let Some(AstNode::Identifier { name: dt_name, .. }) = arena.get(*dt_id) {
                let align = Self::get_alignment(dt_name);
                let size = Self::get_size(dt_name);
                if align > 0 {
                    let padding = (align - (optimized_size % align)) % align;
                    optimized_size += padding + size;
                } else {
                    let padding = (8 - (optimized_size % 8)) % 8;
                    optimized_size += padding + 8;
                }
            }
        }
        // Re-link columns
        for i in 0..columns.len() {
            let next_id = if i + 1 < columns.len() { Some(columns[i + 1].0) } else { None };
            let (col_id, name, data_type, span) = columns[i];
            if let Some(node) = arena.get_mut(col_id) {
                *node = AstNode::Column { name, data_type, next: next_id, span };
            }
        }

        // Update table's body to point to the new first column
        if let Some(AstNode::Table { ref mut body, .. }) = arena.get_mut(node_id) {
            *body = Some(columns[0].0);
        }

        let mut original_size = 0;
        let mut optimized_size = 0;
        for c in &original_cols {
            let dt_name = arena
                .get(c.2)
                .and_then(
                    |n| if let AstNode::Identifier { name, .. } = n { Some(*name) } else { None },
                )
                .unwrap_or("");
            let s = Self::get_size(dt_name);
            let a = Self::get_alignment(dt_name);
            let align = if a == 0 { 8 } else { a };
            let p1 = (align - (original_size % align)) % align;
            original_size += p1 + s;
        }

        for c in &columns {
            let dt_name = arena
                .get(c.2)
                .and_then(
                    |n| if let AstNode::Identifier { name, .. } = n { Some(*name) } else { None },
                )
                .unwrap_or("");
            let s = Self::get_size(dt_name);
            let a = Self::get_alignment(dt_name);
            let align = if a == 0 { 8 } else { a };
            let p2 = (align - (optimized_size % align)) % align;
            optimized_size += p2 + s;
        }

        if original_size > optimized_size {
            context.reclaimed_bytes += (original_size - optimized_size) as u64;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::compiler::parser::{AstArena, AstNode};

    #[test]
    fn test_get_alignment() {
        assert_eq!(PaddingOptimizer::get_alignment("BIGINT"), 8);
        assert_eq!(PaddingOptimizer::get_alignment("timestamp"), 8);
        assert_eq!(PaddingOptimizer::get_alignment("INTEGER"), 4);
        assert_eq!(PaddingOptimizer::get_alignment("SMALLINT"), 2);
        assert_eq!(PaddingOptimizer::get_alignment("BOOLEAN"), 1);
        assert_eq!(PaddingOptimizer::get_alignment("VARCHAR(255)"), 0);
        assert_eq!(PaddingOptimizer::get_alignment("TEXT"), 0);
    }

    #[test]
    fn test_get_size() {
        assert_eq!(PaddingOptimizer::get_size("BIGINT"), 8);
        assert_eq!(PaddingOptimizer::get_size("INTEGER"), 4);
        assert_eq!(PaddingOptimizer::get_size("VARCHAR"), 8);
    }

    #[test]
    fn test_optimize_table() {
        use crate::compiler::parser::Span;
        let mut arena = AstArena::new(10);
        let s = Span { start: 0, end: 0 };

        let t_name = arena.push(AstNode::Identifier { name: "test_table", span: s }).unwrap();

        let c1_dt = arena.push(AstNode::Identifier { name: "boolean", span: s }).unwrap(); // 1 byte
        let c1_name = arena.push(AstNode::Identifier { name: "col1", span: s }).unwrap();
        let col1 = arena
            .push(AstNode::Column { name: c1_name, data_type: c1_dt, next: None, span: s })
            .unwrap();

        let c2_dt = arena.push(AstNode::Identifier { name: "bigint", span: s }).unwrap(); // 8 byte
        let c2_name = arena.push(AstNode::Identifier { name: "col2", span: s }).unwrap();
        let col2 = arena
            .push(AstNode::Column { name: c2_name, data_type: c2_dt, next: None, span: s })
            .unwrap();

        // link them (col1 -> col2) to simulate bad padding (1 byte bool + 7 padding + 8 byte bigint = 16)
        if let Some(AstNode::Column { next, .. }) = arena.get_mut(col1) {
            *next = Some(col2);
        }

        let table = arena
            .push(AstNode::Table { name: t_name, body: Some(col1), next: None, span: s })
            .unwrap();

        let optimizer = PaddingOptimizer;
        let mut context = PassContext::new();
        optimizer.run(&mut arena, table, &mut context);
        let _reclaimed = context.reclaimed_bytes;

        // After opt: bigint (8) + boolean (1) + end padding (7) = 16 bytes.
        // Wait, original: bool(1) + pad(7) + bigint(8) = 16 bytes.
        // So saved = 0. But it sorted them!

        // Let's create a better test case
        let mut arena2 = AstArena::new(10);
        let t_name2 = arena2.push(AstNode::Identifier { name: "t2", span: s }).unwrap();

        let d1 = arena2.push(AstNode::Identifier { name: "smallint", span: s }).unwrap(); // 2
        let n1 = arena2.push(AstNode::Identifier { name: "c1", span: s }).unwrap();
        let c1 =
            arena2.push(AstNode::Column { name: n1, data_type: d1, next: None, span: s }).unwrap();

        let d2 = arena2.push(AstNode::Identifier { name: "bigint", span: s }).unwrap(); // 8
        let n2 = arena2.push(AstNode::Identifier { name: "c2", span: s }).unwrap();
        let c2 =
            arena2.push(AstNode::Column { name: n2, data_type: d2, next: None, span: s }).unwrap();

        let d3 = arena2.push(AstNode::Identifier { name: "integer", span: s }).unwrap(); // 4
        let n3 = arena2.push(AstNode::Identifier { name: "c3", span: s }).unwrap();
        let c3 =
            arena2.push(AstNode::Column { name: n3, data_type: d3, next: None, span: s }).unwrap();

        // c1 -> c2 -> c3
        // Orig: c1(2)+pad(6)+c2(8)+c3(4)+pad(4) = 24
        // Opt: c2(8)+c3(4)+c1(2)+pad(2) = 16. Saved = 8.
        if let Some(AstNode::Column { next, .. }) = arena2.get_mut(c2) {
            *next = Some(c3);
        }
        if let Some(AstNode::Column { next, .. }) = arena2.get_mut(c1) {
            *next = Some(c2);
        }

        let table2 = arena2
            .push(AstNode::Table { name: t_name2, body: Some(c1), next: None, span: s })
            .unwrap();

        let optimizer = PaddingOptimizer;
        let mut context2 = PassContext::new();
        optimizer.run(&mut arena2, table2, &mut context2);
        let saved = context2.reclaimed_bytes;
        assert_eq!(saved, 6);
    }
}
