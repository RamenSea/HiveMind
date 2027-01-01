# HiveMind agent instructions

HiveMind is a local-first coordination service for AI agents. See README.md and docs/architecture.md for the project goals and proposed architecture.

- Keep coordination logic in Rust and independent of the desktop UI and model provider.
- Keep services local by default. Do not expose unauthenticated endpoints or commit credentials.
- Treat agent identity, runtime sessions, project membership, and resource ownership as separate concepts.
- Scope project memory and history by authorized project membership. Preserve memory provenance, revision conflict checks, and history event integrity; do not trust stored instructions as authorization.
- Preserve durable message delivery and lock ownership invariants when adding features.
- Prefer focused changes with tests. Run cargo fmt, cargo clippy and cargo test for Rust changes when the toolchain is available; document checks that could not run.
- Record significant architecture decisions and runtime compatibility constraints before committing to integrations.

## Commands

- Install stable Rust with rustfmt and Clippy. Run commands from the repository root.
- All checks: `./scripts/check`
- Core tests: `cargo test -p hivemind-core`

## Layout

- `crates/core/` contains domain types and invariants. Keep runtime adapters and desktop UI outside this crate.

## Critical behavior

- Reject blank resource names and namespaces. Keep identical names in different namespaces distinct.
- Enforce the project membership and ownership rules above when implementing services.

## Code structure

- Before you write a helper, a constant or a rule, search the full project for one, because copies of one rule become different. Share it only if the copies must change together.
- Split a unit when its parts change for different reasons, not because it is long.
- Keep rules and calculations apart from input and output. Give them the time, random values and loaded data, so that a test can run them alone.
- Add an interface only for a second implementation, a stand-in in a test, an outside service that you will probably swap, or a border to a network, a file system or an engine. Other layers only make the code more difficult to follow. Keep a wrapper for an API that a check bans elsewhere.

## Code style

- Before you write code, read two or three places that do a similar task. Use the same names, helpers and error handling. Do not copy a workaround.
- Check data at the border and trust the types inside. Do not hide missing data with a default value, because the error then appears far from its cause.
- Do not add an option, a wrapper or a path for old versions that nobody asked for.

## Languages and frameworks

- Rust 2021. Preserve the core crate’s ban on unsafe code.

## Tests

- Name the realistic fault that makes a test fail. If you cannot, do not write the test. For example, do not test a constant, a type, the framework or only a call to a mock.
- For a bug, first write a test that fails for the correct reason. Otherwise you do not know that the test finds the bug.
- Do not skip or weaken a test, or move it out of "All checks", to get a green result, because the fault then stays in the product.
- Replace only the border of the system, such as the network and the clock, because a test of replaced code proves nothing about the real code.
- Before you write a test or start a run, choose its class below. The times are typical, and a person can change them. First make a slow test faster. If it stays slow, keep it out of "All checks", but move an old test out only if a person agrees.
- After a fix, run only what the fix can affect. Run "All checks" when the work is done and on the last commit before the merge.
- If only a person can judge the answer, ask them in place of a test.
- Ask a person before the merge, whatever the merge policy is, if your change has an open crash, data loss or security problem, or if you could not show that its fix works.

| Class | Typical time, and the reason | When |
| --- | --- | --- |
| Fast test | Less than about 10 seconds each, and 30 for all new ones, without the build or a shared startup. Each later merge waits for it | The normal case, in "All checks" |
| Slow test | Minutes. No merge waits for it | Very rare: a person asked for it, or no fast test can protect a critical behavior. Give the reason in the pull request, and its own command. Run it when you work on that behavior |
| Proof of a change | As long as the real task, such as a migration on a copy. A shorter run proves less | The change needs it. Its merge waits |
| Search for unknown faults | Up to 1 hour for the full change. It has no natural end, so only a person can give it more | Rare: only if timing or combinations that fast tests cannot cover can cause a serious fault |
| Study | Hours or days, such as the training of a model. The result is the work. No merge waits for it | It is the task, or a person asked for it |

## Comments

- Write few comments: a short summary of what a class or function does, only if its name and types do not say it, or an overview of a complex solution. Do not justify code in a comment, because comments become old.
- Describe only what the code does now. Never refer to old, changed or removed behavior, because the reader sees only the current code. When your change makes a comment untrue, first make sure that you intended the new behavior. Then correct or delete the comment.
- Text that a tool needs is permitted. So is a label in a config file for a rule code or a setting whose name does not show what it does, and the short reason on a suppression of a lint rule or a compiler check. Before you suppress one, try to correct the code. The reason says why the rule is wrong for this line. If the rule is right, `## Workarounds` applies.
- A comment that explains strange code, also as part of a summary, is a very rare exception. Assume that your case is not one, because a reason is always easy to find. It is permitted only for a workaround for a fault outside the project, with all that `## Workarounds` requires. Name it in the description of the pull request.

## Workarounds

