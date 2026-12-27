---
name: ruby-review
description: Review a Ruby or Rails change, such as a pull request, a branch, a commit or uncommitted work. Use this whenever someone asks to review or approve Ruby code, asks what a PR can break, or asks if a branch is safe to merge, even if they do not mention ruby-ir. It finds callers that the diff did not update, old names that a refactoring left behind and old writes that skip new callbacks.
---

# Review a Ruby change

A diff shows what changed. Many bugs are in the code that did not change: a caller with the old arguments, a check that was replaced in five places out of six, an old write that goes around a new callback. The script in this directory lists those places. It matches names and judges nothing, so the review is still your reading of the code.

## 1. Find the range

For a pull request, ask the host for the base. A stacked PR does not start at `main`, and with the wrong base you review the work of someone else.

```sh
gh pr view 123 --json title,body,baseRefName,headRefOid,comments
git fetch origin BASE pull/123/head
```

Use `origin/BASE` if there is a remote, because a local base can be old. Without a pull request, use the base that the user names, or the default branch.

## 2. Collect the leads

Run this in the directory that contains `app/` or `lib/`. The head can be a branch, a tag or a commit. Leave it out to review uncommitted work.

```sh
sh SKILL_DIR/leads.sh BASE HEAD
```

It takes 10 to 25 seconds on a large application and writes nothing to the project. The last lines give the `git diff` command, the files with all the results and a Ruby that works on this machine.

| Section | Ask for each line |
|---|---|
| Removed, or new parameters | Does this call still work? |
| Leftovers | The diff replaced this name in other places. Is this one left on purpose, or forgotten? Follow the new case through it |
| Old writes | Must the new callback or validation also run here? The best matches come first. Lines with `Set only` match one column, often of a different model |
| Same parameters, new behavior | Does this caller still get what it expects? |

An empty section is not proof. The script does not search `config/`, JavaScript, specs or names that are built at run time.

If the script reports `unrecognized subcommand`, update the CLI with `cargo install --locked ruby-ir-cli`. For a different error, continue with `git diff` and `git grep`, and say so in the report.

## 3. Read the change

The leads say nothing about the logic of the new code, and the most serious bugs are often there. Read the changed methods in their full files. Then follow their callers up to the controller, job or task, because that shows which inputs are real.

Ask what happens to records and queued jobs from before the deploy, on a second run, in a different order, and for a different account. Before you report a timing problem, find the transaction around the code and check when its jobs are queued. Many of these problems do not exist.

## 4. Prove it or drop it

For each finding, name an input and the wrong result. Most leads are harmless, and a finding without a failure costs the author time. If a comment, a spec or the commit message says that the behavior is intended, ask about it but do not call it a bug. Run a small spec if the project can run its specs here. If not, a short script that loads the real file and replaces the rest with stubs is often enough. For callbacks and scopes, load the real files on in-memory SQLite. Spend this effort on the findings that would stop the merge. Keep the script out of the repository. What you cannot prove is a question for the author, not a finding.

## 5. Report

Put the worst finding first. For each one give the severity, `path:line`, the input that fails, the wrong result and a fix. Say which findings you ran and which you only read, and what you did not check. If nothing is wrong, say that in one sentence and do not fill the space with style notes.

If the project has its own review rules, they decide the severity names and the format. Do not post to the pull request unless the user asks for it.
