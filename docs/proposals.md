# Proposals

A proposal is a planned architecture change: types added, moved and removed, and dependencies added and removed. An
agent writes it with the user before the code. The page shows the plan as a map of its own, and compares it with
what was built.

## The proposal folder

`<working tree>/.larch/proposals/<name>/`, one folder for each proposal:

- `v001.json`, `v002.json`, ...: one file for each version. No command changes or deletes a version file. Do not
  edit one by hand: save a new version with `larch proposal save`.
- `index.json`: the number, the date and the note of each version, and the number of the agreed version (none until
  the user agrees a version).
- `notes.jsonl`: one note on each line: `date`, `item` (an item id), `kind` (`note` or `realized-as`), `text`, and
  for `realized-as` the real FQN in `fqn`.

These files are source data: nothing makes them again. Keep them in the repository.

`larch index` and `larch serve` read them from `.larch/proposals/`, or from `--proposals DIR`. A proposal binds to
the timeline when the branch of the version that counts is the checked-out branch (with `--proposals`, also the head
branch of the top pull request). When two proposals name that branch, the first in name order binds. The page lists all proposals and opens any of them on its own base. Only the
compare with the code needs the branch.

A pull request can add files to these folders, so Larch reads them with care:

- It does not follow a symbolic link in the repository on the way to the proposals folder: not `.larch`, not
  `.larch/proposals`, and not a proposal folder. This is also true for a link that you made yourself and that git does
  not track, as a pull request can add the same link. A link outside the repository, such as `/tmp` on macOS, is
  followed.
- Each file must be a regular file of at most 4 MiB, and not a link.
- A proposal name is one folder name: not empty, not first a `.`, no `/` or `\`, and not last `.lock`.

## The version file

```json
{
  "title": "Give the basket its own pricing",
  "base": "<the SHA of the base commit>",
  "branch": "feat/basket-pricing",
  "summary": "Why the change, in a few lines.",
  "items": [
    {"id": "a1", "op": "add", "type": "org.example.shop.BasketPricing", "kind": "class",
     "why": "One owner for prices."},
    {"id": "m1", "op": "move", "type": "org.example.shop.Discount", "to": "org.example.pricing.Discount"},
    {"id": "r1", "op": "remove", "type": "org.example.shop.PriceHelper"},
    {"id": "e1", "op": "edge", "from": "org.example.shop.Basket", "to": "org.example.shop.BasketPricing",
     "kind": "uses"},
    {"id": "e2", "op": "unedge", "from": "org.example.shop.Basket", "to": "org.example.shop.PriceHelper",
     "kind": "uses"}
  ],
  "split": [
    {"name": "Add the basket pricing", "items": ["a1", "e1"]},
    {"name": "Remove the price helper", "items": ["m1", "r1", "e2"]}
  ]
}
```

- `title`, `base` (a commit, usually the merge base with the main branch), `branch` (for a stack, the top branch),
  `summary` and `items`.
- `split`: optional. Each slice names the items of one pull request. Slices match pull requests by order.
- `id`: keep the id of an item that stays in a new version. Notes refer to it.
- `why`: optional on each item.

| Op | Fields | Meaning |
|---|---|---|
| `add` | `type`, `kind` | Add a type. `kind` is the kind of type, for example `class`. |
| `move` | `type`, `to` | Move a type to the new FQN `to`. |
| `remove` | `type` | Remove a type and its dependencies. |
| `edge` | `from`, `to`, `kind` | Add a dependency from one type to another. |
| `unedge` | `from`, `to`, `kind` | Remove a dependency. |

Types are FQNs. The kinds of a dependency are `uses`, `extends` and `implements`.

## The compare

The compare looks at structure only: types added, removed and moved, and dependencies added and removed. It gives
three groups:

- Done as planned: the items that are true.
- Planned, not done: the items that are not true.
- Done, not planned: the changes of structure that no item names.

A change that is not planned follows from the plan when it has a dependency with a type that an item changes: the
type of an `add`, `remove` or `move`, or the `from` of an `edge` or `unedge` (not the `to`, which is often a type that
many types use). The others are not connected to the plan: they are the surprises.

With a split, the compare at pull request n uses the items of slices 1 to n.

## Commands

All commands take `--name NAME` and `--repo DIR` (default: the working tree of the current folder).

| Command | What it does |
|---|---|
| `larch proposal save --file F --note N --name NAME` | Check the file `F`, then save it as the next version, with the note `N`. Prints `saved vNNN`. |
| `larch proposal agree [vN] --name NAME` | Mark version `vN` as agreed; with no version, the latest. Prints `agreed vNNN`. |
| `larch proposal restore vN --note N --name NAME` | Save the content of `vN` as a new version. The old versions stay. Prints `saved vNNN`. |
| `larch proposal note --item ID TEXT --name NAME` | Add a note to item `ID`: why the code differs from it. |
| `larch proposal realized --item ID --as FQN --name NAME` | Record that the item was built under the name `FQN`. The compare then uses `FQN`. |
| `larch proposal check --name NAME [--at REV]` | Compare the version that counts (the agreed one, else the latest) with the working tree, with the changes that are not committed and the new files. With `--at REV`, compare with that commit. |
| `larch proposal guide` | Print the agent guide and this page. |

`check` runs without the server. It warns for each item that does not fit the base: an `add` of a type that exists,
or a `move`, `remove`, `edge` or `unedge` of a type that does not exist. It prints the three groups, then "Changed,
not planned": the types whose signature or body changed and that no item names. Those not connected to the plan come
by name, the others as a count for each item. Last, it lists the changed files that are not Java: the map does not
see them. A planned dependency that is not done can be one that the analyser did not find.

`check` exits 0 when it ran, and 1 when the proposal cannot be read, or the base or `--at` is not a commit. The other
commands exit 1 with a message for a wrong argument or a bad file.

Larch checks each version when it reads it: a file that someone changed by hand and that is not a good version makes
the proposal one that "cannot be read". The commands that change files wait for each other: each holds
`.larch/proposals/<name>.lock` while it runs, and writes `index.json` and version files through a rename. When a
command stops before it writes `index.json`, the next `save` writes over the version file that the index does not
name.
