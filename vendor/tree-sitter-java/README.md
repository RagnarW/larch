# tree-sitter-java, patched

This folder holds the tree-sitter Java grammar, release 0.23.5 (https://github.com/tree-sitter/tree-sitter-java,
tag `v0.23.5`), under its own MIT license (`LICENSE`). Larch changes `grammar.js` so that it parses Java syntax that
the release cannot parse. `larch.patch` is the full change:

- A record pattern with a qualified type: `x instanceof Shape.Circle(var r)`.
- Modifiers in a type pattern and in a record component: `case final Circle c ->`, `Point(final int x, ...)`.
- More than one underscore between digits in every number literal: `0b0000__1000`, `0x00__FF`, `1__000`, and an
  underscore after the leading `0` of an octal literal: `0_7`.
- `this` as a resource: `try (this) { }`.

`test/corpus/java21-extra.txt` tests these changes. The other test files are the release's own.

## Regenerate

After a change to `grammar.js`, regenerate `src/` with the tree-sitter CLI of the same version as the `tree-sitter`
crate in the workspace, and run the grammar tests:

```sh
cargo install tree-sitter-cli --version 0.27.2 --locked
cd vendor/tree-sitter-java
tree-sitter generate
tree-sitter test
```

Then update `larch.patch`: the diff between the release's `grammar.js` and this one.
