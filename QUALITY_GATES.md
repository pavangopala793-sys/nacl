# Enterprise Quality Gates Reference

Before making any changes to the codebase, always ensure that your code complies with the following strict enterprise quality gates enforced via GitHub Actions (`ci.yml`, `uac.yml`, `quality-gate.yml`).

## 1. Zero-Panic Boundary & Safety (Clippy)
All code must be absolutely panic-free and rely strictly on `Result`/`Option` paradigms for error handling. The following Clippy lints are enforced aggressively (`cargo clippy --workspace --all-targets --locked -- -D warnings ...`):

- **NO unwrapping**: `-D clippy::unwrap_used`
- **NO expecting**: `-D clippy::expect_used`
- **NO panics**: `-D clippy::panic`
- **NO indexing slices** (which could panic on out-of-bounds): `-D clippy::indexing_slicing`
- All compiler warnings are treated as hard errors (`-D warnings`).

*Exception*: `clippy::needless_return` is allowed.

## 2. Formatting
All code must adhere strictly to rustfmt rules.
- **Command**: `cargo fmt --all -- --check`

## 3. Strict Code Coverage
The codebase has a hard ceiling on minimum code coverage. 
- **Requirement**: **96% Test Coverage** minimum for critical logic in `gravitas-engine`.
- **Command**: `cargo llvm-cov --package gravitas-engine --all-features --fail-under-lines 96` (or `90` depending on the package, but aim for 96% globally).

## 4. Testing & Idempotency
- All workspace tests must pass predictably.
- **Command**: `cargo test --workspace --all-targets --locked`
- The `gravitas-cli` must enforce strict idempotency (e.g., rejecting an initialization over an existing workspace unless `--force` is used).

## 5. Security & Supply Chain Shield
- All actions in YAML workflows must be cryptographically pinned using exact SHA hashes for security.
- The project enforces `cargo-deny` to scan licenses, advisories, bans, and sources.
- **Commands**: 
  - `cargo deny check advisories bans licenses sources`
  - `cargo audit`

## 6. Performance & L1 Cache Locality
- All benchmark suites must pass without regressions to ensure high execution velocity.
- **Command**: `cargo bench --workspace --all-targets`

## 7. Bounded Chaos / Fuzzing
- `libFuzzer` runs against parsers (e.g., `fuzz_ast_parser`) via Nightly Rust to capture edge-case memory or panic faults.
- **Command**: `cargo +nightly fuzz run fuzz_ast_parser --target x86_64-unknown-linux-gnu --target-dir=target/fuzz_cache -- -max_total_time=60`

## 8. Architectural Security Review
Automated quality gates cannot catch domain-specific business logic flaws or architectural security vulnerabilities. 
- **Requirement**: Threat modeling and domain-specific architectural reviews should be done by the agent after completing writing code, before pushing any changes.

## 9. Pre-Push Local Verification Mandate
It is **MANDATORY** to verify all quality gates locally before pushing changes. 
- **Requirement**: Whatever pipeline we are running in GitHub Actions (`ci.yml`, `uac.yml`, etc.) **must** all be executed in our local environment first. Only if they all pass locally should the code be pushed to GitHub.

## 10. AI Review Pipeline Mocking (`ai_review.yml`)
Before pushing any changes, the AI agent must mock the `ai_review.yml` pipeline locally by adopting a strict AI Reviewer persona.
- **Requirement**: The agent must rigorously review its own code for architectural flaws, security holes, and business logic issues.
- **Protocol**: If the self-review uncovers any issues, the agent must fix them, re-run all local quality gates (Step 9), and perform the review again. The code can only be pushed to GitHub when the AI Reviewer persona explicitly marks the review as **SUCCESSFUL**.

---
**Checklist before committing and pushing changes:**
- [ ] Did I avoid `unwrap()`, `expect()`, `panic!()`, and slice indexing (e.g., `array[i]`)?
- [ ] Does `cargo test` pass?
- [ ] Is test coverage well above the required threshold?
- [ ] Is the code correctly formatted?
- [ ] Did I verify `cargo clippy` without any warnings?
- [ ] Did I perform a threat modeling and domain-specific architectural review of the changes?
- [ ] Are all pipeline checks from GitHub Actions executing locally?
- [ ] Did all local quality gate checks pass successfully before pushing the code to GitHub?
- [ ] Did I mock the `ai_review.yml` pipeline by adopting the AI Reviewer persona?
- [ ] Did the AI Reviewer explicitly mark the self-review as SUCCESSFUL?
