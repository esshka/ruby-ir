# Contributing to ruby-ir

Contributions that help developers and AI agents understand existing Ruby
systems, add features or review refactorings are welcome. Start with a concrete
question a developer needs to answer and show which evidence would help.

## Report an issue

Include a minimal, self-contained Ruby example, the command you ran, the
expected behavior and the relevant part of the actual output. Include the
Ruby and Prism versions and, for solver issues, the Z3 version. For a JSON
discrepancy, include the API, IR and analysis versions when available.

Use synthetic inputs that you have permission to share. Indexes, patches,
logs and JSON reports can contain source text, paths, identifiers and
literals. Review them before sharing. Keep private application fixtures and
generated reports out of commits.

## Develop a change

1. Follow the [build instructions](README.md#build). The
   [walkthrough](docs/walkthrough.md) creates a disposable Ruby project.
2. Add a small test that demonstrates the expected behavior. For an analysis
   change, include a nearby case where the evidence is insufficient or the
   answer should differ.
3. Keep source locations, assumptions and limitations visible in the output.
   Distinguish observed facts from design suggestions and bounded checks
   from proofs.
4. Update the English documentation when commands, JSON fields or analysis
   semantics change. Explain how the change affects existing consumers.

The [workspace map](README.md#workspace) describes crate boundaries.
The [verification guide](docs/verification.md) lists focused test suites and
explains how to measure an index.

## Run checks

Run these commands from the workspace root.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

For changes to pattern realization, iterator lifetimes or effect ordering,
also check the generated programs against Ruby in a trusted checkout.

```sh
cargo build --release --locked
ruby tools/verify_rows.rb
```

## Submit a pull request

Describe the use case, the behavior that should change and the behavior
that must stay the same. List the checks you ran and any remaining gaps.
Review the staged diff for unrelated edits and private data.

## Contribution terms

Unless you explicitly state otherwise, any contribution you intentionally
submit for inclusion in ruby-ir will be licensed under both the
[MIT License](LICENSE-MIT) and the [Apache License, Version 2.0](LICENSE-APACHE),
without additional terms or conditions. Recipients may choose either license
(`MIT OR Apache-2.0`).

Please submit only material you have the right to contribute under these
terms. Identify the source and license of any third-party material in your
pull request.