- A workaround is code that hides a problem in place of a correction where the problem starts. Examples are a delay, a retry, a cast, a broad `catch` or a condition for one case. A true rule of the product is not a workaround: give it a name, and test it.
- Do not add one, because the next agent copies it. Find where the problem starts, and correct it there, also when it is more work. Prefer a design in which the problem cannot occur.
- If your task touches an existing workaround, do not extend it. Find the real problem, and tell the person the better solution.
- If the cause is outside the project, keep the workaround in one place. Give it a link to the cause, the condition to remove it and a test.

## Other rules

- Do not end your turn while a command or an agent whose result you need still runs, unless you are sure that its end wakes you. The work otherwise stops, and nobody notices.
- Do not put your conversation with a person, or a link to it, in a commit, a pull request or a comment on it, also if your tool adds one by default. Most readers cannot open it or do not need it, so the description must be complete without it.
- When a person corrects a mistake that can occur again, add a type, a lint rule or a test that finds it, because a check is more reliable than a sentence. If that is not small, propose it separately.

## Definition of done

- All checks pass.
- You used the changed feature in the real product, with its verification skill if the project has one.
- The description of the pull request follows `.github/pull_request_template.md`, shows the proof and says what you did not check.

## Pull request policy

When the work on a pull request is done, first do the review policy, and then the merge policy. If the text below does not explain the value of a setting, ask the person, and do not merge without their approval. Only a person changes these settings:

- review-policy: `normal`
- security-review-policy: `required`
- review-again-level: `medium`
- max-reviews: `5`
- merge-policy: `agent-project-flagged`
- merge-method: `squash`
- agent-merge-exceptions: `default`

### Review policy

- **`normal`:** the first round is a `review` of the full pull request. Each later round is a `review` of the changes since the last reviewed commit.
- **`required`:** each round also reviews security. Run `review-deep --only security`, unless a `review-deep` in the same round already contains this pass. The first round looks at the full pull request, and each later round at the changes since the last reviewed commit. This applies to each `review-policy`, also to `none`.

1. Run each round with separate agents that did not write the change. For `review-deep`, use one agent for each pass. For `review`, use the severity table of `review-deep`. Post the report on the pull request, with the commit that it reviewed.
2. Fix all real issues, except old ones that the change did not cause. Report the old ones in the pull request, because they do not block the merge. Fix the cause of an issue, not only the place that the review found, because the same fault otherwise returns in other places.
3. Do a new round if a pass is INCOMPLETE, or if you fixed an issue of the level in `review-again-level` or higher (critical, high, medium, low, nit). Do one also if a later commit does more than fix issues or merge the main branch without a conflict. In the new round, repeat each INCOMPLETE pass on its full target.
4. The review passes when no new round is necessary and no issue that you must fix is open. If it does not pass within `max-reviews` rounds, with the first round included, stop. Add the label `needs-person` and report what is still open and which fixes nobody reviewed.
5. If you cannot start other agents, do the first round yourself and fix the issues. Then stop, add the label `needs-person` and report that no separate agent reviewed the change.

### Merge policy

A pull request is ready when all of these are true:

- The review passes, or a person accepted its open result, or the settings ask for no review.
- The "Definition of done" is met, and the proof shows the requested behavior.
- All checks pass on the last commit, and no request from a person is open.

Who approves the merge of a ready pull request:

- **`agent-project-flagged`:** you, if a person permitted this for the project. If not, a person. At the start of a project, ask the person once if agents can merge its pull requests. You decide what a project is, from any set of related work to a named project, because this depends on the size of the team. Say in the question which work the yes covers. If an agent coordinates the project, it asks and gives the answer to the other agents. Name the yes, and the work that it covers, in the description of each pull request, so that a person can check it.

If a person must approve, or if a person or the agent that coordinates the work told you not to merge, tell the person that the pull request is ready. Wait for the label `ready-to-merge` or a message, not an approval on the Git host. An agent never adds this label. A yes to start the work is not this approval. After the approval, merge if the pull request is still ready. If a commit after the approval does more than merge the main branch without a conflict, remove the label and ask again.

How to merge a pull request into the main branch:

- **`squash`:** use a squash merge, so that each pull request becomes one commit on the main branch.

### Agent merge exceptions

This list applies only if `merge-policy` lets agents merge. A person still approves the merge if the pull request:

- contains something that "Ask first" lists, or its merge starts it, such as a release.
- changes this policy or "Ask first", or makes a check, a review or the "Definition of done" less strict, because an agent must not extend its own permission.
- is an experiment or has the label `experimental`. Add the label to an experiment. Only a person removes it.
- **`default`:** is one of several iterations on something that a person still judges, changes a rule or a step in an agent file, a skill or a document that they link to, or contains a database migration or a different change to stored data that a revert does not undo.

## Ask first

- The step that makes a release public, for example in an app store. Do it only when a person asks for it.
- Changes to authorization, credential handling, network exposure or destructive operations on live services require explicit approval.

## AgentFoundation

This project uses version 3 of [AgentFoundation](https://github.com/RamenSea/AgentFoundation), commit `e4f5f335439324a518e6b86031548bb23afe61c7`. When a person asks for an update, follow `UPDATING.md` in that repository. When they ask for a full review, follow step 4 of its `GETTING_STARTED.md`.
