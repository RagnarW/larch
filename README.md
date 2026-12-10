# Larch

Larch shows the changes of a branch or a stack of pull requests as an architecture map with a timeline.
It shows which classes a change adds, removes, moves or changes, and which dependencies it adds or
removes, one step of the stack at a time.

Larch runs locally. The first language is Java.

Status: early. Two commands work:

- `larch facts --repo DIR --at REV` prints the types and the class-to-class edges of one commit.
- `larch changes --repo DIR --from REV --to REV` prints the change events between two commits: each type added,
  removed, moved, or changed in its signature or its code.

The plan is in [docs/plan.md](docs/plan.md).

## Build and test

```sh
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
