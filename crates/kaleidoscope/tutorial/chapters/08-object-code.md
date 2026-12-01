# Chapter 8 — Compiling to object code

**LLVM source:** [Compiling to Object Code](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl08.html)  
**Status here:** not implemented.

## Objective and Pyglot boundary

The LLVM chapter adds target triple/data layout, a target machine, object-file emission, and integration with a conventional linker/host program. This is a backend and toolchain step, not a parser-generator feature. The optional LLVM feature in this crate currently parses/verifies IR and JITs a no-argument expression; the default `ir` command only prints text.

## Current command and limit

```sh
cargo run --locked -- ir '2 + 3 * 4'
```

Expected: textual LLVM IR defining `@main` and returning `14.0`. This is not an object file and does not establish a target ABI or linkability. No successful object-file command or test exists yet. The future backend boundary would call [`TargetMachine::write_to_file`](https://docs.rs/inkwell/0.11.0/inkwell/targets/struct.TargetMachine.html#method.write_to_file) with `FileType::Object`:

```rust
// API shape only; this crate does not build a TargetMachine or emit objects.
target_machine.write_to_file(&module, FileType::Object, output_path)?;
```

This single API call is documented by the pinned Inkwell version, but the surrounding target selection, object emission, and link pipeline have not been implemented or verified here.

## Future target checkpoint (not implemented)

With LLVM 23.1.x installed, a future AOT mode should accept a source file, choose/report a target triple and data layout, emit a `.o`, and link a small C harness that calls an exported Kaleidoscope function. A target result such as `average(3, 4) == 3.5` is illustrative only; function definitions currently execute in the interpreter, but function LLVM IR/JIT lowering and object output remain unimplemented.

## Exercises

- Add target initialization and an explicit target-selection policy; test a mismatch rather than silently using the host.
- Emit an object only after function/prototype code generation exists; inspect exported symbols and link a host harness.
- Document which LLVM components are optional, platform-specific, or required for reproducible cross-compilation.
