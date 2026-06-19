use crate::compiler::parser::{AstArena, NodeId};
use std::collections::BTreeSet;

/// A context passed through all compiler passes to collect telemetry, diagnostics, and metrics.
#[derive(Default)]
pub struct PassContext {
    pub reclaimed_bytes: u64,
    pub security_warnings: usize,
    pub linter_errors: usize,
    pub chunked_updates: BTreeSet<String>,
}

impl PassContext {
    #[must_use]
    pub fn new() -> Self {
        Self {
            reclaimed_bytes: 0,
            security_warnings: 0,
            linter_errors: 0,
            chunked_updates: BTreeSet::new(),
        }
    }
}

/// A scalable, Google-grade compiler pass that mutates the AST and records diagnostics into the `PassContext`.
pub trait AstPass: Send + Sync {
    /// The unique identifier of this pass.
    fn name(&self) -> &'static str;

    /// Executes the optimization pass on a specific node in the arena.
    fn run(&self, arena: &mut AstArena, node_id: NodeId, context: &mut PassContext);
}

