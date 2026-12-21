# cordl

Cordl (pardon the odd name) is a tool that parses global metadata, runtime registration and code registration information from a Unity game generated using IL2CPP.

It allows static analysis of various informations provided by IL2CPP such as class info, methods and others. Cordl offers the following generation outputs:

- C++ header only
- Rust crate
- JSON

This is a frontend for [brocolib](https://github.com/StackDoubleFlow/brocolib).

As it stands, brocolib only supports ARM instructions and is intended for Android use. This may be expanded further on.

## Usage

Requires Ubuntu 22.04 (lib6 requirement)

While this may generate headers for Android IL2CPP (or any future supported platforms), you are highly suggested to run this under WSL for convenience.

`libclang` is required for building the binary.

## Running

Find the `global-metadata.dat` and `libil2cpp.so` in your IL2CPP binary and run:

```sh
cargo run --features il2cpp_v39 -- --metadata ./global-metadata.dat --libil2cpp ./libil2cpp.so cpp
```

Change `cpp` to the target generation of your choosing. Use the `json` target if you wish to use it for other means.

### Rust bindings

For a v39 game, generate and check the crate from the repository root with matching metadata and library files.

```sh
cargo run --release --no-default-features --features rust,il2cpp_v39 -- --metadata ./global-metadata.dat --libil2cpp ./libil2cpp.so --skip-clippy rust
cd codegen-rs
cargo test --lib
cargo clippy --lib --features 'System+Collections+Generic+List_1'
```

Generation replaces `codegen-rs/src`, `Cargo.toml` and `rust-toolchain.toml`. The generated crate selects the same IL2CPP version as cordl and pins the nightly used by quest-hook-rs. The example skips the automatic all-features Clippy pass, which can require significant memory for large games. Check the features your mod uses from inside the generated crate.

Only the files of the enabled types are compiled: each `mod` line is gated by the features of the types in its file, and each namespace module by an internal `cordl_ns_*` feature that those types turn on. The generated methods and trait impls are short macro calls into helpers in `src/__cordl/`, which cordl copies from `cordl_internals_rs/glue/`. Debug builds use helpers tuned for compile time and release builds use ones that inline the cached fast path. The `release_glue` feature makes debug builds use the release helpers.

Generated bindings require a version of quest-hook-rs that exports `libil2cpp::GenericCache` and `libil2cpp::RankedArray`. If your mod also depends on quest-hook-rs, use the same Git source and IL2CPP version as the generated crate.
