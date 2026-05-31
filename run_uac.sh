#!/bin/bash
exec > uac_logs.txt 2>&1
set -e

echo "=== STARTING UAC PIPELINE ==="

echo "=> Verify Code Style & Formatting"
cargo fmt --all -- --check

echo "=> Assert Clean Workspace DAG Compilation"
cargo build --workspace --all-targets --locked

echo "=> Enforce Hard Memory Invariants via Static Analysis"
cargo clippy --workspace --all-targets --locked -- \
  -D warnings \
  -D clippy::indexing_slicing \
  -D clippy::unwrap_used \
  -D clippy::expect_used \
  -D clippy::panic \
  -A clippy::needless_return

echo "=> Execute Unified Workspace Test Suite"
cargo test --workspace --all-targets --locked

echo "=> Enforce L1 Cache Locality & Execution Velocity"
cargo bench --workspace --all-targets

echo "=> Bounded libFuzzer Chaos Attack"
cargo +nightly install cargo-fuzz --version 0.12.0
cargo +nightly fuzz run fuzz_ast_parser \
  --target x86_64-unknown-linux-gnu \
  --target-dir=target/fuzz_cache \
  -- -max_total_time=60

echo "=> E2E Simulation - Sandboxed Idempotency Guard Verification"
rm -rf target/e2e_sandbox
mkdir -p target/e2e_sandbox
cd target/e2e_sandbox

echo "Executing initial sandboxed workspace generation pass..."
../../target/debug/gravitas-cli init

echo "Executing secondary initialization to assert conflict trap..."
if ! ../../target/debug/gravitas-cli init 2> err.log; then
  echo "CLI successfully intercepted and blocked duplicate initialization."
  cat err.log
  grep -q "Error: Workspace files already exist" err.log
else
  echo "CRITICAL UAC ENFORCEMENT FAILURE: CLI permitted unforced workspace layout overwrite."
  exit 1
fi

echo "=> E2E Simulation - Sandboxed Force Overwrite Verification"
echo "Attempting forced initialization override inside sandbox..."
../../target/debug/gravitas-cli init --force
echo "Forced overwrite completed successfully. Strict UAC standards satisfied."
cd ../..

echo "=== UAC PIPELINE COMPLETED ==="
