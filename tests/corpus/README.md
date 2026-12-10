# Java corpus

Each `.txt` file is one case: one Java language feature, in a few small files, with the types and the edges that
`larch facts` must find, and the files that must not parse. The rules are in `docs/plan.md` ("Java rules").

Format:

```
# What the case checks. Lines with # are comments.
=== p/Thing.java
package p;
public class Thing { }
=== q/User.java
package q;
import p.Thing;
public class User { Thing thing; }
--- types
p.Thing: class, m, main
q.User: class, m, main
--- edges
q.User -> p.Thing: field
```

- `=== PATH` starts a file. A path without a `src/` folder goes in a module `m` as main code:
  `m/src/main/java/PATH`. A path that starts with `src/` is in the root module, `.`.
- `--- types` lists all types of the case: `FQN: KIND, MODULE, main|test`. The kinds are `class`,
  `abstract class`, `interface`, `enum`, `record`, `annotation`. Each case has this section.
- `--- errors` lists the files that must not parse, one path on each line (the same path rule as `===`). Without
  this section, every file must parse.
- `--- edges` lists all edges of the case: `SOURCE -> TARGET: KIND, KIND`. The kinds are `extends`, `implements`,
  `field`, `signature`, `body`, `creates`, in this order. `(none)` means no edges.
- A comment with `known:` marks a result that differs from the Java compiler. Larch reads syntax only, so it cannot
  see everything that the compiler sees. The case fixes the result, so that a change to it is a choice, not an
  accident.
