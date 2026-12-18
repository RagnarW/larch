# Flows

A flow describes how something works, step by step. Each step names the classes that do it (its anchors). The page
shows a flow in the Flow tab, as a grid with one row for each lane and one column for each step. On the map, the
details of a commit or a pull request name the flows that it touches.

Larch reads flow files and never writes them. You write them by hand, or an agent writes them.

## Where flow files are

One JSON file for each flow, in `<working tree>/.larch/flows/`. `larch index --flows DIR` reads another folder.
A file that is not a flow gives a warning on the timeline; the other flows still show. A field that is missing or
`null` gets the default value (an empty text or list, 0, false).

A pull request can add files to this folder, so Larch does not follow a symbolic link in the repository on the way to
it (`.larch` or `.larch/flows`), also one that you made yourself, and reads only regular files of at most 4 MiB that
are not links. A link outside the repository, such as `/tmp` on macOS, is followed.

## Size limit

At most 15 steps and at most 5 lanes. Split a larger concept into two flows.

## Example

```json
{
  "id": "checkout",
  "title": "Check out a basket",
  "checkedAt": "<the SHA of a commit>",
  "paths": [
    {"id": "card", "label": "Card", "default": true},
    {"id": "voucher", "label": "Voucher", "default": false}
  ],
  "lanes": [
    {"id": "web", "name": "Web", "kind": "layer"},
    {"id": "core", "name": "Core", "kind": "layer"}
  ],
  "steps": [
    {"id": "submit", "number": 1, "title": "Submit the basket", "lane": "web", "kind": "step",
     "description": "The basket page sends the basket to the checkout service.",
     "anchors": [{"fqn": "org.example.web.BasketPage", "role": "primary"}]},
    {"id": "valid", "number": 2, "title": "Is the basket valid?", "lane": "core", "kind": "decision",
     "when": "per-run", "description": "Each item must be in stock.",
     "anchors": [{"fqn": "org.example.core.Stock", "role": "primary"}]},
    {"id": "pay", "number": 3, "title": "Take the payment", "lane": "core", "kind": "step",
     "description": "The card gateway charges the card.",
     "anchors": [{"fqn": "org.example.core.CardGateway", "role": "primary"},
                 {"fqn": "org.example.core.Money", "role": "secondary"}],
     "variants": {"voucher": {"description": "The voucher pays the total.",
                              "anchors": [{"fqn": "org.example.core.Voucher", "role": "primary"}]}}}
  ],
  "handoffs": [
    {"from": "submit", "to": "valid", "kind": "network", "carries": "the basket"},
    {"from": "valid", "to": "pay", "kind": "direct", "carries": "the total"}
  ]
}
```

## Fields

### The flow

| Field | Meaning |
|---|---|
| `id` | The id of the flow. |
| `title` | The name on the page. |
| `checkedAt` | The SHA of the commit at which a person or an agent last checked the flow against the code. Commits on the files of primary anchors after it give the drift mark. |
| `paths` | The paths through the flow. |
| `lanes` | The rows of the flow. |
| `steps` | The steps, in flow order. |
| `handoffs` | The arrows between steps. |

### Path

| Field | Meaning |
|---|---|
| `id` | The id of the path. Variants use it as their key. |
| `label` | The name in the path toggle. |
| `default` | `true` for the main path, which is drawn. Another path swaps in the variants of its steps. |

### Lane

| Field | Meaning |
|---|---|
| `id` | The id of the lane. Steps refer to it. |
| `name` | The name on the page. |
| `kind` | `thread`, `role` or `layer`: where the code runs (a thread, or a server role), or a layer of the code. |

### Step

| Field | Meaning |
|---|---|
| `id` | The id of the step, unique in the flow. Hand-offs refer to it. |
| `number` | The number on the page, 1 for the first step. |
| `title` | A short name. A decision is a question. |
| `lane` | The id of its lane. |
| `kind` | `step` (a card) or `decision` (a diamond). |
| `when` | On a decision only: `startup` (made once at startup) or `per-run` (made on each run). |
| `description` | One or two sentences: what happens. |
| `anchors` | The classes that do the step. |
| `variants` | Optional: path id → the step on that path. |

### Anchor

| Field | Meaning |
|---|---|
| `fqn` | The fully qualified name of a top-level type. |
| `role` | `primary`: a class that the step is about. Only primary anchors give the history and the drift mark of the step. `secondary`: a hub or a helper. It still shows on the map, and a missing one still shows as missing. |

### Variant

| Field | Meaning |
|---|---|
| `title` | Optional. Replaces the title of the step on this path. |
| `description` | Optional. Replaces the description of the step on this path. |
| `anchors` | The anchors of the step on this path. |

### Hand-off

| Field | Meaning |
|---|---|
| `from`, `to` | The ids of the step that hands off and the step that takes over. |
| `kind` | `direct` (a call), `timer` (a timer or an executor: another thread), `commit` (a transaction commit), `network`, `listener` (a listener or a callback), `dispatch` (by type), or `shared-state` (state that the next step reads). |
| `carries` | What goes over the hand-off. |

## Check a flow

```sh
larch flow check --repo DIR --file FILE --at REV
```

It checks the size limit, the kinds, the lane of each step, the steps of each hand-off, the path of each variant,
that `checkedAt` is a commit, and that each anchor is a type at commit `REV`. With no problem it prints the counts
and exits 0. Otherwise it prints one line for each problem, with the step or the hand-off, and exits 1. Check the
file after each change. After a new check of the flow against the code, move `checkedAt` forward.

## The flows section of the timeline

`flows` has one entry for each flow file, in file name order:

- `flow`: the flow, as in its file.
- `steps`: for each step, in flow order:
  - `anchors`: for each kept position (segment bases and pull request heads), the type id of each anchor of the step
    and of its variants. An anchor that is not a type there has no key.
  - `history`: the commits on the files of the primary anchors in the history window, newest first: the SHA
    (10 characters), the commit date, the subject, and `new` (the commit added one of the files). The file of an
    anchor is its file at the first kept position where it is a type.
  - `drift`: how many commits on the same files come after `checkedAt`, up to the end of the window. The start of
    the window does not limit them: when `checkedAt` is older than the window, the drift can be larger than the
    history. No `drift` when `checkedAt` is not a commit of the repository.
- `touched`: selection id → the ids of the steps whose anchors (primary or secondary, with variants) the selection
  touches, in flow order. A selection that touches no step has no key.

The history window ends at the base of the timeline (the base of the bottom pull request, or the merge base of a
branch) and starts 6 months before it. A stack file can pin it with `history` (`since`, an ISO time, and `until`, a
commit), so that the timeline does not change when the base branch moves.
