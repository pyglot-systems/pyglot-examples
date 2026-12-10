# Contributing

Contributions are welcome as issues, examples, documentation, and tests. By intentionally submitting a contribution for inclusion, you offer it under the same alternatives as the repository: **MIT OR Apache-2.0**. You retain copyright in your contribution. Submit only material you have the right to contribute, and identify third-party material or additional attribution requirements.

Keep examples self-contained and reproducible with the published Pyglot Git dependency. Prefer conventional public language examples, document relevant limitations, and add an automated test or check for each runnable example.

Run the workspace checks from the repository root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
```

`crates/kaleidoscope` is a standalone package with its own lockfile, not a workspace member, so the
workspace command does not run it: `cd crates/kaleidoscope && cargo test --locked`.
