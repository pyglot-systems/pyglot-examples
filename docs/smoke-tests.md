# Functionality checks

Run from the examples repository root unless specified otherwise.

## Calculator and generated grammar lab

```sh
cargo run --locked -p calculator -- '2 + 3 * 4'
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
printf '%s\n' '{"values":[true,null,"λ",42]}' | cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/json.pyglot --lexer crates/pyglot-lab/grammars/json.lex --input -
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/lua54-subset.pyglot --lexer crates/pyglot-lab/grammars/lua54-subset.lex --input crates/pyglot-lab/fixtures/lua54-valid.lua
```

Expected: 14, ready grammar, accepted JSON and accepted Lua subset input.
The lab reports recognition and observations, not Lua execution or JSON values.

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

```sh
cd crates/kaleidoscope
cargo run --locked -- run '2 + 3 * 4'
cargo run --locked -- ast '-(2 + 3) * 4'
cargo run --locked -- ir 'if 1 then 2 else 3 + 4'
cargo run --locked -- run 'var x = 1 in x = x + 2'
printf 'def square(x) x * x\nsquare(5)\n' | cargo run --locked -- repl
```

Expected: 14, typed AST with byte ranges, conditional IR with a phi node, 3,
and 25. With compatible LLVM 23.1.x development libraries:

```sh
cargo test --locked --features llvm
cargo run --locked --features llvm -- jit '2 + 3 * 4'
```

Expected: passing tests and native execution result 14. LLVM lowering supports
arithmetic, comparisons and conditionals. Functions, loops and mutation remain
interpreter-only. Continue with the [nine-chapter tutorial](../crates/kaleidoscope/tutorial/README.md).
