---
name: Work item
about: One change that a new session can start from this text alone
labels: ready
---

## Goal

One sentence: what behaves differently when this is done.

## Start here

- Base: main at <sha>
- Read: files and functions
- Writable: every file the change can reasonably need

## Distinguishing case

The smallest input where the correct and a plausible wrong implementation differ, with the expected result.

## Steps

- [ ] 1. Failing test
- [ ] 2. Implementation
- [ ] 3. Docs, if behavior or a contract changed

## Verify

cargo test -p <crate> <test name>

## Out of scope / Stop if

- Stop and write a Handoff comment if a file outside Writable is needed.

## Handoff comment

Post this as a comment when a session ends, blocks or opens a pull request.

The latest one wins.

    ## Handoff
    State: in-progress | blocked | needs-owner | in-review
    Branch: <name> at <sha> (pushed), or none
    Done:
    Next: one concrete action
    Failed attempts:
