# Codebase: File Purposes & Structural Map

This document lists the exact **purpose** of every file in the **gravitan** workspace, followed by an **architectural overview map** compiled from the **GitNexus** and **Madar** code intelligence graphs.

*Generated automatically on: 5/28/2026*

---

## 📂 Part 1: File Purposes & Descriptions

### 📂 .cargo
- **[audit.toml](file:///home/pavan/Documents/gravitan/.cargo/audit.toml)**
  - *Path*: `.cargo/audit.toml`
  - *Purpose*: Source code/configuration file.

### 📂 .claude
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-cli/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-cli/SKILL.md`
  - *Purpose*: GitNexus CLI Commands Commands analyze — Build or refresh the index
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-debugging/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-debugging/SKILL.md`
  - *Purpose*: Debugging with GitNexus When to Use
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-exploring/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-exploring/SKILL.md`
  - *Purpose*: Exploring Codebases with GitNexus When to Use
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-guide/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-guide/SKILL.md`
  - *Purpose*: GitNexus Guide Always Start Here
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-impact-analysis/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-impact-analysis/SKILL.md`
  - *Purpose*: Impact Analysis with GitNexus When to Use
- **[SKILL.md](file:///home/pavan/Documents/gravitan/.claude/skills/gitnexus/gitnexus-refactoring/SKILL.md)**
  - *Path*: `.claude/skills/gitnexus/gitnexus-refactoring/SKILL.md`
  - *Purpose*: Refactoring with GitNexus When to Use

### 📂 .github/workflows
- **[ai_commentor.yml](file:///home/pavan/Documents/gravitan/.github/workflows/ai_commentor.yml)**
  - *Path*: `.github/workflows/ai_commentor.yml`
  - *Purpose*: AI Architect Commentor - runs on PRs to provide asynchronous architectural code review via Vertex AI using the knowledge graph.
- **[ci.yml](file:///home/pavan/Documents/gravitan/.github/workflows/ci.yml)**
  - *Path*: `.github/workflows/ci.yml`
  - *Purpose*: Continuous Integration - base workflows for building and testing.
- **[nightly-fuzz.yml](file:///home/pavan/Documents/gravitan/.github/workflows/nightly-fuzz.yml)**
  - *Path*: `.github/workflows/nightly-fuzz.yml`
  - *Purpose*: Nightly Fuzzing - runs cargo fuzz targets on the nightly Rust toolchain.
- **[quality-gate.yml](file:///home/pavan/Documents/gravitan/.github/workflows/quality-gate.yml)**
  - *Path*: `.github/workflows/quality-gate.yml`
  - *Purpose*: Enterprise Quality Gate - runs fmt, clippy hard lints, tests, and security audits via rustsec.
- **[uac.yml](file:///home/pavan/Documents/gravitan/.github/workflows/uac.yml)**
  - *Path*: `.github/workflows/uac.yml`
  - *Purpose*: User Acceptance Crypt (UAC) - verifies deterministic DAG compilation and executes E2E CLI idempotency simulations.

### 📂 Root Configurations
- **[AGENTS.md](file:///home/pavan/Documents/gravitan/AGENTS.md)**
  - *Path*: `AGENTS.md`
  - *Purpose*: GitNexus — Code Intelligence Always Do
- **[CLAUDE.md](file:///home/pavan/Documents/gravitan/CLAUDE.md)**
  - *Path*: `CLAUDE.md`
  - *Purpose*: GitNexus — Code Intelligence Always Do
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/Cargo.toml)**
  - *Path*: `Cargo.toml`
  - *Purpose*: Defines the package/workspace dependency manifest and metadata.
- **[README.md](file:///home/pavan/Documents/gravitan/README.md)**
  - *Path*: `README.md`
  - *Purpose*: Gravitan
- **[clippy.toml](file:///home/pavan/Documents/gravitan/clippy.toml)**
  - *Path*: `clippy.toml`
  - *Purpose*: clippy.toml - Workspace Lint Configuration Specific clippy lints are configured and denied in the workspace Cargo.toml under [workspace.lints.clippy]. This file is used to configure settings for those lints.
- **[create-feature](file:///home/pavan/Documents/gravitan/create-feature)**
  - *Path*: `create-feature`
  - *Purpose*: !/bin/bash Try to extract from the command name itself if called via a symlink
- **[deny.toml](file:///home/pavan/Documents/gravitan/deny.toml)**
  - *Path*: `deny.toml`
  - *Purpose*: Source code/configuration file.
- **[err.log](file:///home/pavan/Documents/gravitan/err.log)**
  - *Path*: `err.log`
  - *Purpose*: Source code/configuration file.
- **[implementation_plan.md](file:///home/pavan/Documents/gravitan/implementation_plan.md)**
  - *Path*: `implementation_plan.md`
  - *Purpose*: Implementation Plan - DevSecOps Hardening Matrix Proposed Changes GitHub Workflows
- **[push-pr](file:///home/pavan/Documents/gravitan/push-pr)**
  - *Path*: `push-pr`
  - *Purpose*: !/bin/bash push-pr: Script to commit, push, and automatically create/update the GitHub PR using ticketinfo.txt
- **[rustfmt.toml](file:///home/pavan/Documents/gravitan/rustfmt.toml)**
  - *Path*: `rustfmt.toml`
  - *Purpose*: rustfmt.toml - Unified Code Formatting Engine Config
- **[schema.infra](file:///home/pavan/Documents/gravitan/schema.infra)**
  - *Path*: `schema.infra`
  - *Purpose*: Source code/configuration file.
- **[schema.lineage.json](file:///home/pavan/Documents/gravitan/schema.lineage.json)**
  - *Path*: `schema.lineage.json`
  - *Purpose*: Source code/configuration file.

### 📂 crates
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/crates/gravitas-cli/Cargo.toml)**
  - *Path*: `crates/gravitas-cli/Cargo.toml`
  - *Purpose*: Defines the package/workspace dependency manifest and metadata.
- **[bootstrap.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-cli/src/bootstrap.rs)**
  - *Path*: `crates/gravitas-cli/src/bootstrap.rs`
  - *Purpose*: 1. Establish connection pool 2. Start a transaction to ensure point-in-time consistency
- **[commands.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-cli/src/commands.rs)**
  - *Path*: `crates/gravitas-cli/src/commands.rs`
  - *Purpose*: Write schema.infra Write schema.lineage.json
- **[main.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-cli/src/main.rs)**
  - *Path*: `crates/gravitas-cli/src/main.rs`
  - *Purpose*: ![deny(clippy::unwrap_used)] ![deny(clippy::expect_used)] ![deny(clippy::pedantic)]
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/crates/gravitas-engine/Cargo.toml)**
  - *Path*: `crates/gravitas-engine/Cargo.toml`
  - *Purpose*: Defines the package/workspace dependency manifest and metadata.
- **[error.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-engine/src/error.rs)**
  - *Path*: `crates/gravitas-engine/src/error.rs`
  - *Purpose*: [derive(Debug, serde::Serialize, serde::Deserialize, Clone, PartialEq)]
- **[governance.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-engine/src/governance.rs)**
  - *Path*: `crates/gravitas-engine/src/governance.rs`
  - *Purpose*: Evaluates the input signature list against the trusted admin array. Rejects duplicates, malformed bytes, and weak curve torsion points natively.
- **[lib.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-engine/src/lib.rs)**
  - *Path*: `crates/gravitas-engine/src/lib.rs`
  - *Purpose*: ![deny(clippy::unwrap_used)] ![deny(clippy::expect_used)] ![deny(clippy::pedantic)]
- **[scheduler.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-engine/src/scheduler.rs)**
  - *Path*: `crates/gravitas-engine/src/scheduler.rs`
  - *Purpose*: Memory-safe extraction of emergency bypass tokens using zero-allocation window tracking. [must_use]
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/crates/gravitas-proto/Cargo.toml)**
  - *Path*: `crates/gravitas-proto/Cargo.toml`
  - *Purpose*: Leaves of the DAG, no local dependencies.
- **[lib.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-proto/src/lib.rs)**
  - *Path*: `crates/gravitas-proto/src/lib.rs`
  - *Purpose*: gravitas-proto: Shared gRPC/Protobuf definitions for external runtime coordination.
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/crates/gravitas-sal/Cargo.toml)**
  - *Path*: `crates/gravitas-sal/Cargo.toml`
  - *Purpose*: Defines the package/workspace dependency manifest and metadata.
- **[lib.rs](file:///home/pavan/Documents/gravitan/crates/gravitas-sal/src/lib.rs)**
  - *Path*: `crates/gravitas-sal/src/lib.rs`
  - *Purpose*: gravitas-sal: Storage Abstraction Layer (SAL) containing abstract traits and mock virtualization boundaries.

### 📂 fuzz
- **[Cargo.toml](file:///home/pavan/Documents/gravitan/fuzz/Cargo.toml)**
  - *Path*: `fuzz/Cargo.toml`
  - *Purpose*: Prevent this from being a member of the workspace to avoid nightly contamination in the main build
- **[parse_infra_target.rs](file:///home/pavan/Documents/gravitan/fuzz/fuzz_targets/parse_infra_target.rs)**
  - *Path*: `fuzz/fuzz_targets/parse_infra_target.rs`
  - *Purpose*: ![no_main] 1. Stress test the core string compilation logic

---

## 🗺️ Part 2: Knowledge Graph Map & Architecture

### 📊 Graph Statistics
```text
- 86 nodes · 101 edges · 20 communities detected
- Extraction: 100% EXTRACTED · 0% INFERRED · 0% AMBIGUOUS
- Token cost: 0 input · 0 output
```

### 📐 Core Flow Diagram

```mermaid
graph TD
    _cargo[.cargo] --> _claude --> fuzz
    _claude[.claude] --> crates --> fuzz
    crates[crates] --> _claude --> fuzz
    fuzz[fuzz] --> _claude --> crates
```

### 🌉 Structural Chokepoints (Bridges)
These files/symbols connect different functional boundaries:

1. `LineageLedger` - connects `Crates Lib — Chain`, `Crates Lib — Ledger`; home: `Crates Lib — Ledger (2)`; degree 5; score 278
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/lib.rs`
2. `LedgerError` - connects `Crates Governance — Bundle`; home: `Crates Error`; degree 3; score 826.67
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/error.rs`
3. `tests` - connects `Crates Lib — Storage`; home: `Crates Lib — Test`; degree 10; score 677
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/lib.rs`
4. `LineageOrchestrator` - connects `Crates Lib — Ledger (2)`; home: `Crates Lib — Ledger`; degree 5; score 269
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/lib.rs`
5. `MockStorage` - connects `Crates Lib — Test`; home: `Crates Lib — Storage`; degree 3; score 78
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/lib.rs`
6. `.from()` - connects `Crates Error`; home: `Crates Governance — Bundle`; degree 2; score 26
  source files: `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/error.rs`, `/home/pavan/Documents/gravitan/crates/gravitas-engine/src/governance.rs`

### 🔍 Semantic Anomalies
- **[HIGH] Bridge node** - LedgerError bridges Crates Error and Crates Governance — Bundle, Crates Error — Governance, Crates Lib, Crates Scheduler.
  _High betweenness centrality (813.667) across 5 communities makes this node a likely dependency chokepoint._
- **[HIGH] Bridge node** - tests bridges Crates Lib — Test and Crates Lib, Crates Lib — Storage.
  _High betweenness centrality (657.000) across 3 communities makes this node a likely dependency chokepoint._
- **[HIGH] Bridge node** - tests bridges Crates Governance and Crates Error — Governance.
  _High betweenness centrality (527.000) across 2 communities makes this node a likely dependency chokepoint._
- **[MEDIUM] Cross-boundary edge** - .verify_signature_bundle() → .from() crosses graph boundaries in an unexpected way.
  _cross-file semantic connection_

