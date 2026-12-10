# Functionality checks

Run from the examples repository root unless specified otherwise.

## Quickstart

```sh
cargo run --locked -p quickstart --bin scan_and_parse
cargo run --locked -p quickstart --bin structural_query
cargo run --locked -p quickstart --bin authored_files
cargo run --locked -p quickstart --bin lexical_identity
cargo run --locked -p quickstart --bin programmatic_spec
```

Expected, in order: `accepted {"x": 1}`; the two capture lines `key: "x"` and
`value: 1`; seven acceptance/rejection lines with byte spans and expected terminals,
two of which locate the same offending token one byte apart because the key is
non-ASCII; four token lines separating authored rule from emitted terminal; and five
token lines plus six agreement lines — the programmatic `LexicalSpec::builder()` route
recognizing the authored language identically, the native `STRING` rule reproducing the
token streams recorded from the whole-rule regex it replaced, that rule refusing a
backslash whose operand is an actual line feed while the any-scalar atom `[^]` accepts
it, both routes classifying a skip-adjacent lexical failure the same way, and dominance
declared between rule ids resolving what declaration order cannot. `cargo test --locked -p quickstart` asserts
all of it exactly, including the negative case built by removing the `KEYWORD > IDENT`
line from `crates/quickstart/language/lexical-identity.lex` — the text step 4 scans
with — so scanner construction must fail there instead of silently preferring a
rule. See the
[quickstart README](../crates/quickstart/README.md).

## Calculator and generated grammar lab

```sh
cargo run --locked -p calculator -- '2 + 3 * 4'
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
printf '%s\n' '{"values":[true,null,"λ",42]}' | cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/json.pyglot --lexer crates/pyglot-lab/grammars/json.lex --input -
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/lua54-subset.pyglot --lexer crates/pyglot-lab/grammars/lua54-subset.lex --input crates/pyglot-lab/fixtures/lua54-valid.lua
```

Expected: 14, ready grammar, accepted JSON and accepted Lua subset input.
The lab reports recognition and observations, not Lua execution or JSON values.

## Structural search

```sh
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --query '(component:Member (terminal:STRING) @key (component:Value) @value)' \
  --input crates/pyglot-lab/fixtures/editor-example.json
cargo run --locked -p pyglot-lab -- search \
  --grammar experiments/csharp-1.x/csharp1-core.pyglot \
  --lexer experiments/csharp-1.x/csharp1.lex \
  --query '(component:ClassDeclaration (terminal:IDENTIFIER) @name)' \
  --input experiments/csharp-1.x/fixtures/valid-simple.cs
cargo run --locked -p pyglot-lab -- search \
  --grammar crates/pyglot-lab/grammars/lua54-subset.pyglot \
  --lexer crates/pyglot-lab/grammars/lua54-subset.lex \
  --query '(component:LocalDecl (terminal:NAME) @name)' \
  --input crates/pyglot-lab/fixtures/lua54-valid.lua --captures-only
```

Expected: JSON member keys and values remain grouped with byte spans; the
historical C# 1.x core query captures `Calculator`; Lua extraction begins with
`total`, `hex_fraction`, `quotient`. The C# and Lua queries use their supplied
subset grammars and make no claim of complete language support.

## Visualizer

```sh
cargo run --locked -p pyglot-visualizer
```

The initial `(()())` example accepts six tokens with fourteen observations.
Inspect pilot, tokens, observer events and component tree; enable graph labels.
Try incomplete `(()` and restore the valid input. The displayed outcome must
correspond to the current input. Static candidate pi is not runtime rho;
observer events are not a full internal parser execution trace.

## Native Neovim

```sh
cargo build --locked -p pyglot-lab --features native-nvim --lib
mkdir -p target/pyglot-native/lua
install -m 755 target/debug/libpyglot_lab.so target/pyglot-native/lua/pyglot_lab.so
nvim -u NONE -i NONE -n
```

Inside Neovim:

```vim
:lua package.cpath = vim.fn.getcwd() .. '/target/pyglot-native/lua/?.so;' .. package.cpath
:lua dofile(vim.fn.getcwd() .. '/editors/neovim/pyglot-native.lua').open_workbench('json')
```

Inspect highlighting and diagnostics while editing valid and invalid JSON.
This is a full-buffer analysis prototype, not incremental parsing.

## Kaleidoscope

`crates/kaleidoscope` is a standalone package with its own lockfile and is not a member of the
examples workspace, so no `cargo test --locked --workspace` invocation from the repository root
includes it. Run its tests from its own directory:

```sh
cd crates/kaleidoscope
cargo test --locked
cargo run --locked -- run '2 + 3 * 4'
cargo run --locked -- ast '-(2 + 3) * 4'
cargo run --locked -- ir 'if 1 then 2 else 3 + 4'
cargo run --locked -- run 'var x = 1 in x = x + 2'
printf 'def square(x) x * x\nsquare(5)\n' | cargo run --locked -- repl
```

Expected: the suite passes with LLVM off, then 14, typed AST with byte
ranges, conditional IR with a phi node, 3, and 25. With compatible LLVM 23.1.x development libraries:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- jit '2 + 3 * 4'
```

Expected: passing tests and native execution result 14. LLVM lowering supports
arithmetic, comparisons and conditionals. Functions, loops and mutation remain
interpreter-only. Continue with the [nine-chapter tutorial](../crates/kaleidoscope/tutorial/README.md).
