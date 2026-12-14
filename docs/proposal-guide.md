# Proposals: the guide for an agent

A proposal is a planned architecture change: types added, moved and removed, and dependencies added and removed.
Larch keeps it as versions in `.larch/proposals/<name>/` of the working tree. The page shows it as a map of its own,
and compares it with what you built. The format and all commands come after this guide.

Run each command in the working tree as `larch proposal <command> --name NAME`.

## Plan

1. Talk with the user about the change. Write the plan as a version file in the format below. Keep the file in a
   scratch place, not in the proposal folder.
2. Before you save, find what the change does outside the types that it names:
   - At the base, search the whole repository for each name that you remove, move or rename: the type, its
     constants, and their text values (setting keys, metric names, file names, flags). Each hit is a place that
     changes too. Name it in an item, or in the summary.
   - Look at several earlier commits that made the same kind of change (for example, removed a setting). List the
     files that they changed besides the obvious ones. One commit can mislead you.
   - End the summary with these three lines. Write "none" when there is nothing; never leave a line out:
     `Outside the code:` config keys and defaults, stored data and file formats, protocols, public API, metric
     names, command-line flags, docs. `Migration:` how existing users, configs and data move to the new state.
     `Resources:` memory, threads, connections or disk that the change frees or takes.
3. Save each change with a note: `larch proposal save --file F --note "what changed and why" --name NAME`. Each save
   is a new version. Never change an old one.
4. Keep the ids of the items that stay. Add a `split` when the work goes into more than one pull request.
5. Run `larch proposal agree` only when the user says that the plan is agreed. Run
   `larch proposal restore vN --note "..."` only when the user asks to go back to an earlier version.
6. The user sees the plan on the page of `larch serve` in the working tree. Each version is a step of the plan, so
   the user can see what a new version changed. An open plan shows a new version at once.

## Build

1. Work from the agreed version. When no version is agreed, ask the user. Do not use the latest version.
2. After each step, run `larch proposal check --name NAME`. Read the groups: what is done, what is still planned,
   what you did that the plan does not name, the changed types that no item names, and the other files that
   changed. A change that is not connected to the plan, or a file that the plan does not cover, needs a note
   (step 3) or a new version of the plan.
3. When the code differs from the plan, run `larch proposal note --item ID "the reason"` at that time. For a change
   that no item names, use the nearest item.
4. When you give a planned type another name, run `larch proposal realized --item ID --as FQN`.
5. Never edit a version file, `index.json` or `notes.jsonl` by hand. Use the commands. When the plan must change,
   tell the user and save a new version.
