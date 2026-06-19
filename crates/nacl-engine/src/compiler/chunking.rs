use crate::compiler::parser::{AstArena, AstNode, NodeId};
use crate::compiler::pass::{AstPass, PassContext};

pub struct ChunkedUpdatePass;

impl AstPass for ChunkedUpdatePass {
    fn name(&self) -> &'static str {
        "ChunkedUpdatePass"
    }

    fn run(&self, arena: &mut AstArena, node_id: NodeId, context: &mut PassContext) {
        let mut stack = vec![node_id];
        while let Some(current_id) = stack.pop() {
            let node = arena.get(current_id);
            match node {
                Some(AstNode::Update { fields, .. }) => {
                    if fields.limit.is_none() {
                        if let Some(AstNode::Identifier { name, .. }) = arena.get(fields.table) {
                            context.chunked_updates.insert((*name).to_string());
                        }
                    }
                }
                Some(AstNode::Table { body, .. }) => {
                    if let Some(body_id) = body {
                        stack.push(*body_id);
                    }
                }
                Some(AstNode::Column { next, .. }) => {
                    if let Some(next_id) = next {
                        stack.push(*next_id);
                    }
                }
                Some(AstNode::Assignment { next, .. }) => {
                    if let Some(next_id) = next {
                        stack.push(*next_id);
                    }
                }
                _ => {}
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

    #[test]
    fn test_chunking_pass_detection() {
        use crate::compiler::tokenizer::Tokenizer;
        use crate::compiler::parser::Parser;

        let input = "UPDATE users SET status = 'active';";
        let tokenizer = Tokenizer::new(input);
        let mut parser = Parser::new(tokenizer, 10);
        let root = parser.parse_schema().unwrap().unwrap();
        let parse_res = parser.finish(vec![]);

        let pass = ChunkedUpdatePass;
        let mut context = PassContext::default();
        let mut arena = parse_res.arena;
        pass.run(&mut arena, root, &mut context);

        assert!(context.chunked_updates.contains("users"));
    }
}

