#!/usr/bin/env bash
# Fast acceptance for copie-desktop-harness changes.
#
# Tier 1 (always): the crate's unit tests, about 8s.
# Tier 2 (one or more): a real pi process against the local mock provider,
# about 7s per scenario. Pass scenario names as arguments; the default is the
# Rust `ls` tool chain.
#
# Compilation dominates the wall time, so keep the edit scoped to one crate
# and let the cargo cache do its work: a cold rebuild costs ~25-35s, a warm
# run costs only the numbers above.
set -euo pipefail
cd "$(dirname "$0")/.."

start=$(date +%s)

echo "== tier 1: copie-desktop-harness unit tests =="
t0=$(date +%s)
cargo test -q -p copie-desktop-harness --lib
echo "-- unit tests: $(( $(date +%s) - t0 ))s"

scenarios=("$@")
if [ ${#scenarios[@]} -eq 0 ]; then
    scenarios=(rust_ls_tool)
fi

for scenario in "${scenarios[@]}"; do
    echo "== tier 2: e2e scenario '$scenario' =="
    t0=$(date +%s)
    case "$scenario" in
        rust_ls_tool)
            cargo test -q -p copie-desktop-harness live_rust_ls_tool_e2e -- --ignored --nocapture
            ;;
        *)
            COPIE_E2E_SCENARIO="$scenario" \
                cargo test -q -p copie-desktop-harness live_subagent_safety_e2e -- --ignored --nocapture
            ;;
    esac
    echo "-- scenario '$scenario': $(( $(date +%s) - t0 ))s"
done

echo "== total: $(( $(date +%s) - start ))s =="
