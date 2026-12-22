#!/usr/bin/env bash
# Shared by the disposable database fixtures. Run from the repository root.
# Reuse one engine test binary for all Linux fixtures.
engine_runner=(cargo test --locked --release -p dbhero-engine --lib
    --no-default-features --features redis,mongo,cassandra,clickhouse --)
app_runner=(cargo test --locked --release --config profile.release.package.db-hero.debug=1 --bin db-hero --features ui-tests --)

run_live_tests() {
    local -a runner
    local filter selected
    case "$1" in
        engine) runner=("${engine_runner[@]}") ;;
        app) runner=("${app_runner[@]}") ;;
        *) echo "Unknown test target: $1" >&2; return 2 ;;
    esac
    shift
    if (( $# == 0 )); then
        echo "A fixture-specific test filter is required" >&2
        return 2
    fi

    # libtest succeeds when a renamed module leaves a filter with no matches.
    selected=$("${runner[@]}" --ignored --list "$@") || return 1
    for filter in "$@"; do
        if [[ -z $filter || $selected != *"$filter"* ]]; then
            echo "No ignored tests matched $filter" >&2
            return 1
        fi
    done
    "${runner[@]}" --ignored --test-threads=1 "$@"
}
