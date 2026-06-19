use crate::compiler::parser::{AstArena, AstNode, NodeId, Span};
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

/// Helper function to calculate table size including necessary alignment padding.
fn calculate_table_size(columns: &[(NodeId, NodeId, NodeId, Span)], arena: &AstArena) -> u64 {
    let mut current_size: u64 = 0;
    for &(_, _, dt_id, _) in columns {
        let dt_name = arena
            .get(dt_id)
            .and_then(|n| {
                if let AstNode::Identifier { name, .. } = n {
                    Some(*name)
                } else {
                    None
                }
            })
            .unwrap_or("");
        let col_size = u64::from(PaddingOptimizer::get_size(dt_name));
        let a = PaddingOptimizer::get_alignment(dt_name);
        let align = u64::from(if a == 0 { 8 } else { a });

        let padding = match current_size.checked_rem(align) {
            Some(0) | None => 0,
            Some(rem) => align.checked_sub(rem).unwrap_or(0),
        };
        current_size = current_size.checked_add(padding).unwrap_or(current_size);
        current_size = current_size.checked_add(col_size).unwrap_or(current_size);
    }
    // Add end padding to align struct size to 8-byte boundary
    let end_padding = match current_size.checked_rem(8) {
        Some(0) | None => 0,
        Some(rem) => 8_u64.checked_sub(rem).unwrap_or(0),
    };
    current_size.checked_add(end_padding).unwrap_or(current_size)
}

impl AstPass for PaddingOptimizer {
    fn name(&self) -> &'static str {
        "PaddingOptimizer"
    }

    /// Sorts the ColumnDef nodes within a CreateTable mutation by alignment descending.
    fn run(&self, arena: &mut AstArena, node_id: NodeId, context: &mut PassContext) {
        let first_col_id = match arena.get(node_id) {
            Some(AstNode::Table { body: Some(col_id), .. }) => *col_id,
            _ => return,
        };

        let mut columns = Vec::new();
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

        let original_size = calculate_table_size(&columns, arena);

        // Sort columns by alignment descending
        columns.sort_by(|a, b| {
            let a_dt = arena
                .get(a.2)
                .and_then(|n| {
                    if let AstNode::Identifier { name, .. } = n {
                        Some(*name)
                    } else {
                        None
                    }
                })
                .unwrap_or("");
            let b_dt = arena
                .get(b.2)
                .and_then(|n| {
                    if let AstNode::Identifier { name, .. } = n {
                        Some(*name)
                    } else {
                        None
                    }
                })
                .unwrap_or("");
            let a_align = PaddingOptimizer::get_alignment(a_dt);
            let b_align = PaddingOptimizer::get_alignment(b_dt);
            b_align.cmp(&a_align)
        });

        let optimized_size = calculate_table_size(&columns, arena);

        // Re-link columns
        for i in 0..columns.len() {
            let next_id = if i + 1 < columns.len() {
                columns.get(i + 1).map(|c| c.0)
            } else {
                None
            };
            if let Some(&(col_id, name, data_type, span)) = columns.get(i) {
                if let Some(node) = arena.get_mut(col_id) {
                    *node = AstNode::Column { name, data_type, next: next_id, span };
                }
            }
        }

        // Update table's body to point to the new first column
        if let Some(&first_col) = columns.first() {
            if let Some(AstNode::Table { ref mut body, .. }) = arena.get_mut(node_id) {
                *body = Some(first_col.0);
            }
        }

        if original_size > optimized_size {
            if let Some(saved) = original_size.checked_sub(optimized_size) {
                context.reclaimed_bytes = context.reclaimed_bytes.checked_add(saved).unwrap_or(context.reclaimed_bytes);
            }
        }
    }
}

#[cfg(test)]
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
        assert_eq!(saved, 8);
    }
}
