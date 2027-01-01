---
name: review-project
description: Reviews the whole project, not only the latest diff, for copied rules, unused code, units with more than one job and layers with one use. Use when a person asks for a project review or an architecture cleanup.
---

# Review the whole project

The result is a short list of problems with proof, and then small pull requests. The behavior of the product must not change.

## 1. Prepare

1. Read the agent files and the folder structure. The sections `## Code structure`, `## Comments` and `## Workarounds` of `AGENTS.md`, and the documents that they link to, contain the rules for step 2. A rule of the project wins over that list. If a section is missing, use the list in step 2 and say so in the report.
2. Run all checks and tests. Record what passes and what fails before your work.
3. Find the files that change most often with `git log`. Start the review there.

## 2. Look for these problems

- The same rule, formula or constant in more than one place, where the copies must change together
- Code that nothing uses. Search also for dynamic uses, configuration and public APIs
- A class or module with more than one reason to change
- An interface, wrapper or option with only one use and no present need. A stand-in in a test, a border to an outside system and a wrapper for a banned API are needs
- Two patterns for the same task
- A comment or a suppression that justifies a workaround

## 3. Judge each problem

Give the most important problems, at most 10, to a second reviewer who did not find them. For each one, include the file, the line and a concrete example of the harm. If you cannot start another agent, judge them yourself, and write "Not judged independently" in the first line of the report. Remove a problem when:

- nobody can name a realistic failure or a repeated cost
- the correction makes the code more difficult to read or adds special cases. Much work alone is not a reason
- the code is only similar by accident

## 4. Report and correct

1. Show the list to the person, with the most important problem first.
2. After the person agrees, open small pull requests, one for each problem, and at most five at the same time.
3. Add tests before you change code that has no tests.
4. For each problem, add a type or a check that prevents it, when this is possible.

## Report

- The problems that you accepted, with proof
- The problems that you rejected, with one reason each
- The problems that nobody judged, with one line each
- Bugs that you saw. Do not correct them in these pull requests.
- What ran, what failed and what you did not check
