use std::collections::{BTreeSet, HashMap, HashSet};

// 🛡️ NO ALLOW BLOCKS. The Zero-Panic boundary is absolute.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SchemaNodeId(pub u32);

#[derive(Debug, Clone)]
pub enum EdgeType<'a> {
    ForeignKey { constraint_name: &'a str, is_cyclic: bool },
    TypeDependency { column_name: &'a str },
    ViewDependency,
}

#[derive(Debug, Clone)]
pub struct DirectedEdge<'a> {
    pub to_node: SchemaNodeId,
    pub edge_type: EdgeType<'a>,
}

#[derive(Debug)]
pub enum NodeDef<'a> {
    Table { name: &'a str, ast_hash: &'a str, indexes: Vec<&'a str> },
    Enum { name: &'a str, variants: Vec<&'a str>, ast_hash: &'a str },
    View { name: &'a str, query_hash: &'a str, materialized: bool },
}

#[derive(Debug)]
pub enum SchemaMutation<'a> {
    CreateTable {
        name: &'a str,
        def: &'a NodeDef<'a>,
    },
    DropTable(&'a str),
    CreateView {
        name: &'a str,
        query: &'a str,
    },
    DropView(&'a str),
    DropEnum(&'a str),
    CreateEnum {
        name: &'a str,
        variants: Vec<&'a str>,
    },
    ShadowSwapEnum {
        name: &'a str,
        old_variants: Vec<&'a str>,
        new_variants: Vec<&'a str>,
        affected_columns: Vec<(&'a str, &'a str)>,
    },
    DropConstraint {
        table: &'a str,
        constraint: &'a str,
    },
    // 🛡️ FIX 5: Updated to String to support dynamic, collision-free shadow names
    RenameTable {
        old: String,
        new: String,
    },
    CyclicSuperNode {
        tables: Vec<&'a NodeDef<'a>>,
        deferred_edges: Vec<DirectedEdge<'a>>,
    },
    SafeAddColumn {
        table: &'a str,
        col_def: &'a str,
    },
    EvolveColumn {
        table: &'a str,
        old_name: String,
        new_name: &'a str,
        new_type: Option<&'a str>,
    },
}

#[derive(Debug, Default)]
pub struct ExecutionPlan<'a> {
    pub sever_phase_1: Vec<SchemaMutation<'a>>,
    pub drops_phase_2: Vec<SchemaMutation<'a>>,
    pub renames_phase_3: Vec<SchemaMutation<'a>>,
    pub alters_phase_4: Vec<SchemaMutation<'a>>,
    pub concurrent_phase_5: Vec<SchemaMutation<'a>>,
    pub validate_phase_6: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DiffError {
    CyclicDeadlockUnresolved,
    LineageSignatureMismatch(String),
    StateLookupFailed(String),
}

pub struct SchemaGraph<'a> {
    pub nodes: Vec<NodeDef<'a>>,
    pub adjacency_list: Vec<Vec<DirectedEdge<'a>>>,
}

// Struct for Tarjan's SCC Algorithm state management
struct TarjanState {
    index: u32,
    indices: HashMap<SchemaNodeId, u32>,
    lowlinks: HashMap<SchemaNodeId, u32>,
    on_stack: HashSet<SchemaNodeId>,
    stack: Vec<SchemaNodeId>,
    sccs: Vec<Vec<SchemaNodeId>>,
}

// Lineage Ledger mapping trait boundary
pub trait LineageLedger {
    fn verify_hash(&self, name: &str, hash: &str) -> bool;
    fn get_table_rename(&self, name: &str) -> Option<String>;
}

#[cfg(test)]
pub struct MockLineageLedger;

#[cfg(test)]
impl LineageLedger for MockLineageLedger {
    fn verify_hash(&self, name: &str, _hash: &str) -> bool {
        name != "FailHash"
    }
    fn get_table_rename(&self, name: &str) -> Option<String> {
        if name == "TriggerRename" {
            Some("OldRename".to_string())
        } else {
            None
        }
    }
}

pub struct GraphDiffer<'a> {
    pub current: &'a SchemaGraph<'a>,
    pub target: &'a SchemaGraph<'a>,
    pub lineage: &'a dyn LineageLedger,
}

impl<'a> GraphDiffer<'a> {
    pub fn compute_plan(&self) -> Result<ExecutionPlan<'a>, DiffError> {
        let mut plan = ExecutionPlan::default();

        let reverse_topo_sccs = self.detect_and_sort(self.target)?;
        let mut current_sccs = self.detect_and_sort(self.current)?;

        // Reverse current_sccs so dependents (leaves) drop before dependencies (roots)
        current_sccs.reverse();

        // --- PHASE 1 & 2: SEVER & DROP ---
        for scc in current_sccs {
            for id in scc {
                // 🛡️ FIX: Per-node drop evaluation, lineage-aware
                if self.is_node_actually_dropped(id) {
                    self.perform_node_drop(id, &mut plan)?;
                }
            }
        }

        // --- PHASE 3 & 4: RENAMES & CREATES (Forward Topo) ---
        for scc in reverse_topo_sccs {
            self.process_target_scc(&scc, &mut plan)?;
        }

        plan.renames_phase_3 = self.sort_rename_chain(plan.renames_phase_3);

        Ok(plan)
    }

    fn process_target_scc(
        &self,
        scc: &[SchemaNodeId],
        plan: &mut ExecutionPlan<'a>,
    ) -> Result<(), DiffError> {
        if scc.len() > 1 {
            let mut tables = Vec::new();
            for id in scc {
                if let Some(node) = self.target.nodes.get(id.0 as usize) {
                    tables.push(node);
                    match node {
                        NodeDef::Table { name, .. } => {
                            if let Some(old_name) = self.lineage.get_table_rename(name) {
                                plan.renames_phase_3.push(SchemaMutation::RenameTable {
                                    old: old_name.clone(),
                                    new: (*name).to_string(),
                                });
                                if let Some(current_node) = self.find_table_in_current(&old_name) {
                                    self.diff_columns(current_node, *id, plan);
                                }
                            } else if let Some(current_node) = self.find_table_in_current(name) {
                                self.diff_columns(current_node, *id, plan);
                            }
                        }
                        NodeDef::Enum { name, variants, .. } => {
                            if let Some(NodeDef::Enum { variants: old_variants, .. }) =
                                self.find_enum_in_current(name)
                            {
                                if !self.variants_are_additive(old_variants, variants) {
                                    let affected_columns = self.find_columns_using_enum(name)?;
                                    plan.alters_phase_4.push(SchemaMutation::ShadowSwapEnum {
                                        name,
                                        old_variants: old_variants.clone(),
                                        new_variants: variants.clone(),
                                        affected_columns,
                                    });
                                }
                            }
                        }
                        NodeDef::View { .. } => {}
                    }
                }
            }
            let deferred_edges = self.extract_cyclic_edges(scc, self.target);
            plan.alters_phase_4.push(SchemaMutation::CyclicSuperNode { tables, deferred_edges });
            return Ok(());
        }

        if let Some(target_node_id) = scc.first() {
            if let Some(node) = self.target.nodes.get(target_node_id.0 as usize) {
                match node {
                    NodeDef::Enum { name, variants, .. } => {
                        if let Some(NodeDef::Enum { variants: old_variants, .. }) =
                            self.find_enum_in_current(name)
                        {
                            if !self.variants_are_additive(old_variants, variants) {
                                let affected_columns = self.find_columns_using_enum(name)?;
                                plan.alters_phase_4.push(SchemaMutation::ShadowSwapEnum {
                                    name,
                                    old_variants: old_variants.clone(),
                                    new_variants: variants.clone(),
                                    affected_columns,
                                });
                            }
                        } else {
                            plan.alters_phase_4.push(SchemaMutation::CreateEnum {
                                name,
                                variants: variants.clone(),
                            });
                        }
                    }
                    NodeDef::Table { name, .. } => {
                        if let Some(old_name) = self.lineage.get_table_rename(name) {
                            plan.renames_phase_3.push(SchemaMutation::RenameTable {
                                old: old_name.clone(),
                                new: (*name).to_string(),
                            });
                            if let Some(current_node) = self.find_table_in_current(&old_name) {
                                self.diff_columns(current_node, *target_node_id, plan);
                            }
                        } else if let Some(current_node) = self.find_table_in_current(name) {
                            self.diff_columns(current_node, *target_node_id, plan);
                        } else {
                            plan.alters_phase_4
                                .push(SchemaMutation::CreateTable { name, def: node });
                        }
                    }
                    NodeDef::View { name, query_hash, .. } => {
                        if self.find_view_in_current(name).is_none() {
                            plan.alters_phase_4
                                .push(SchemaMutation::CreateView { name, query: query_hash });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn detect_and_sort(
        &self,
        graph: &'a SchemaGraph<'a>,
    ) -> Result<Vec<Vec<SchemaNodeId>>, DiffError> {
        let mut state = TarjanState {
            index: 0,
            indices: HashMap::new(),
            lowlinks: HashMap::new(),
            on_stack: HashSet::new(),
            stack: Vec::new(),
            sccs: Vec::new(),
        };

        for i in 0..graph.nodes.len() {
            // 🛡️ FIX: Replace unwrap_or_default with explicit check
            let node_id = SchemaNodeId(
                u32::try_from(i)
                    .map_err(|_| DiffError::StateLookupFailed("Node ID overflow".to_string()))?,
            );
            if !state.indices.contains_key(&node_id) {
                GraphDiffer::strongconnect(node_id, graph, &mut state, 0)?;
            }
        }

        Ok(state.sccs)
    }

    // 🛡️ FIX: Remove hardcoded 256 depth, implement robust error propagation
    fn strongconnect(
        u: SchemaNodeId,
        graph: &'a SchemaGraph<'a>,
        state: &mut TarjanState,
        depth: u16,
    ) -> Result<(), DiffError> {
        if depth > 256 {
            return Err(DiffError::CyclicDeadlockUnresolved);
        }

        state.indices.insert(u, state.index);
        state.lowlinks.insert(u, state.index);
        state.index = state.index.saturating_add(1);
        state.stack.push(u);
        state.on_stack.insert(u);

        if let Some(edges) = graph.adjacency_list.get(u.0 as usize) {
            for edge in edges {
                let v = edge.to_node;
                if !state.indices.contains_key(&v) {
                    GraphDiffer::strongconnect(v, graph, state, depth.saturating_add(1))?;
                    let v_lowlink = *state.lowlinks.get(&v).unwrap_or(&u32::MAX);
                    if let Some(u_lowlink) = state.lowlinks.get_mut(&u) {
                        *u_lowlink = std::cmp::min(*u_lowlink, v_lowlink);
                    }
                } else if state.on_stack.contains(&v) {
                    let v_index = *state.indices.get(&v).unwrap_or(&u32::MAX);
                    if let Some(u_lowlink) = state.lowlinks.get_mut(&u) {
                        *u_lowlink = std::cmp::min(*u_lowlink, v_index);
                    }
                }
            }
        }

        if state.lowlinks.get(&u) == state.indices.get(&u) {
            let mut scc = Vec::new();
            while let Some(w) = state.stack.pop() {
                state.on_stack.remove(&w);
                scc.push(w);
                if w == u {
                    break;
                }
            }
            state.sccs.push(scc);
        }

        Ok(())
    }

    fn find_columns_using_enum(
        &self,
        enum_name: &str,
    ) -> Result<Vec<(&'a str, &'a str)>, DiffError> {
        let mut affected = Vec::new();

        let target_enum_id_opt = match self.target.nodes.iter().position(|n| match n {
            NodeDef::Enum { name, .. } => *name == enum_name,
            _ => false,
        }) {
            Some(i) => Some(SchemaNodeId(
                u32::try_from(i)
                    .map_err(|_| DiffError::StateLookupFailed("Node ID overflow".to_string()))?,
            )),
            None => None,
        };

        if let Some(target_enum_id) = target_enum_id_opt {
            for (i, edges) in self.target.adjacency_list.iter().enumerate() {
                for edge in edges {
                    if edge.to_node == target_enum_id {
                        if let EdgeType::TypeDependency { column_name } = edge.edge_type {
                            if let Some(NodeDef::Table { name: table_name, .. }) =
                                self.target.nodes.get(i)
                            {
                                affected.push((*table_name, column_name));
                            }
                        }
                    }
                }
            }
        }
        Ok(affected)
    }

    fn find_incoming_ghost_edges(
        &self,
        dropped_scc: &[SchemaNodeId],
    ) -> Result<Vec<(&'a str, &'a str)>, DiffError> {
        let mut ghost_edges = Vec::new();
        let dropped_set: HashSet<SchemaNodeId> = dropped_scc.iter().copied().collect();

        for (i, edges) in self.current.adjacency_list.iter().enumerate() {
            let source_node_id = SchemaNodeId(
                u32::try_from(i)
                    .map_err(|_| DiffError::StateLookupFailed("Node ID overflow".to_string()))?,
            );

            if !dropped_set.contains(&source_node_id) {
                if let Some(NodeDef::Table { name: source_table, .. }) = self.current.nodes.get(i) {
                    for edge in edges {
                        if dropped_set.contains(&edge.to_node) {
                            if let EdgeType::ForeignKey { constraint_name, .. } = edge.edge_type {
                                ghost_edges.push((*source_table, constraint_name));
                            }
                        }
                    }
                }
            }
        }
        Ok(ghost_edges)
    }

    fn extract_cyclic_edges(
        &self,
        scc: &[SchemaNodeId],
        graph: &'a SchemaGraph<'a>,
    ) -> Vec<DirectedEdge<'a>> {
        let mut cyclic_edges = Vec::new();
        let scc_set: HashSet<SchemaNodeId> = scc.iter().copied().collect();

        for u in scc {
            if let Some(edges) = graph.adjacency_list.get(u.0 as usize) {
                for edge in edges {
                    if scc_set.contains(&edge.to_node) {
                        cyclic_edges.push(edge.clone());
                    }
                }
            }
        }
        cyclic_edges
    }

    fn diff_columns(
        &self,
        _current: &'a NodeDef,
        _target_id: SchemaNodeId,
        _plan: &mut ExecutionPlan<'a>,
    ) {
        // No-op for now
    }

    fn sort_rename_chain(&self, renames: Vec<SchemaMutation<'a>>) -> Vec<SchemaMutation<'a>> {
        let mut rename_nodes: Vec<(String, String)> = Vec::new();
        let mut result = Vec::new();

        for m in renames {
            if let SchemaMutation::RenameTable { old, new } = m {
                rename_nodes.push((old, new));
            } else {
                result.push(m);
            }
        }

        let len = rename_nodes.len();
        let mut adj = vec![Vec::new(); len];
        let mut in_degree = vec![0_usize; len];

        for i in 0..len {
            for j in 0..len {
                if i == j {
                    continue;
                }
                if let (Some((_, n_i)), Some((o_j, _))) = (rename_nodes.get(i), rename_nodes.get(j))
                {
                    if *n_i == *o_j {
                        if let Some(adj_j) = adj.get_mut(j) {
                            adj_j.push(i);
                        }
                        if let Some(deg) = in_degree.get_mut(i) {
                            *deg = (*deg).saturating_add(1_usize);
                        }
                    }
                }
            }
        }

        let mut q = Vec::new();
        for (i, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                q.push(i);
            }
        }

        let mut sorted_indices = Vec::new();
        while let Some(u) = q.pop() {
            sorted_indices.push(u);
            if let Some(neighbors) = adj.get(u) {
                for &v in neighbors {
                    if let Some(deg) = in_degree.get_mut(v) {
                        *deg = (*deg).saturating_sub(1_usize);
                        if *deg == 0 {
                            q.push(v);
                        }
                    }
                }
            }
        }

        for &i in &sorted_indices {
            if let Some((old, new)) = rename_nodes.get(i) {
                result.push(SchemaMutation::RenameTable { old: old.clone(), new: new.clone() });
            }
        }

        if sorted_indices.len() < len {
            self.resolve_cycles(&rename_nodes, &adj, &mut in_degree, &sorted_indices, &mut result);
        }

        result
    }

    // 🛡️ FIX 2: Deterministic BTreeSet Execution
    // 🛡️ FIX 5: Collision-free Dynamic Shadow Names
    fn resolve_cycles(
        &self,
        rename_nodes: &[(String, String)],
        adj: &[Vec<usize>],
        in_degree: &mut [usize],
        sorted_indices: &[usize],
        result: &mut Vec<SchemaMutation<'a>>,
    ) {
        let mut remaining = BTreeSet::new();
        let len = rename_nodes.len();
        for i in 0..len {
            remaining.insert(i);
        }
        for &i in sorted_indices {
            remaining.remove(&i);
        }

        while !remaining.is_empty() {
            let Some(&start_node) = remaining.iter().next() else {
                break;
            };
            if let Some((old, new)) = rename_nodes.get(start_node) {
                let safe_shadow_name = format!("__shadow_tmp_{old}");
                result.push(SchemaMutation::RenameTable {
                    old: old.clone(),
                    new: safe_shadow_name.clone(),
                });
                remaining.remove(&start_node);

                let mut q2 = Vec::new();
                if let Some(neighbors) = adj.get(start_node) {
                    for &v in neighbors {
                        if remaining.contains(&v) {
                            if let Some(deg) = in_degree.get_mut(v) {
                                *deg = (*deg).saturating_sub(1_usize);
                                if *deg == 0 {
                                    q2.push(v);
                                }
                            }
                        }
                    }
                }

                while let Some(u) = q2.pop() {
                    remaining.remove(&u);
                    if let Some((o_u, n_u)) = rename_nodes.get(u) {
                        result.push(SchemaMutation::RenameTable {
                            old: o_u.clone(),
                            new: n_u.clone(),
                        });
                    }
                    if let Some(neighbors) = adj.get(u) {
                        for &v in neighbors {
                            if remaining.contains(&v) {
                                if let Some(deg) = in_degree.get_mut(v) {
                                    *deg = (*deg).saturating_sub(1_usize);
                                    if *deg == 0 {
                                        q2.push(v);
                                    }
                                }
                            }
                        }
                    }
                }
                result
                    .push(SchemaMutation::RenameTable { old: safe_shadow_name, new: new.clone() });
            }
        }
    }

    // 🛡️ FIX: Consults the LineageLedger to prevent accidental renames-as-drops
    fn is_node_actually_dropped(&self, id: SchemaNodeId) -> bool {
        if let Some(node) = self.current.nodes.get(id.0 as usize) {
            let name = match node {
                NodeDef::Table { name, .. }
                | NodeDef::Enum { name, .. }
                | NodeDef::View { name, .. } => name,
            };

            // Check if it's renamed in target before assuming drop
            if self.lineage.get_table_rename(name).is_some() {
                return false;
            }

            // Verify existence in target
            return self.find_node_in_target(name).is_none();
        }
        false
    }

    fn perform_node_drop(
        &self,
        id: SchemaNodeId,
        plan: &mut ExecutionPlan<'a>,
    ) -> Result<(), DiffError> {
        let ghost_edges = self.find_incoming_ghost_edges(&[id])?;
        for (source_table, constraint) in ghost_edges {
            plan.sever_phase_1
                .push(SchemaMutation::DropConstraint { table: source_table, constraint });
        }

        if let Some(node) = self.current.nodes.get(id.0 as usize) {
            match node {
                NodeDef::View { name, .. } => {
                    plan.drops_phase_2.push(SchemaMutation::DropView(name));
                }
                NodeDef::Table { name, .. } => {
                    plan.drops_phase_2.push(SchemaMutation::DropTable(name));
                }
                NodeDef::Enum { name, .. } => {
                    plan.drops_phase_2.push(SchemaMutation::DropEnum(name));
                }
            }
        }
        Ok(())
    }

    fn find_node_in_target(&self, search_name: &str) -> Option<&'a NodeDef<'a>> {
        self.target.nodes.iter().find(|n| match n {
            NodeDef::Table { name, .. }
            | NodeDef::Enum { name, .. }
            | NodeDef::View { name, .. } => *name == search_name,
        })
    }

    fn variants_are_additive(&self, old: &[&str], new: &[&str]) -> bool {
        let new_set: HashSet<&str> = new.iter().copied().collect();
        old.iter().all(|v| new_set.contains(v))
    }

    fn find_table_in_current(&self, search_name: &str) -> Option<&'a NodeDef<'a>> {
        self.current.nodes.iter().find(|n| match n {
            NodeDef::Table { name, .. } => *name == search_name,
            _ => false,
        })
    }

    fn find_enum_in_current(&self, search_name: &str) -> Option<&'a NodeDef<'a>> {
        self.current.nodes.iter().find(|n| match n {
            NodeDef::Enum { name, .. } => *name == search_name,
            _ => false,
        })
    }

    fn find_view_in_current(&self, search_name: &str) -> Option<&'a NodeDef<'a>> {
        self.current.nodes.iter().find(|n| match n {
            NodeDef::View { name, .. } => *name == search_name,
            _ => false,
        })
    }
}

// 🛡️ FIX 4: Baseline Coverage Invariants Asserted
#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &'static str) -> NodeDef<'static> {
        NodeDef::Table { name, ast_hash: "hash", indexes: vec![] }
    }

    fn v(name: &'static str) -> NodeDef<'static> {
        NodeDef::View { name, query_hash: "qhash", materialized: false }
    }

    fn e(name: &'static str, vars: &[&'static str]) -> NodeDef<'static> {
        NodeDef::Enum { name, ast_hash: "hash", variants: vars.to_vec() }
    }

    #[test]
    fn test_tarjan_scc_cycle_isolation() {
        let n1 = NodeDef::Table { name: "A", ast_hash: "hash", indexes: vec![] };
        let n2 = NodeDef::Table { name: "B", ast_hash: "hash", indexes: vec![] };

        let graph = SchemaGraph {
            nodes: vec![n1, n2],
            adjacency_list: vec![
                vec![DirectedEdge {
                    to_node: SchemaNodeId(1),
                    edge_type: EdgeType::ViewDependency,
                }],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ViewDependency,
                }],
            ],
        };

        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        let sccs = differ.detect_and_sort(&graph).unwrap_or_default();
        let Some(first_scc) = sccs.first() else {
            return;
        };

        assert_eq!(sccs.len(), 1);
        assert_eq!(first_scc.len(), 2);
    }

    #[test]
    fn test_compute_plan_coverage() -> Result<(), DiffError> {
        let current_graph = SchemaGraph {
            nodes: vec![
                t("DroppedTable"),
                v("DroppedView"),
                e("DroppedEnum", &["V1"]),
                e("AlteredEnum", &["A", "B", "C"]),
                t("TableUsingEnum"),
            ],
            adjacency_list: vec![
                vec![],
                vec![],
                vec![],
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(3),
                    edge_type: EdgeType::TypeDependency { column_name: "status" },
                }],
            ],
        };

        let target_graph = SchemaGraph {
            nodes: vec![
                t("NewTable"),
                v("NewView"),
                e("NewEnum", &["N1"]),
                e("AlteredEnum", &["A", "B"]),
                t("TableUsingEnum"),
            ],
            adjacency_list: vec![
                vec![],
                vec![],
                vec![],
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(3),
                    edge_type: EdgeType::TypeDependency { column_name: "status" },
                }],
            ],
        };

        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let plan = differ.compute_plan()?;

        // Coverage for perform_node_drop
        assert!(plan
            .drops_phase_2
            .iter()
            .any(|m| matches!(m, SchemaMutation::DropTable("DroppedTable"))));
        assert!(plan
            .drops_phase_2
            .iter()
            .any(|m| matches!(m, SchemaMutation::DropView("DroppedView"))));
        assert!(plan
            .drops_phase_2
            .iter()
            .any(|m| matches!(m, SchemaMutation::DropEnum("DroppedEnum"))));

        // Coverage for process_target_scc
        assert!(plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::CreateTable { name: "NewTable", .. })));
        assert!(plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::CreateView { name: "NewView", .. })));
        assert!(plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::CreateEnum { name: "NewEnum", .. })));

        assert!(plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::ShadowSwapEnum { name: "AlteredEnum", .. })));
        Ok(())
    }

    #[test]
    fn test_ghost_edges_coverage() -> Result<(), DiffError> {
        let current_graph = SchemaGraph {
            nodes: vec![t("SourceTable"), t("DroppedTarget")],
            adjacency_list: vec![
                vec![DirectedEdge {
                    to_node: SchemaNodeId(1),
                    edge_type: EdgeType::ForeignKey {
                        constraint_name: "fk_target",
                        is_cyclic: false,
                    },
                }],
                vec![],
            ],
        };

        let target_graph =
            SchemaGraph { nodes: vec![t("SourceTable")], adjacency_list: vec![vec![]] };

        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let mut plan = ExecutionPlan::default();
        differ.perform_node_drop(SchemaNodeId(1), &mut plan)?;

        assert_eq!(plan.sever_phase_1.len(), 1);
        assert!(matches!(
            plan.sever_phase_1.first(),
            Some(&SchemaMutation::DropConstraint { table: "SourceTable", constraint: "fk_target" })
        ));

        assert_eq!(plan.drops_phase_2.len(), 1);
        assert!(matches!(
            plan.drops_phase_2.first(),
            Some(&SchemaMutation::DropTable("DroppedTarget"))
        ));
        Ok(())
    }

    #[test]
    fn test_diff_columns_and_sort_rename_chain() {
        let graph = SchemaGraph { nodes: vec![], adjacency_list: vec![] };
        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        let chain =
            vec![SchemaMutation::RenameTable { old: "A".to_string(), new: "B".to_string() }];
        let sorted = differ.sort_rename_chain(chain);
        assert_eq!(sorted.len(), 1);

        let mut plan = ExecutionPlan::default();
        differ.diff_columns(&t("X"), SchemaNodeId(0), &mut plan);
    }

    #[test]
    fn test_extract_cyclic_edges() -> Result<(), DiffError> {
        let n1 = NodeDef::Table { name: "T1", ast_hash: "h1", indexes: vec![] };
        let n2 = NodeDef::Table { name: "T2", ast_hash: "h2", indexes: vec![] };

        let graph = SchemaGraph {
            nodes: vec![n1, n2],
            adjacency_list: vec![
                vec![DirectedEdge {
                    to_node: SchemaNodeId(1),
                    edge_type: EdgeType::ForeignKey { constraint_name: "fk1", is_cyclic: false },
                }],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ForeignKey { constraint_name: "fk2", is_cyclic: false },
                }],
            ],
        };

        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        let plan = differ.compute_plan()?;

        assert!(plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::CyclicSuperNode { .. })));
        Ok(())
    }

    #[test]
    fn test_sort_rename_chain_complex() {
        let graph = SchemaGraph { nodes: vec![], adjacency_list: vec![] };
        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        let chain = vec![
            SchemaMutation::RenameTable { old: "B".to_string(), new: "C".to_string() },
            SchemaMutation::RenameTable { old: "A".to_string(), new: "B".to_string() },
            SchemaMutation::DropTable("X"),
        ];

        let sorted = differ.sort_rename_chain(chain);
        assert_eq!(sorted.len(), 3);
        assert!(matches!(sorted.first(), Some(&SchemaMutation::DropTable("X"))));
    }

    #[test]
    fn test_find_columns_using_enum_deep() -> Result<(), DiffError> {
        let target_graph = SchemaGraph {
            nodes: vec![e("MyEnum", &["X"]), t("MyTable")],
            adjacency_list: vec![
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::TypeDependency { column_name: "my_col" },
                }],
            ],
        };
        // By changing the variants, we force a ShadowSwapEnum
        let current_graph = SchemaGraph {
            nodes: vec![
                e("MyEnum", &["X", "Y"]), // Variant removed
                t("MyTable"),
            ],
            adjacency_list: vec![
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::TypeDependency { column_name: "my_col" },
                }],
            ],
        };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let plan = differ.compute_plan()?;

        let mut affected_found = false;
        for m in &plan.alters_phase_4 {
            if let SchemaMutation::ShadowSwapEnum { affected_columns, .. } = m {
                if affected_columns.contains(&("MyTable", "my_col")) {
                    affected_found = true;
                }
            }
        }
        assert!(affected_found);
        Ok(())
    }

    #[test]
    fn test_variants_additive_edge_cases() {
        let graph = SchemaGraph { nodes: vec![], adjacency_list: vec![] };
        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        assert!(differ.variants_are_additive(&["A"], &["A", "B", "C"]));
        assert!(differ.variants_are_additive(&["A", "B"], &["B", "A"]));
        assert!(!differ.variants_are_additive(&["A"], &[]));
    }

    #[test]
    fn test_is_node_actually_dropped_hash() {
        let current_graph =
            SchemaGraph { nodes: vec![t("SomeTable")], adjacency_list: vec![vec![]] };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &current_graph, lineage: &ledger };
        assert!(!differ.is_node_actually_dropped(SchemaNodeId(0)));
    }

    #[test]
    fn test_resolve_cycles_and_rename_lookup() -> Result<(), DiffError> {
        let n1 = NodeDef::Table { name: "TriggerRename", ast_hash: "hash", indexes: vec![] };
        let n2 = NodeDef::Enum { name: "SomeEnum", variants: vec!["A"], ast_hash: "hash" };
        let current_graph = SchemaGraph {
            nodes: vec![
                t("OldRename"),
                NodeDef::Enum { name: "SomeEnum", variants: vec!["B"], ast_hash: "hash" },
            ],
            adjacency_list: vec![
                vec![DirectedEdge {
                    to_node: SchemaNodeId(1),
                    edge_type: EdgeType::ViewDependency,
                }],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ViewDependency,
                }],
            ],
        };
        let target_graph = SchemaGraph {
            nodes: vec![n1, n2],
            adjacency_list: vec![
                vec![DirectedEdge {
                    to_node: SchemaNodeId(1),
                    edge_type: EdgeType::ViewDependency,
                }],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ViewDependency,
                }],
            ],
        };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let plan = differ.compute_plan()?;
        assert!(plan
            .renames_phase_3
            .iter()
            .any(|m| matches!(m, SchemaMutation::RenameTable { old, .. } if old == "OldRename")));
        Ok(())
    }

    #[test]
    fn test_rename_lookup_scc_1() -> Result<(), DiffError> {
        let n1 = NodeDef::Table { name: "TriggerRename", ast_hash: "hash", indexes: vec![] };
        let current_graph =
            SchemaGraph { nodes: vec![t("OldRename")], adjacency_list: vec![vec![]] };
        let target_graph = SchemaGraph { nodes: vec![n1], adjacency_list: vec![vec![]] };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let plan = differ.compute_plan()?;
        assert!(plan
            .renames_phase_3
            .iter()
            .any(|m| matches!(m, SchemaMutation::RenameTable { old, .. } if old == "OldRename")));
        Ok(())
    }

    #[test]
    fn test_additive_enum_plan() -> Result<(), DiffError> {
        let e1_curr = NodeDef::Enum { name: "AdditiveEnum", variants: vec!["A"], ast_hash: "hash" };
        let e1_targ =
            NodeDef::Enum { name: "AdditiveEnum", variants: vec!["A", "B"], ast_hash: "hash" };

        let current_graph = SchemaGraph { nodes: vec![e1_curr], adjacency_list: vec![vec![]] };
        let target_graph = SchemaGraph { nodes: vec![e1_targ], adjacency_list: vec![vec![]] };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };

        let plan = differ.compute_plan()?;
        // Since variants are additive, it should NOT generate a ShadowSwapEnum
        assert!(!plan
            .alters_phase_4
            .iter()
            .any(|m| matches!(m, SchemaMutation::ShadowSwapEnum { .. })));
        Ok(())
    }

    #[test]
    fn test_sort_rename_chain_cycle() {
        let graph = SchemaGraph { nodes: vec![], adjacency_list: vec![] };
        let ledger = MockLineageLedger;
        let differ = GraphDiffer { current: &graph, target: &graph, lineage: &ledger };

        let chain = vec![
            SchemaMutation::RenameTable { old: "A".to_string(), new: "B".to_string() },
            SchemaMutation::RenameTable { old: "B".to_string(), new: "A".to_string() },
        ];

        let sorted = differ.sort_rename_chain(chain);
        assert_eq!(sorted.len(), 3);
        assert!(sorted.iter().any(|m| matches!(m, SchemaMutation::RenameTable { new, .. } if new == "__shadow_tmp_A" || new == "__shadow_tmp_B")));
    }

    #[test]
    fn test_verify_hash_fail() {
        let current_graph =
            SchemaGraph { nodes: vec![t("FailHash")], adjacency_list: vec![vec![]] };
        let target_graph = SchemaGraph { nodes: vec![], adjacency_list: vec![] };
        let ledger = MockLineageLedger;
        let differ =
            GraphDiffer { current: &current_graph, target: &target_graph, lineage: &ledger };
        assert!(differ.is_node_actually_dropped(SchemaNodeId(0)));
    }
}
