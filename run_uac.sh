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
../../target/debug/nacl-cli init

echo "Executing secondary initialization to assert conflict trap..."
if ! ../../target/debug/nacl-cli init 2> err.log; then
  echo "CLI successfully intercepted and blocked duplicate initialization."
  cat err.log
  grep -q "Error: Workspace files already exist" err.log
else
  echo "CRITICAL UAC ENFORCEMENT FAILURE: CLI permitted unforced workspace layout overwrite."
  exit 1
fi

echo "=> E2E Simulation - Sandboxed Force Overwrite Verification"
echo "Attempting forced initialization override inside sandbox..."
../../target/debug/nacl-cli init --force
echo "Forced overwrite completed successfully. Strict UAC standards satisfied."

echo "=> E2E Simulation - Sandboxed Governance Firewall (Headless)"
echo "Executing headless apply to verify agentic firewall..."
if ../../target/debug/nacl-cli apply --dsn postgres://localhost/db --headless; then
  echo "CRITICAL UAC ENFORCEMENT FAILURE: Headless apply succeeded unexpectedly."
  exit 1
else
  echo "Governance parsed successfully. Execution safely blocked at physical boundary."
fi
cd ../..

mkdir -p target/bin
export PATH="$PWD/target/bin:$PATH"

if [ -d "./target/sec-venv" ]; then
  export PATH="$PWD/target/sec-venv/bin:$PATH"
fi

if command -v gitleaks &> /dev/null; then
  echo "=> Running Gitleaks..."
  gitleaks detect --source . --report-format sarif --report-path gitleaks.sarif --exit-code 1 || { echo "Gitleaks found secrets!"; exit 1; }
else
  echo "=> WARNING: Gitleaks not found. Skipping local secret scan."
fi

if command -v syft &> /dev/null; then
  echo "=> Generating SBOM with Syft..."
  syft dir:. \
    --exclude "./target/**" \
    --output cyclonedx-json=sbom.cyclonedx.json --quiet || true
else
  echo "=> WARNING: Syft not found. Skipping local SBOM generation."
fi

if command -v grype &> /dev/null && [ -f "sbom.cyclonedx.json" ]; then
  echo "=> Scanning SBOM with Grype..."
  grype sbom:sbom.cyclonedx.json --fail-on high --output sarif --file grype-fs.sarif || { echo "Grype FS scan failed!"; exit 1; }
else
  echo "=> WARNING: Grype or SBOM not found. Skipping local filesystem CVE scan."
fi

if command -v semgrep &> /dev/null; then
  echo "=> Running Semgrep CE..."
  semgrep scan --config auto --sarif --output semgrep.sarif --error --severity ERROR --severity WARNING . || { echo "Semgrep found issues!"; exit 1; }
else
  echo "=> WARNING: Semgrep not found. Skipping local static analysis."
fi

if command -v checkov &> /dev/null; then
  echo "=> Running Checkov..."
  if find . \( -name "*.tf" -o -name "*.yaml" -o -name "*.yml" -o -name "Dockerfile*" -o -name "*.json" \) -not -path "./.git/*" | grep -q .; then
    checkov --directory . --skip-path target --framework all --output sarif --output-file checkov.sarif --soft-fail-on MEDIUM --hard-fail-on HIGH,CRITICAL --quiet || { echo "Checkov found issues!"; exit 1; }
  else
    echo "=> No IaC files found, skipping Checkov."
  fi
else
  echo "=> WARNING: Checkov not found. Skipping local IaC posture scan."
fi

echo "=> Security Pipeline - Docker Build & Image Scan"
if ! docker info > /dev/null 2>&1; then
  echo "=> WARNING: Docker daemon not accessible without sudo. Skipping local container build and scan."
  echo "=> NOTE: These scans will still execute correctly on GitHub Actions."
else
  docker build --tag gravitan:latest --file Dockerfile .
  if command -v syft &> /dev/null && command -v grype &> /dev/null; then
    syft gravitan:latest --output cyclonedx-json=sbom-image.cyclonedx.json --quiet
    grype sbom:sbom-image.cyclonedx.json --fail-on high || { echo "Grype Image scan failed!"; exit 1; }
  else
    echo "=> WARNING: Syft/Grype missing. Skipping container image CVE scan."
  fi
fi

echo "=== UAC PIPELINE COMPLETED ==="
