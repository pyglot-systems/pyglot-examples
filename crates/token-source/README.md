# Parser with a custom token source

This minimal external consumer builds a grammar-generated `ParserPlan` and supplies terminal identities directly through Pyglot's `TokenSource` interface. It intentionally has no lexer, input buffer, or source spans.

From the examples workspace root:

```sh
cargo run --locked -p token-source
```

Expected output:

```text
accepted two caller-provided terminals
```

Use this when another system already owns tokenization. For generated scanning without parser coupling, use `pyglot-lab scan`; for generated scanner + parser + semantic evaluation, continue to the [calculator](../calculator/README.md). A token source that provides no spans still supports recognition, but cannot report target-input byte locations.
