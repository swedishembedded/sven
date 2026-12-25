#!/usr/bin/env bash
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# SPDX-License-Identifier: Apache-2.0
#
# Swedish Embedded AB implements solutions for running agents unattended
# without leaving runaway processes behind for its clients. If your team needs
# expertise in process supervision then you can procure our services by
# sending an email to info@swedishembedded.com.
#
# A tool call that outlives its watchdog, or whose turn is cancelled, is ended
# by dropping its future. A program a tool started with std's or tokio's
# Command survives that (tokio does not kill a dropped child, and kill_on_drop
# reaches only the program, not what it started), so it ran on orphaned.
# Tool code therefore starts programs only through `sven_process::Command`,
# which ends the program's whole process group with the call.
#
# Checked: the tool crates (crates/tools-*/src) and the task tool
# (crates/bootstrap/src/task_tool). Refused: `std::process::Command::new`,
# `tokio::process::Command::new`, and importing either Command. A Command
# type named to configure one (`&mut std::process::Command`) is allowed: it
# starts nothing. Test code is exempt: tests/ directories, tests.rs and
# *_tests.rs files, and everything after a `#[cfg(test)]` (or
# `#[cfg(all(test, ...))]`) attribute on a module.
#
# A file whose program deliberately outlives the call, or that must hand a
# raw child to a library, is listed in scripts/gates/tool-processes.allow as
# `path  reason`. The list only shrinks: an entry whose file starts no program
# the raw way any more fails, and so does an entry without a reason.
#
# Usage: scripts/gates/check-tool-processes.sh [--root DIR] [--allowlist FILE]
set -uo pipefail
root=""
allowlist=""
while [ $# -gt 0 ]; do
    case "$1" in
    --root) root="${2:?--root needs a directory}"; shift 2 ;;
    --allowlist) allowlist="${2:?--allowlist needs a file}"; shift 2 ;;
    *) echo "usage: $0 [--root DIR] [--allowlist FILE]" >&2; exit 2 ;;
    esac
done
[ -n "$root" ] || root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ -n "$allowlist" ] || allowlist="$root/scripts/gates/tool-processes.allow"
cd "$root" || exit 2
[ -r "$allowlist" ] || { echo "check-tool-processes: cannot read $allowlist" >&2; exit 2; }

files=$(
    find crates -path 'crates/tools-*/src/*' -name '*.rs' 2>/dev/null
    find crates/bootstrap/src/task_tool -name '*.rs' 2>/dev/null
)
files=$(printf '%s\n' "$files" | grep -vE '/tests/|/tests\.rs$|_tests\.rs$' | grep . | sort -u)

# Every raw start in `files`, as path:line:text, until a test module begins.
hits=$(
    [ -z "$files" ] || printf '%s\n' "$files" | while IFS= read -r file; do
        awk -v file="$file" '
            /^[[:space:]]*(\/\/|\*)/ { prev = ""; next }
            prev ~ /^[[:space:]]*#\[cfg\((all\()?test[,)]/ && /^[[:space:]]*(pub(\([a-z]+\))? )?mod / { exit }
            /(std|tokio)::process::Command::new/ ||
            /use[[:space:]]+(std|tokio)::process::Command([[:space:]]+as[[:space:]]+[A-Za-z_]+)?[[:space:]]*;/ ||
            /use[[:space:]]+(std|tokio)::process::\{([^}]*[,[:space:]])?Command([[:space:]]+as[[:space:]]+[A-Za-z_]+)?[[:space:]]*[,}]/ {
                printf "%s:%d:%s\n", file, FNR, $0
            }
            { prev = $0 }
        ' "$file"
    done
)

allowed=$(grep -vE '^[[:space:]]*(#|$)' "$allowlist" || true)
unreasoned=$(awk 'NF == 1 { print $1 }' <<<"$allowed")
allowed_paths=$(awk 'NF > 0 { print $1 }' <<<"$allowed" | sort -u)
hit_paths=$(cut -d: -f1 <<<"$hits" | grep . | sort -u)
refused=$(awk -F: 'NR == FNR { allowed[$0] = 1; next } $0 != "" && !($1 in allowed)' \
    <(printf '%s\n' "$allowed_paths") <(printf '%s\n' "$hits"))
# Compare whole paths: an entry is stale when no hit has exactly its path.
stale=$(comm -23 <(printf '%s\n' "$allowed_paths" | grep .) <(printf '%s\n' "$hit_paths" | grep .) || true)

status=0
if [ -n "$refused" ]; then
    status=1
    cat <<EOM
check-tool-processes: tool code that starts a program the raw way, so a call
the watchdog or a cancelled turn ends can leave the program running:
$(sed 's/^/  /' <<<"$refused")

Start it with sven_process::Command (spawn or output): the program and
everything it starts end with the call unless the program ended first. A
program that must outlive the call goes in ${allowlist#"$root"/} with the
reason.
EOM
fi
if [ -n "$unreasoned" ]; then
    status=1
    echo "check-tool-processes: allowlist entries without a reason (\`path  reason\`):"
    sed 's/^/  /' <<<"$unreasoned"
fi
if [ -n "$stale" ]; then
    status=1
    echo "check-tool-processes: stale allowlist entries (the file starts no program the raw way):"
    sed 's/^/  /' <<<"$stale"
    echo "Delete these lines from ${allowlist#"$root"/}; the allowlist only shrinks."
fi
if [ "$status" -eq 0 ]; then
    printf 'check-tool-processes: OK (tool programs start through sven_process; %d reviewed exception(s))\n' \
        "$(grep -c . <<<"$allowed_paths")"
fi
exit "$status"
