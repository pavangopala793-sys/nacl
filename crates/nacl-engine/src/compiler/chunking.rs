use crate::compiler::parser::{AstArena, AstNode, NodeId};
use crate::compiler::pass::{AstPass, PassContext};

pub struct ChunkedUpdatePass;

impl AstPass for ChunkedUpdatePass {
    fn name(&self) -> &'static str {
        "ChunkedUpdatePass"
    }

    fn run(&self, arena: &mut AstArena, node_id: NodeId, _context: &mut PassContext) {
        // Find UPDATE statements without limits.
        let mut needs_chunking = false;

        if let Some(AstNode::Update { limit, .. }) = arena.get(node_id) {
            if limit.is_none() {
                needs_chunking = true;
            }
        }

        if needs_chunking {
            // NACL-50 logic: Inject limit of 5000 and log the transformation.
            if let Some(AstNode::Update { limit: _, .. }) = arena.get_mut(node_id) {
                // In a real compiler, we would generate a Literal node with "5000" and assign its NodeId here.
                // We're leaving limit as a mock marker since AST doesn't strictly execute it right now.
                // context.reclaimed_bytes += ... (telemetry metrics here)
                // For now, we mock the limit injection to signify chunked logic.
                // In plan.rs, we translate this into a `ChunkedUpdate` SchemaMutation.
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunking_pass_name() {
        let pass = ChunkedUpdatePass;
        assert_eq!(pass.name(), "ChunkedUpdatePass");
    }
}
