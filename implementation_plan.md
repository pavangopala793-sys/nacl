# Implementation Plan - DevSecOps Hardening Matrix

This plan outlines the integration of the unified production checkpoint, dependency invariant protection, and nightly fuzzing triggers to establish an enterprise-grade security gate for the Gravitas core engine.

## Proposed Changes

### GitHub Workflows

#### [MODIFY] [ci.yml](file:///home/pavan/Documents/gravitan/.github/workflows/ci.yml)
* Overwrite the existing `ci.yml` with the new **Production Engine Gate** workflow.
* The new pipeline splits static analysis/supply-chain audits (`cargo-deny`, `cargo-audit`, clippy with strict lints) and core test/differential coverage (`cargo-llvm-cov`) into two optimized parallel/sequential jobs.

#### [NEW] [nightly-fuzz.yml](file:///home/pavan/Documents/gravitan/.github/workflows/nightly-fuzz.yml)
* Create the daily scheduled fuzz testing pipeline executing `cargo fuzz` stress cycles (30-minute boundary) against our parser target.

---

### Root Configuration

#### [NEW] [deny.toml](file:///home/pavan/Documents/gravitan/deny.toml)
* Establish `deny.toml` in the repository root to enforce strict license compliance (denying unlicensed/copyleft), block security vulnerabilities/unmaintained advisories, prevent duplicate dependency versions, and ban wildcard version bounds.

---

## Verification Plan

### Automated Checks
* Verify that the new workflows are syntactically valid by pushing them to the feature branch.
* Ensure all workspace tests and clippy validations pass locally before pushing:
  ```bash
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```
