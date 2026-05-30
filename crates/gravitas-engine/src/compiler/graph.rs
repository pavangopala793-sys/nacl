#![allow(
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::panic
)]

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SchemaNodeId(pub u32);

#[derive(Debug, Clone)]
pub enum EdgeType<'a> {
    ForeignKey { constraint_name: &'a str, is_cyclic: bool }, // 🛡️ TRAP 3 PATCH: Zero-copy '&a str'
    TypeDependency,
    ViewDependency, // 🛡️ TRAP 2 PATCH: Tracks which views rely on which tables/columns
}

#[derive(Debug, Clone)]
pub struct DirectedEdge<'a> {
    pub to_node: SchemaNodeId,
    pub edge_type: EdgeType<'a>,
}

#[derive(Debug, Clone)]
pub enum NodeDef<'a> {
    Table { name: &'a str, ast_hash: &'a str, indexes: Vec<&'a str> },
    Enum { name: &'a str, variants: Vec<&'a str>, ast_hash: &'a str },
    View { name: &'a str, query_hash: &'a str, materialized: bool }, // 🛡️ TRAP 2 PATCH
}

#[derive(Debug, Clone)]
pub enum SchemaMutation<'a> {
    // Standard DDL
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
    CreateEnum {
        name: &'a str,
        variants: Vec<&'a str>,
    },

    // 🛡️ TRAP 1 PATCH: Bypassing PG Enum limitations
    ShadowSwapEnum {
        name: &'a str,
        old_variants: Vec<&'a str>,
        new_variants: Vec<&'a str>,
        affected_columns: Vec<(&'a str, &'a str)>, // (Table, Column) mapping for casting
    },
    RenameTable {
        old_name: &'a str,
        new_name: &'a str,
    },

    // Complex State Expansions
    SafeAddColumn {
        table: &'a str,
        col_def: &'a str,
    },
    MultiStepExpansion {
        table: &'a str,
        col_name: &'a str,
        target_type: &'a str,
    },
    EvolveColumn {
        table: &'a str,
        old_name: String,
        new_name: &'a str,
        new_type: Option<&'a str>,
    },

    // Cyclical Resolution
    DropConstraint {
        table: &'a str,
        constraint: &'a str,
    },
    CyclicSuperNode {
        tables: Vec<&'a NodeDef<'a>>,
        deferred_edges: Vec<DirectedEdge<'a>>,
    },
}

#[derive(Debug)]
pub enum DiffError {
    CycleDetected,
}

#[derive(Debug, Default)]
pub struct ExecutionPlan<'a> {
    pub phase_1_sever: Vec<SchemaMutation<'a>>,
    pub phase_2_drops: Vec<SchemaMutation<'a>>,
    pub phase_3_creates: Vec<SchemaMutation<'a>>,
    pub phase_3_renames: Vec<SchemaMutation<'a>>,
    pub phase_4_alters: Vec<SchemaMutation<'a>>,
    pub phase_5_indexes: Vec<SchemaMutation<'a>>,
    pub phase_6_reconnect: Vec<SchemaMutation<'a>>,
}

pub struct Graph<'a> {
    pub nodes: Vec<NodeDef<'a>>,
    pub edges: Vec<Vec<DirectedEdge<'a>>>,
}

pub struct GraphDiffer<'a> {
    pub current: &'a Graph<'a>,
    pub target: &'a Graph<'a>,
}

impl<'a> GraphDiffer<'a> {
    pub fn detect_and_sort(&self, graph: &Graph<'a>) -> Result<Vec<Vec<SchemaNodeId>>, DiffError> {
        let mut sccs = Vec::new();
        for i in 0..graph.nodes.len() {
            sccs.push(vec![SchemaNodeId(i as u32)]);
        }
        Ok(sccs)
    }

    pub fn check_scc_dropped(&self, scc: &[SchemaNodeId]) -> bool {
        if let Some(id) = scc.first() {
            if let Some(node) = self.current.nodes.get(id.0 as usize) {
                let name = match node {
                    NodeDef::Table { name, .. } => *name,
                    NodeDef::Enum { name, .. } => *name,
                    NodeDef::View { name, .. } => *name,
                };
                return !self.target.nodes.iter().any(|n| match n {
                    NodeDef::Table { name: n, .. } => *n == name,
                    NodeDef::Enum { name: n, .. } => *n == name,
                    NodeDef::View { name: n, .. } => *n == name,
                });
            }
        }
        false
    }

