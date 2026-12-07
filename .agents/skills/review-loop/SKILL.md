---
name: review-loop
description: >-
  Use this skill when the user asks to run an iterative multi-reviewer adversarial
  review-and-fix loop on a focused part of the repository until no significant findings
  remain. Launches parallel read-only reviewers and a verifying fixer in rounds via
  `run_workflow` until convergence.
---

# Convergent Multi-Reviewer Audit & Fix Loop

Runs a bounded, iterative **Review → Triage & Fix → Verify** workflow on a focused slice of the repository using `run_workflow` until zero significant findings remain.

## How It Works

Each round:
1. **Parallel Fresh Reviewers (`research` agents):** Fans out specialized read-only reviewers (default: *Security & Input Validation*, *Concurrency, Lifecycle & State Races*, *Protocol, Edge Cases & Error Handling*, and *Cross-Platform Parity & UX Regressions*). Each reviewer returns strict JSON findings with `severity`, `file`, `lines`, `evidence`, `failure_scenario`, and `suggested_fix`.
2. **Severity Filter:** Keeps only findings meeting `min_severity` (default: `high`, i.e. `critical` + `high`). If none remain, the loop **converges and exits cleanly**.
3. **Triage, Fix & Verify (`self` agent):** A single writer agent deduplicates overlapping findings, verifies each claim against the actual code, rejects false positives with concrete reasons, fixes every confirmed bug, adds targeted regression tests, and runs the repo's verification gates (`check-file-sizes.sh`, `(cd crates/redstart-server && deno task fmt:check && deno task lint && deno task check && deno task test)`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and Android `detekt testDebugUnitTest` if Kotlin changed).
4. **Anti-Oscillation & Stopping Rules:**
   - Verified false positives are passed to subsequent rounds so reviewers do not repeatedly report intentional invariants (unless they provide new contradicting evidence).
   - Summaries of fixes applied in prior rounds are passed forward so the next round explicitly audits newly introduced code for regressions.
   - Stops immediately when:
     - 0 significant findings remain (`CONVERGED`),
     - all remaining findings were verified false positives (`CONVERGED_AFTER_TRIAGE`),
     - a fix round fails verification gates (`STOPPED_GATES_FAILED`), or
     - `max_rounds` is reached (`MAX_ROUNDS_REACHED`).

## Invocation

First read the `run-workflow` skill if you have not already, then invoke `run_workflow` with:

- `ScriptPath`: `/var/home/brad/source/repos/redstart/.agents/skills/review-loop/scripts/review_loop.py`
- `Description`: Short summary including the target scope (e.g., `"Convergent review loop on prompt_queue & steer"`)
- `Args`:
  - `scope` (**required**, `string` or `list[string]`): Focused files, directories, or subsystem to audit. Keep scopes targeted (typically 2–15 files or one cohesive subsystem) for highest signal.
  - `focus` (optional, `string`): Extra symptoms, invariants, or edge cases to emphasize.
  - `angles` (optional, `list[string]`): Custom review angles (omit to use the 4 defaults, or narrow to 2–3 when auditing a single-layer module such as pure Rust protocol code).
  - `min_severity` (optional, `"critical" | "high" | "medium"`, default `"high"`): Lowest severity that triggers another fix round.
  - `max_rounds` (optional, `int`, default `4`, range `1..8`): Hard cap on rounds.
  - `gates` (optional, `list[string]`): Custom verification commands to run after each fix round (defaults to the Redstart gates in `AGENTS.md` matching touched files).
  - `dry_run` (optional, `bool`, default `false`): Run 1 review round only and print findings without editing files.

### Example `run_workflow` Call

```json
{
  "ScriptPath": "/var/home/brad/source/repos/redstart/.agents/skills/review-loop/scripts/review_loop.py",
  "Description": "Convergent review loop on prompt queue and turn coordination",
  "Args": {
    "scope": [
      "crates/redstart-server/src/prompt_queue.rs",
      "crates/redstart-server/src/agent_turn_coord.rs",
      "crates/redstart-server/src/agent_rpc_waiter.rs",
      "crates/redstart-server/src/agent_prompt_retry.rs"
    ],
    "focus": "Deadlocks, preemption races, dropped RPC replies, cancel-sweep retries",
    "angles": [
      "Concurrency, Lifecycle & State Races",
      "Protocol, Edge Cases & Error Handling",
      "Security & Resource Bounds"
    ],
    "min_severity": "high",
    "max_rounds": 4
  }
}
```

## After the Workflow Finishes

1. Inspect the workflow `Logs` and `Output` JSON summary (rounds run, convergence status, every fix applied, regression tests added, and any deferred/rejected items).
2. Review `git diff --stat` and run any remaining full-repo checks (e.g., UniFFI binding regeneration if `crates/redstart-core/src/lib.rs` exports changed, `CHANGELOG.md` update if notable).
3. Present a concise summary to the user with clickable `file://` links.
