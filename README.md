# Nacl (`nacl-cli` / `nacl-engine`)

[![CI/CD Status](https://github.com/your-org/gravitan/actions/workflows/uac.yml/badge.svg)](https://github.com/your-org/gravitan/actions)
[![Language](https://img.shields.io/badge/language-Rust-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/license-MIT%2fCC--BY--4.0-blue)](./LICENSE)

> **The Orchestrated Declarative Database Engine & Agentic Firewall.** > Eliminating data-less sandboxes and linear migration file conflicts by separating the control plane from the storage plane. 

Gravitan provides high-velocity developers, site reliability engineers (SREs), and autonomous AI coding agents with **isolated, data-populated database branches in under 2 seconds**, entirely managed via a single, purely declarative infrastructure file (`schema.infra`).

---

## 🚀 Core Value Pillars

* **Zero-Config Branching:** Instant Copy-on-Write (CoW) production-parity sandboxes.
* **Conflict-Free Schema Design:** Complete removal of chronological migration scripts (`001_init.sql`) in favor of state-compilation over an append-only cryptographic lineage ledger (`schema.lineage.json`).
* **Agentic-Native Surface:** A deterministic, grammar-constrained CLI surface allowing AI coding agents to modify database architecture safely without human intervention, guarded by an active execution firewall.

---

## 🛠 Architectural Overview & Workspace Map

The project is built as a highly robust, memory-safe Rust workspace designed to run zero-allocation operations natively inside the L1/L2 cache boundaries.

```text
gravitan/
├── .github/workflows/         # Automation & E2E Validation Pipelines
│   ├── uac.yml                # Sandboxed Idempotency Guard & Conflict Trap
│   └── nacl_plan.yml          # Stateless CI Plan Verification & PR Comment Interceptor
├── crates/
│   ├── nacl-cli/              # Zero-Compile Delay Command Line Interface Argument Router
│   ├── nacl-engine/           # Core Directed Acyclic Graph (DAG) state-compilation engine
│   │   ├── src/compiler/      # Dialect-Agnostic Translation Layer & DDL Compiler
│   │   └── src/governance.rs  # Quorum Verification Engine & Signature Verification
│   ├── nacl-proto/            # Shared Protobuf and serialization schemas
│   └── nacl-sal/              # Storage Abstraction Layer and physical execution blocks
├── migrations/                # Postgres State-Lock Infrastructure schemas
└── fuzz/                      # Fuzzer-resilient AST Parser verification suites
