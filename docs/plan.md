# Plan

Larch shows the changes of a branch or a stack of pull requests as an architecture map with a timeline.

## Steps

1. **`larch facts`**: the types and the class-to-class edges of one commit of a Java repository. This document
   describes this step.
2. `larch index`: positions, change events and selections of a stack. A change corpus (a file before and after a
   change, with the expected events) comes first.
3. `larch serve` with a static timeline, and the UI.
4. Live mode, flows, proposals, the plugin.
5. The incremental model: a graph that updates in place, and delta events to the UI.

Each step ends when its tests pass. The tests come before the code.

## Step 1: `larch facts`

```
larch facts --repo DIR --at REV
```

It prints JSON to stdout, sorted, so two runs give the same text:

```json
{
  "commit": "<full SHA>",
  "types": [{ "fqn": "p.Thing", "kind": "class", "path": "m/src/main/java/p/Thing.java", "module": "m", "test": false }],
  "edges": [{ "source": "q.User", "target": "p.Thing", "kinds": ["field"] }],
  "files": { "m/src/main/java/p/Thing.java": { "error": null } }
}
```

- `types`: sorted by `fqn`. `kind` is `class`, `abstract class`, `interface`, `enum`, `record` or `annotation`.
- `edges`: sorted by `source`, then `target`. `kinds` in this order: `extends`, `implements`, `field`,
  `signature`, `body`, `creates`.
- `files`: each Java source file that was read, sorted by path. `error` is absent or null, or a short text when
  the file does not parse. Other fields of a file are free: they belong to the analyser and are not compared.
- `types` and `edges` are the contract. The tests compare them, and the `error` of each file.

### Crates

| Crate | Role | I/O |
|---|---|---|
| `larch-core` | The model that does not depend on the language: types, edges, edge kinds. Later: the timeline and the change events. | none |
| `larch-java` | The Java analyser: tree-sitter-java, the facts of each file, the resolution to edges. | none |
| `larch` | The CLI: git, the cache, the commands. | yes |

The core and the analysers read no files and start no processes. Git access and the cache go behind small
interfaces that the CLI gives them. The same code can then run as WebAssembly later.

### The analyser boundary

An analyser gets the files of one commit (path, blob ID, and a way to read the bytes of a blob) and gives back:

- the types: FQN, kind, path, module, main or test;
- the edges between those types, with their kinds;
- for each file, an error or none.

The analyser owns everything between: the facts of each file, their cache (keyed by blob ID and the analyser
version), and the resolution of names. The reason: resolution depends on the language. Java resolves names with
imports and packages over the whole tree. Another language can need a compiler library. The core sees only the
result.

Step 2 adds what change events need from the analyser: for each type, the members that others can see and a
fingerprint of the body. The change corpus decides what counts as a change.

### Java rules

Larch reads syntax only. It does not compile the code, so some results differ from the Java compiler. The corpus
marks those places with `known:`, so that a change to them is a choice, not an accident.

**Files.** A file is read when its path is `[MODULE/]src/(main|test|integration)/java/....java`. The module is the
folder before `src/`, or `.` when `src/` is at the root. `main` is main code; `test` and `integration` are test
code.

**Parse errors.** A file with a syntax error gives no types. tree-sitter reads past errors and gives a part of the
tree: Larch does not use that part.

**Types.** Only top-level types are types. A nested, local or anonymous type belongs to its top-level type. When two
files declare the same FQN, the first in path order wins, but main code wins over test code.

**References.** Each class type written in a top-level type (also in its nested, local and anonymous types) is a
reference, with its name as written: `Thing`, `Outer.Inner` or `p.Thing`. The parts before the name (`p` in
`p.Thing`) are not references of their own. Its kind comes from where it is written:

- In the `extends` list of a class or interface: `extends`. In the `implements` list of a class, enum or record:
  `implements`. A type argument in those lists (`Bar` in `extends Base<Bar>`) is `signature`.
- Otherwise, go up from the reference. The first of these decides: an expression or a statement gives `body`; a
  field declaration gives `field`; a method, a constructor, an annotation member or a type declaration gives
  `signature`.
- An annotation is `body`.
- Access through a type name is `body`: the scope of a method call, a field access or a method reference, when it
  is a simple name that starts with a capital letter (`Util.run()`), or a qualified name of lowercase parts and
  then a capital (`p.Util.run()`).

**Resolution.** For each reference, take its first part:

1. The name of the type itself, or a name declared anywhere in the top-level type (a nested type, a type
   parameter): the type itself. No edge.
2. A lowercase first part with more parts after it: a full name. Use the longest prefix that is a known type.
3. A single-type import with that simple name: the import, plus the rest of the reference. Use the longest prefix
   that is a known type.
4. A type with that name in the same package.
5. The wildcard imports, in their order: the first that gives a known type.
6. Otherwise no edge (`java.lang`, the JDK, libraries, generated code, a nested type inherited from a supertype).

**Other edges.**

- `creates`: added to an edge when the type has `new X(...)` and `X` is the simple name of the target.
- A static import (`import static p.Util.run`, or `p.Util.*`) gives a `body` edge from each type of the file to the
  type that holds the member.
- An edge from a type to itself is dropped.

### Tests

- **The corpus** (`tests/corpus/`): one case for each Java feature, with the expected types, edges and files that
  must not parse. The format is in its README. `cargo test` runs it. A change to the rules gets a case.
- **A black-box run:** the corpus also runs against the `larch` binary, through git repositories that the test
  builds. This checks the CLI, git access and the cache, not only the analyser.
- **Large repositories:** `facts` on a large open-source Java repository finds what small cases miss. A new case
  in the corpus then keeps each fix.

### Decisions

- Git through the `git` command. A library (for example `gix`) can come later, behind the same interface.
- tree-sitter with the `tree-sitter-java` grammar, patched (see "The grammar").
- `serde_json` for JSON. `clap` for the command line.
- The cache folder: `LARCH_CACHE`, or `~/.cache/larch/` when it is not set. Entries are keyed by blob ID and the
  analyser version, so one folder serves all repositories.

### The grammar

The `tree-sitter-java` release (0.23.5, the latest) cannot parse some Java 21 syntax: a record pattern with a
qualified type, `final` in a type pattern, several underscores in a number literal, and `try (this)`. A file with
such syntax would give no types. Larch therefore uses a patched copy of the grammar in `vendor/tree-sitter-java/`
(MIT license). Its README lists the changes and how to regenerate the parser. The fixes can go upstream later.