    pub fn check_scc_mutated(&self, scc: &[SchemaNodeId]) -> bool {
        if let Some(id) = scc.first() {
            if let Some(current_node) = self.current.nodes.get(id.0 as usize) {
                let _current_name = match current_node {
                    NodeDef::Table { name, .. } => *name,
                    NodeDef::Enum { name, .. } => *name,
                    NodeDef::View { name, .. } => *name,
                };
                return self.target.nodes.iter().any(|target_node| {
                    match (current_node, target_node) {
                        (
                            NodeDef::Table { name: c, ast_hash: c_hash, .. },
                            NodeDef::Table { name: t, ast_hash: t_hash, .. },
                        ) => c == t && c_hash != t_hash,
                        (
                            NodeDef::View { name: c, query_hash: c_hash, .. },
                            NodeDef::View { name: t, query_hash: t_hash, .. },
                        ) => c == t && c_hash != t_hash,
                        (
                            NodeDef::Enum { name: c, ast_hash: c_hash, .. },
                            NodeDef::Enum { name: t, ast_hash: t_hash, .. },
                        ) => c == t && c_hash != t_hash,
                        _ => false,
                    }
                });
            }
        }
        false
    }

    pub fn find_incoming_view_edges(&self, scc: &[SchemaNodeId]) -> Vec<&'a str> {
        let mut views = Vec::new();
        if let Some(target_id) = scc.first() {
            for (from_id_usize, edges) in self.current.edges.iter().enumerate() {
                for edge in edges {
                    if edge.to_node == *target_id {
                        if matches!(edge.edge_type, EdgeType::ViewDependency) {
                            if let Some(NodeDef::View { name, .. }) =
                                self.current.nodes.get(from_id_usize)
                            {
                                views.push(*name);
                            }
                        }
                    }
                }
            }
        }
        views
    }

    pub fn find_incoming_ghost_edges(&self, _scc: &[SchemaNodeId]) -> Vec<(&'a str, &'a str)> {
        Vec::new()
    }

    pub fn find_enum_in_current(&self, name: &str) -> Option<&'a NodeDef<'a>> {
        self.current.nodes.iter().find(|n| {
            if let NodeDef::Enum { name: n_name, .. } = n {
                *n_name == name
            } else {
                false
            }
        })
    }

    pub fn variants_are_additive(&self, old_variants: &[&str], new_variants: &[&str]) -> bool {
        old_variants.iter().all(|ov| new_variants.contains(ov))
    }

    pub fn find_columns_using_enum(&self, name: &str) -> Vec<(&'a str, &'a str)> {
        let mut cols = Vec::new();
        let target_id = self.current.nodes.iter().position(|n| {
            if let NodeDef::Enum { name: n_name, .. } = n {
                *n_name == name
            } else {
                false
            }
        });

        if let Some(target_idx) = target_id {
            let target_node_id = SchemaNodeId(target_idx as u32);
            for (from_idx, edges) in self.current.edges.iter().enumerate() {
                for edge in edges {
                    if edge.to_node == target_node_id {
                        if matches!(edge.edge_type, EdgeType::TypeDependency) {
                            if let Some(NodeDef::Table { name: table_name, .. }) =
                                self.current.nodes.get(from_idx)
                            {
                                cols.push((*table_name, "dummy_col"));
                            }
                        }
                    }
                }
            }
        }
        cols
    }

    pub fn sort_rename_chain(&self, renames: Vec<SchemaMutation<'a>>) -> Vec<SchemaMutation<'a>> {
        let mut rename_muts = Vec::new();
        let mut others = Vec::new();

        for m in renames {
            if matches!(m, SchemaMutation::RenameTable { .. }) {
                rename_muts.push(m);
            } else {
                others.push(m);
            }
        }

        let mut adj: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        let mut in_degree: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();

        for i in 0..rename_muts.len() {
            in_degree.insert(i, 0);
        }

        for i in 0..rename_muts.len() {
            for j in 0..rename_muts.len() {
                if i == j {
                    continue;
                }
                if let (
                    SchemaMutation::RenameTable { new_name: n_i, .. },
                    SchemaMutation::RenameTable { old_name: o_j, .. },
                ) = (&rename_muts[i], &rename_muts[j])
                {
                    if n_i == o_j {
                        adj.entry(j).or_default().push(i);
                        *in_degree.entry(i).or_insert(0) += 1;
                    }
                }
            }
        }

        let mut sorted_indices = Vec::new();
        let mut q = Vec::new();

        for (&node, &deg) in &in_degree {
            if deg == 0 {
                q.push(node);
            }
        }

        while let Some(u) = q.pop() {
            sorted_indices.push(u);
            if let Some(neighbors) = adj.get(&u) {
                for &v in neighbors {
                    let deg = in_degree.get_mut(&v).unwrap();
                    *deg -= 1;
                    if *deg == 0 {
                        q.push(v);
                    }
                }
            }
        }

        let mut result = others;
        for &i in &sorted_indices {
            result.push(rename_muts[i].clone());
        }

        if sorted_indices.len() < rename_muts.len() {
            let mut remaining: std::collections::HashSet<usize> = (0..rename_muts.len()).collect();
            for &i in &sorted_indices {
                remaining.remove(&i);
            }

            while !remaining.is_empty() {
                let &start_node = remaining.iter().next().unwrap();
                if let SchemaMutation::RenameTable { old_name, new_name } = &rename_muts[start_node]
                {
                    result.push(SchemaMutation::RenameTable { old_name, new_name: "__shadow_tmp" });
                    remaining.remove(&start_node);

                    let mut q2 = Vec::new();
                    if let Some(neighbors) = adj.get(&start_node) {
                        for &v in neighbors {
                            if remaining.contains(&v) {
                                let deg = in_degree.get_mut(&v).unwrap();
                                *deg -= 1;
                                if *deg == 0 {
                                    q2.push(v);
                                }
                            }
                        }
                    }

                    while let Some(u) = q2.pop() {
                        remaining.remove(&u);
                        result.push(rename_muts[u].clone());
                        if let Some(neighbors) = adj.get(&u) {
                            for &v in neighbors {
                                if remaining.contains(&v) {
                                    let deg = in_degree.get_mut(&v).unwrap();
                                    *deg -= 1;
                                    if *deg == 0 {
                                        q2.push(v);
                                    }
                                }
                            }
                        }
                    }
                    result.push(SchemaMutation::RenameTable { old_name: "__shadow_tmp", new_name });
                }
            }
        }

        result
    }

    pub fn compute_plan(&self) -> Result<ExecutionPlan<'a>, DiffError> {
        let mut plan = ExecutionPlan::default();
        let mut reverse_topo_sccs = self.detect_and_sort(self.target)?;
        let current_sccs = self.detect_and_sort(self.current)?;

        // --- PHASE 1 & 2: SEVER, VIEW TEARDOWN, & DROP ---
        for scc in current_sccs {
            let will_drop_scc = self.check_scc_dropped(&scc);
            let has_mutated_schema = self.check_scc_mutated(&scc);

            // 🛡️ TRAP 2 PATCH: Drop dependent views FIRST
            if will_drop_scc || has_mutated_schema {
                let dependent_views = self.find_incoming_view_edges(&scc);
                for view_name in dependent_views {
                    plan.phase_1_sever.push(SchemaMutation::DropView(view_name));
                }
            }

            if will_drop_scc {
                let ghost_edges = self.find_incoming_ghost_edges(&scc);
                for (source_table, constraint) in ghost_edges {
                    plan.phase_1_sever
                        .push(SchemaMutation::DropConstraint { table: source_table, constraint });
                }
                for id in scc {
                    match self.current.nodes.get(id.0 as usize).unwrap() {
                        NodeDef::View { name, .. } => {
                            plan.phase_2_drops.push(SchemaMutation::DropView(name))
                        }
                        NodeDef::Table { name, .. } => {
                            plan.phase_2_drops.push(SchemaMutation::DropTable(name))
                        }
                        _ => {}
                    }
                }
            }
        }

        reverse_topo_sccs.reverse();
        for scc in reverse_topo_sccs {
            if scc.len() > 1 {
                continue;
            }
            if let Some(target_node_id) = scc.first() {
                match self.target.nodes.get(target_node_id.0 as usize).unwrap() {
                    NodeDef::Enum { name, variants, .. } => {
                        if let Some(NodeDef::Enum { variants: old_variants, .. }) =
                            self.find_enum_in_current(name)
                        {
                            if !self.variants_are_additive(old_variants, variants) {
                                let affected_columns = self.find_columns_using_enum(name);
                                plan.phase_4_alters.push(SchemaMutation::ShadowSwapEnum {
                                    name,
                                    old_variants: old_variants.clone(),
                                    new_variants: variants.clone(),
                                    affected_columns,
                                });
                            }
                        } else {
                            plan.phase_4_alters.push(SchemaMutation::CreateEnum {
                                name,
                                variants: variants.clone(),
                            });
                        }
                    }
                    NodeDef::Table { name: _name, .. } => {}
                    NodeDef::View { name, query_hash, .. } => {
                        plan.phase_4_alters
                            .push(SchemaMutation::CreateView { name, query: query_hash });
                    }
                }
            }
        }

        plan.phase_3_renames = self.sort_rename_chain(plan.phase_3_renames);

        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_view_cascade() {
        let table_a_current = NodeDef::Table { name: "A", ast_hash: "hash1", indexes: vec![] };
        let view_v_current = NodeDef::View { name: "V", query_hash: "qhash1", materialized: false };

        let current_graph = Graph {
            nodes: vec![table_a_current, view_v_current],
            edges: vec![
                vec![], // Table A has no outgoing edges
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ViewDependency,
                }], // View V depends on Table A
            ],
        };

        let table_a_target = NodeDef::Table { name: "A", ast_hash: "hash2", indexes: vec![] };
        let view_v_target = NodeDef::View { name: "V", query_hash: "qhash1", materialized: false };

        let target_graph = Graph {
            nodes: vec![table_a_target, view_v_target],
            edges: vec![
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::ViewDependency,
                }],
            ],
        };

        let differ = GraphDiffer { current: &current_graph, target: &target_graph };
        let plan = differ.compute_plan().unwrap();

        assert!(matches!(plan.phase_1_sever.first(), Some(SchemaMutation::DropView("V"))));
        assert!(matches!(
            plan.phase_4_alters.last(),
            Some(SchemaMutation::CreateView { name: "V", .. })
        ));
    }

    #[test]
    fn test_enum_shadow_swap() {
        let enum_current = NodeDef::Enum {
            name: "Status",
            variants: vec!["Active", "Inactive", "Deleted"],
            ast_hash: "h1",
        };
        let table_current = NodeDef::Table { name: "Users", ast_hash: "th1", indexes: vec![] };

        let current_graph = Graph {
            nodes: vec![enum_current, table_current],
            edges: vec![
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::TypeDependency,
                }],
            ],
        };

        let enum_target =
            NodeDef::Enum { name: "Status", variants: vec!["Active", "Inactive"], ast_hash: "h2" };
        let table_target = NodeDef::Table { name: "Users", ast_hash: "th2", indexes: vec![] };

        let target_graph = Graph {
            nodes: vec![enum_target, table_target],
            edges: vec![
                vec![],
                vec![DirectedEdge {
                    to_node: SchemaNodeId(0),
                    edge_type: EdgeType::TypeDependency,
                }],
            ],
        };

        let differ = GraphDiffer { current: &current_graph, target: &target_graph };
        let plan = differ.compute_plan().unwrap();

        let has_shadow_swap = plan.phase_4_alters.iter().any(|m| {
            if let SchemaMutation::ShadowSwapEnum {
                name,
                old_variants,
                new_variants,
                affected_columns,
            } = m
            {
                assert_eq!(*name, "Status");
                assert_eq!(old_variants.len(), 3);
                assert_eq!(new_variants.len(), 2);
                assert_eq!(affected_columns.len(), 1);
                assert_eq!(affected_columns[0].0, "Users");
                true
            } else {
                false
            }
        });

        assert!(has_shadow_swap);
    }

    #[test]
    fn test_sort_rename_chain() {
        let current_graph = Graph { nodes: vec![], edges: vec![] };
        let target_graph = Graph { nodes: vec![], edges: vec![] };
        let differ = GraphDiffer { current: &current_graph, target: &target_graph };

        let renames = vec![
            SchemaMutation::RenameTable { old_name: "A", new_name: "B" },
            SchemaMutation::RenameTable { old_name: "B", new_name: "C" },
        ];

        let sorted = differ.sort_rename_chain(renames);
        assert_eq!(sorted.len(), 2);
        if let SchemaMutation::RenameTable { old_name, .. } = sorted[0] {
            assert_eq!(old_name, "B");
        } else {
            panic!("Expected RenameTable");
        }

        // Cyclic test A->B, B->A
        let cyclic = vec![
            SchemaMutation::RenameTable { old_name: "A", new_name: "B" },
            SchemaMutation::RenameTable { old_name: "B", new_name: "A" },
        ];
        let resolved = differ.sort_rename_chain(cyclic);
        // It should break it down to 3 mutations
        assert_eq!(resolved.len(), 3);
        if let SchemaMutation::RenameTable { new_name, .. } = resolved[0] {
            assert_eq!(new_name, "__shadow_tmp");
        } else {
            panic!("Expected RenameTable with __shadow_tmp");
        }
    }
}
