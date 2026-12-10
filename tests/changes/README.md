# Change corpus

Each `.txt` file is one case: a few small Java files before and after a change, with the change events that
`larch changes` must find between the two commits. The rules are in `docs/plan.md` ("Change events").
`crates/larch/tests/changes.rs` builds a git repository with two commits for each case, runs
`larch changes --from HEAD~1 --to HEAD`, and compares the events.

Format:

```
# What the case checks. Lines with # are comments.
=== before p/Thing.java
package p;
public class Thing { public void run(int n) { } }
=== after p/Thing.java
package p;
public class Thing { public void run(long n) { } }
=== both p/Other.java
package p;
public class Other { }
--- changes
p.Thing: SIG run
```

- `=== before PATH` is a file in the first commit only, `=== after PATH` in the second commit only, and
  `=== both PATH` in both, with the same content. The path rule is the one of the Java corpus
  (`tests/corpus/README.md`): a path without a `src/` folder goes in `m/src/main/java/`.
- `--- changes` lists all events, one for each type: `FQN: KIND`. The kinds:
  - `ADDED`, `REMOVED`: the type is only in the second or only in the first commit.
  - `MOVED from OLD`: the type has a new FQN. git's rename detection pairs the files first; then one removed and one
    added type with the same simple name pair up.
  - `SIG NAME, NAME`: a member that other types can see (not private, and not in a private nested type) changed,
    was removed or was added, or the kind of the type changed. The names are the changed and removed members,
    sorted; a constructor is `<init>:TYPE`. Without names, members were only added, or only the kind changed.
  - `BODY`: any other change to the code of the type or its nested types. This includes the type header (the
    supertype, the interfaces, the type parameters, the modifiers, the annotations) and a nested type that is added
    or removed, also when other types can see the change.
- No event: the file did not change, or only comments, Javadoc, white space or the imports changed. `(none)` means no
  events. A type with the same name and the same file content has no event, also when its file moves to another
  module or from main to test code.
- `normal-form.txt` and `same-code.txt` show how the code is compared.
- Each case must have a `--- changes` section. The test compares sorted lists, so a duplicate event fails.
