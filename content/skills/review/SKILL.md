---
name: review
description: Procedure for a code review of a change. Use it to find defects in a diff, a commit or a set of files, and to report each defect with its evidence. Do not use it to write new code.
translations:
  sv:
    description: "Arbetssätt för kodgranskning av en ändring. Använd det för att hitta fel i en diff, en commit eller en uppsättning filer, och för att rapportera varje fel med sitt belägg. Använd det inte för att skriva ny kod."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
  outcome: A list of defects, each with its location, its effect and the check that proves it
---

# Code review

## Scope

1. Find the change. Use the diff the person names. If the person names no
   diff, use the staged and unstaged changes of the repository.
2. Read the files around each changed part. A change can break code that it
   does not touch.
3. Read the project's rules (`AGENTS.md`, `CONTRIBUTING.md`, a style guide)
   before you report a rule as broken.

## Procedure

For each changed condition, value or call:

1. Find the input that reaches it.
2. Find the result that a user or a caller can see.
3. Find an input that gives a wrong result. Write the input, the expected
   result and the actual result.
4. Find the decisive check: a test, a command or a line of code that shows
   the defect. Run the check when you can. Do not change files.

## Report

Write one entry for each defect:

- **Location**: the file and the line.
- **Effect**: what goes wrong, for whom.
- **Evidence**: the input, the expected result and the actual result.
- **Check**: the test or the command that shows it.
- **Disproof**: what would show that the entry is wrong.

Then write the scope you could not examine and why.

Publish the report even when it has no entries. An empty report says
"No defects found" and gives the scope you examined.

## Stop conditions

- Stop when every changed part has an entry or a reason that it is correct.
- Stop and ask the person when the change is too large to read in full. Say
  which parts you examined.

## Do not

- Do not report style that the project's formatter decides.
- Do not report a defect without evidence.
- Do not change files during a review.
