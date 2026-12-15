# The journal and undo

The journal is the record, in a drawing set's own folder, of every change set and every failed attempt (see [`CONTEXT.md`](../CONTEXT.md)). A later session, in a new process, reads it to see what was done, and undoes a change set from it as one, across every sheet it touched. It travels with the set's folder and needs no git: the folder need not be a repository.

`agentdrafter journal <drawing-set-folder | original.dwg>` prints the journal, `agentdrafter undo <drawing-set-folder | original.dwg> <change-set> [--dry-run]` undoes a change set, and `agentdrafter accept <drawing-set-folder | original.dwg>` issues the working revision ([below](#accept)), each as one line of JSON. They are thin layers over the core's `journal`, `undo` and `accept_with`, which take and return plain data (ADR-0007). For revisions of an original DWG, each original keeps its own write-ahead journal beside it under `.agentdrafter/originals/<safe-stem>/` (`docs/revisions.md#journal-undo-accept-and-issued-stamps`).

## Where it is

```
demo-set/
  .agentdrafter/
    journal.jsonl          the journal, one entry per line
    journal.lock           held, by the process adding to the journal, while it does; it holds nothing
    undo-states/           the bytes each file had before a change set wrote it, named by their SHA-256
    inconsistent.yaml      the inconsistent mark, while the set is marked
    proposals/             the proposals, one file each, <number>.json, and the lock a proposal is numbered under
```

The journal sits beside the [inconsistent mark](change-sets.md#an-inconsistent-set) and the [proposals](change-sets.md#proposals) waiting. Once a set has a journal, the `.agentdrafter` folder stays when the mark is taken away. When `accept` issues a revision, it tries to remove the `<number>.json` files of proposals that already ended, but their journal entries remain and their numbers are never reused (#205).

## What it records

The journal is written in JSON lines: one entry per line, each a JSON object, added at the end in order and never rewritten, so an agent reads it a line at a time. Each entry has a number, counted from 1, and a change set is undone by its entry's number, which the change set's reply gives as `journal_entry`.

The optional `newest_seen` on `change`, `undo` and `accept` (`--newest-seen <entry>` on the command line) must equal the last entry's number, or 0 if there is no entry yet. Every entry counts, including failed attempts. After recovery, `change` checks the number under the journal lock it holds through commit. A mismatch returns `moved_on` before the attempt begins, so it changes no drawing and takes no journal number. A dry run also checks the number.

A change set's entry, an undo's and an accept's are **written ahead** of their files (Zach's decision of 2026-11-11, [below](#a-commit-that-never-finished)): the entry is added `"state":"pending"` before any file is put in place, and a short line of its own, which names the entry and takes no number, marks it `done` once every file is in place. A failed attempt changed nothing, and is written whole, with no state.

```json
{"entry":2,"kind":"change_set","state":"pending","at":"2026-11-11T20:05:29Z","change_set":{"operations":[{"center":[5,5,0],"op":"add_circle","radius":0.5,"sheet":"DEMO-001"},{"center":[5,5,0],"layer":"note","op":"add_circle","radius":0.5,"sheet":"DEMO-002"}]},"landed_on":["DEMO-001"],"failed_on":[{"sheet":"DEMO-002","code":"unknown_name","message":"operation 1 (`add_circle`) on sheet `DEMO-002`: unknown layer `note`; the sheet's layers: 0, trim, border, notes"}],"files":[{"path":"rows.yaml","before":"7b10789f…","after":"1097fc0e…"},{"path":"dwg/DEMO-001.dwg","before":"f1982000…","after":"7cf68f86…"},{"path":".agentdrafter/inconsistent.yaml","before":null,"after":"9296004f…"}]}
{"entry":2,"state":"done","at":"2026-11-11T20:05:29Z"}
```

| Key | What it is |
|---|---|
| `entry` | The entry's number; on a line that marks an entry, the entry it marks. |
| `kind` | `change_set`, `failed_attempt`, `undo`, `accept` or `discard`. A line that marks an entry has none. |
| `state` | Where the commit of a change set, an undo or an accept got to: `pending` on the entry's own line, and `done` or `rolled_back` on the line that marks it. `agentdrafter journal` gives each entry the state it came to. An entry written before entries were written ahead has none: it was written once its files were in place. |
| `at` | When it was added, in UTC. |
| `change_set` | The change set as it was sent, with its operations and its `fixes`. |
| `landed_on` | The sheets the change set landed on. |
| `failed_on` | The sheets it failed on, each with the error's code and message. |
| `error` | Why a failed attempt refused whole did nothing: the error's code, message and field. |
| `files` | Each file the change set or the undo wrote: its path, relative to the set's folder, and the SHA-256 of its bytes `before` and `after`, `null` where there was no file. |
| `rows_folders` | For each folder named in `rows`, the rows file names it gave when this entry landed, in order. Looking back uses that list. Older entries without it read the folder from disk. |
| `folders_made` | The folders the change set made for its files, such as the output folder of a set never built. |
| `undid` | The change sets an undo undid, the newest first. |
| `pruned` | The change sets whose undo states were pruned when this one landed. |
| `objects` | Each object the change set added, changed, moved or deleted, on each sheet it landed on, by its ID, with `how`: `added`, `changed` or `deleted`. An edit to a template's object is listed on every sheet built from it, and setting a row's value lists each place on the sheet it fills. The viewer marks them. |
| `via` | The interface an accept came through: `viewer`, `cli`, `http`, `mcp` or `python`. |
| `issued` | The change sets an accept issued. |
| `failed_checks` | The failed checks an accept was told to accept despite: each one's sheet, rule, object's ID and message. |
| `revision` | Each file of the set as an accept issued it: its path, relative to the set's folder, and the SHA-256 of its bytes. |
| `guide` | The [guide](change-sets.md#guides)'s step a change set or a failed attempt was sent for, with whether it completes the step, as the core checked it before it landed: `{"guide": 1, "step": 2, "of": 4, "completes": true}`. Only the change set that completes a step names, for the steps after it, what the step made. The viewer reads it `guide step 2 of 4`. |
| `proposal` | The [proposal](change-sets.md#proposals) a change set kept, a failed attempt tried to keep, or a discard discarded, by its number. |
| `proposed_by`, `kept_by`, `discarded_by` | Who proposed it, who kept it, or tried to, and who discarded it, as `by` gave each, or the interface it came through. Only the viewer gives `drafter` or `you` ([change-sets.md](change-sets.md#proposals)). |
| `files`, on a line that marks an entry `rolled_back` | Each file the rollback put back: its SHA-256 as the rollback found it, `before`, and as it put it back, `after`. |

Keys with nothing to say are left out.

- **A change set** is recorded in the same all-or-nothing step as its files: its records, its DWGs and the mark land with their undo state and the journal's entry, or none of them does. Its entry is written pending first, its undo state is put in place next, then its files, and the entry is marked done last. A change set that lands on some sheets and fails on others is a change set: it lists both.
- **A failed attempt** changed nothing. It is a change set refused whole, such as one naming an operation that does not exist, one that failed on every sheet it touched, or one whose files could not be written, which lists every sheet it touched under `failed_on`, each with the error. It stays in the journal and is never undone.
- **A dry run** changes nothing on disk, the journal included, so it is not recorded.
- **An undo** is recorded with the change sets it undid and the files it put back. The bytes it replaces are saved as undo states first, as a change set's are, so that an undo that never finished can be rolled back; once it is done they are pruned.
- **An accept** is recorded with the interface it came through, the change sets it issued and the files it issued. It writes no file of the set.
- **A proposal kept** is recorded as the change set it lands as, with `proposal`, `proposed_by` and `kept_by`: one entry, undone and accepted as any change set (Zach's decision of 2026-11-19, J1, from a prototype card). One the set refused, on any sheet it reaches, is a failed attempt with the same keys that landed nothing, and the proposal goes on waiting; the viewer reads it as an attempt, `keep attempted by you · refused`.
- **A discard** ends a proposal without landing, and is written whole, with no state, as a failed attempt is: `{"entry":8,"kind":"discard","at":"…","proposal":3,"proposed_by":"agent (HTTP API)","discarded_by":"drafter"}`. It writes no file of the set, so nothing undoes it and an undo passes over it (J1). The viewer reads it `Discarded proposal 3 · by you`.
- **An entry rolled back** changed nothing: a rolled-back change set is not in place and cannot be undone, a rolled-back undo undid nothing, and a rolled-back accept issued nothing.

`agentdrafter journal` reads the journal back with what has become of each change set since: `undo_state` is `kept`, `pruned` or `undone`, with `undone_by` or `pruned_by` naming the entry that did it, and `issued_by` names the accept that issued it. `state` is the state each entry's commit came to, and an entry rolled back has `rolled_back`, with when (`at`) and the `files` it put back. `can_undo` lists the change sets an undo can take now: those that landed, keep their undo state and are not issued.

```json
{"ok":true,"result":{"set":"demo-set","file":"demo-set/.agentdrafter/journal.jsonl","message":"the journal records 2 change sets, 0 failed attempts and 0 undos. Change sets 1 and 2 can be undone, each with every later one","entries":[{"entry":1,"kind":"change_set","...":"...","undo_state":"kept"},"..."],"can_undo":[1,2],"kept_undo_states":50}}
```

A line that is not a journal entry, or that marks an entry no line before it holds pending, is reported as `read_failed`, with its line. A change set does not land on a set whose journal cannot be read, since it could not be undone.

## A commit that never finished

A process can be killed while it puts a change set's files in place: a closed terminal, a crash, a machine shutting down. Zach decided on 2026-11-11 how the journal recovers from that:

- **Write-ahead.** A change set's, an undo's and an accept's entry is written and synced as pending before any of the set's files are replaced, and is marked done once all are in place.
- **Roll back on the next command.** The next AgentDrafter command that reads the set finds a pending entry whose commit never finished. It puts every file back byte for byte from the saved undo state, as it was before that commit. It marks the entry rolled back in the journal, and says so in its reply. This holds for `change`, `undo`, `accept`, `journal`, `query`, `build`, `plot`, `check` and `serve`, and for every interface. Then it goes on.
- If the rollback itself cannot complete, the command refuses with an error that names the set and the entry, and changes nothing more.
- **A file changed by hand since** (Zach's decision of 2026-11-11, on review): when a file the rollback would put back was changed by hand after the kill, the rollback refuses as undo does. It changes nothing, and names the hand-edited files and the unfinished entry.

A command reads the set when its input's `set` names it, or its `source` (or `stale`'s `output`) is the set's folder or a file in it, such as `render` of a sheet's DWG, or is a DWG whose [build mark](drawing-set.md#the-build-mark-names-the-set) names the set, in an output folder outside it too; a dry run rolls back too. The rollback is in the core's registry of commands, which every interface runs its commands through, so the command line, the HTTP API with its event stream and the viewer, the MCP server and the Python library each do it, and so do the core's own `change`, `undo`, `accept` and `journal`.

```json
{"ok":true,"rolled_back":{"set":"demo-set","entry":3,"kind":"change_set","message":"entry 3 of the set's journal, a change set, was pending: the process writing it stopped before its commit finished. It was rolled back: 2 files were put back as they were before it, byte for byte, from its undo state, and the journal marks it rolled back; it changed nothing. The command then ran as asked","files":[{"file":"demo-set/templates/ansi-b.yaml","action":"restored"},{"file":"demo-set/dwg/DEMO-001.dwg","action":"restored"}]},"result":{"...":"..."}}
```

The reply's `rolled_back` comes after `ok`, whatever came of the command itself; `files` lists each file put back (`restored`) or taken away since the commit made it (`removed`). The journal gains the line that marks the entry:

```json
{"entry":3,"state":"rolled_back","at":"2026-11-11T20:06:02Z","files":[{"path":"templates/ansi-b.yaml","before":"5d1e…","after":"0c4a…"},{"path":"dwg/DEMO-001.dwg","before":"77b3…","after":"f198…"}]}
```

- **Every file comes back byte for byte**, from the undo state the commit put in place before its first file, whatever step it stopped at: a file it replaced, a file it made, which is taken away with each folder it made once empty, and a file it took away, such as the inconsistent mark. What it left beside them, new files not yet in place and old ones moved aside, named by the entry and by the file each stands for, `.agentdrafter-entry-<entry>-f<j>.tmp` and `.old` for the entry's file `j` as its `files` list it, is taken away too, and its undo state is pruned. A rollback stopped in its turn is done again by the next command.
- **A commit still running is not rolled back.** A process holds the set's journal lock, `.agentdrafter/journal.lock`, from before it writes an entry until it is marked done, and the system lets the lock go when the process ends, however it ends. A command that finds the newest entry pending waits for the lock, up to 30 seconds, and reads the journal again: only an entry still pending then was left by a process that stopped. So a viewer watching the set while an agent's change set lands sees it done, not rolled back.
- **A file changed since the commit stopped is not put back.** Each file the entry wrote must hold the bytes the entry records for it `before`, which the commit had not replaced yet, or `after`, which it had, or be missing where the commit leaves it so: one it had not made yet, one it takes away, or one it had moved aside, which waits beside it under that file's own name, `.agentdrafter-entry-<entry>-f<j>.old`, so that no file's backup can stand for another's, however alike their bytes. Anything else was changed by hand or by another program since, and the command refuses with the error `changed_by_hand`, which names the set, the entry and each such file, and changes nothing. Put each back as it was before the entry or as its commit would have left it, and the next command rolls the entry back.
- **A line of the journal written in part.** A process can stop while it writes a line, which leaves the journal's last line with no line break and no JSON. That is an append that never finished: the line is cut off, and the entry before it, if it is pending, is rolled back as above; the reply's `rolled_back` gives the line under `cut_off_line`, and when only a line was cut off, such as an entry whose process stopped before it changed any file, it has no `entry`. Only a last line can be written in part: one in the middle is left by no stop, and the journal is refused as `read_failed`, with its line, by every command on the set, `query`, `check`, `build`, `plot` and the rest as `journal` refuses it, through every interface; so is any other line that is not an entry, and a journal that cannot be read at all.
- **The journal never says done unless every file is in place.** Files are put back only while the journal holds the entry pending, so a process killed while it puts them back leaves the entry for the next command. When the line that marks an entry done cannot be written, what the journal holds decides: a done line written whole, whose sync failed and which could not be taken back, stands, since every file is in place; one taken back leaves the entry pending, and the files go back; one that may stand in part leaves the files in place, for the next command to cut the line off and roll the entry back.
- **`change`, `keep` and `undo` hold the journal lock from read through commit.** When two changes arrive together, the second to take the lock reads the files the first left behind. This protects edits to the same sheet and to different sheets that share a rows file. An undo reads the journal and the files and writes its entry under the same lock, so no change set can land in between. Only the newest entry can be rolled back.
- **When it cannot complete**, such as when an undo state it needs is missing or damaged, the command refuses with the error `rollback_failed`, which names the set, the entry and why, and puts nothing back; the entry stays pending for the next command to try again.

```json
{"ok":false,"error":{"code":"rollback_failed","message":"the drawing set `demo-set` cannot be read: entry 3, a change set, of its journal is pending, since the process writing it stopped before its commit finished, and it could not be rolled back: the undo state of demo-set/templates/ansi-b.yaml, which holds it as it was before, is missing or damaged; nothing more was changed","file":"demo-set/.agentdrafter/journal.jsonl"}}
```

A commit that fails while its process runs on, such as on a full disk, puts every file back itself, through the same restore, cuts its entry back off the journal and is recorded as a failed attempt, as before. When it cannot do either, the entry stays pending, its error says so, and the next command rolls it back.

## Undo

**Undo is a stack** (Zach's decision on [#16](https://github.com/millZach/AgentDrafter/issues/16)). Undoing a change set undoes every later change set still in place too, the newest first; there is no undo of one change set out of order. A discard between them changed no file, and is passed over; it is not undone itself (`bad_value`), and undoing the change set that kept a proposal does not bring the proposal back. Each file goes back to how it was before the oldest of them that wrote it, byte for byte: records, each of the set's [rows files](drawing-set.md#several-rows-files) a change set wrote among them, DWGs, the inconsistent mark, and a file a change set made is taken away, with each folder it made once that folder is empty. The files are put back through the same all-or-nothing step a change set lands through, with the undo's entry in the journal.

```json
{"ok":true,"result":{"set":"demo-set","dry_run":false,"journal_entry":3,"message":"undid change sets 2 and 1, the newest first, since an undo takes every later change set too: 6 files put back as they were before change set 1, byte for byte","undid":[2,1],"files":[{"file":"demo-set/templates/ansi-b.yaml","action":"restored"},"...",{"file":"demo-set/.agentdrafter/inconsistent.yaml","action":"removed"}],"folders_removed":[]}}
```

| Key | What it is |
|---|---|
| `undid` | The change sets undone, the newest first. |
| `files` | Each file put back (`restored`) or taken away because a change set made it (`removed`). |
| `folders_removed` | The folders the change sets made that the undo took away, or for a dry run would take away once empty. |
| `journal_entry` | The undo's own entry; absent for a dry run. |
| `inconsistent` | The set's mark as it stands after the undo, or would after a dry run; absent when the set is consistent. |

**The inconsistent mark is put back as it was** before the change set. Undoing the change set that failed on a sheet clears the failure it marked; undoing a later change set that fixed it brings the mark back.

**A dry run**, `--dry-run`, checks everything an undo checks and reports what it would put back, and writes nothing.

**An issued change set cannot be undone.** An undo that would take one, the change set asked for or a later one, is refused with the error `issued`, which names the accept that issued it and the interface it came through, and nothing is changed. A change set that lands after an accept can be undone, back to the accept and no further.

### A file changed by hand

Zach decided on 2026-11-11 that **undo refuses when a file was changed by hand since the change set.** Before it puts anything back, the undo compares each file it would put back with what the journal says the change sets left behind, by its SHA-256. If any differs, it changes nothing and names each file that differs. A file a change set made that someone has since taken away counts as changed. So does a file changed between two of the change sets it undoes, since putting back the older state would lose that change too.

```json
{"ok":false,"error":{"code":"changed_by_hand","message":"change set 1 cannot be undone: the undo would put back files changed since, by hand or by another program, and lose those changes: `demo-set/rows.yaml` (changed since change set 2 left it); nothing was changed","field":"change_set"}}
```

Put the file back as the change set left it and undo again, or make the change with a change set instead.

## Old undo states are pruned

Zach decided on 2026-11-11 that **old undo states are pruned so that the 50 newest change sets keep theirs.** An undo state is the saved bytes a change set's undo needs: each file it wrote, as it was before. The bytes are kept once each, named by their SHA-256, in `.agentdrafter/undo-states/`, so a file that comes back to bytes kept already takes no more room.

- When a change set lands, every change set it leaves outside the 50 newest has its undo state pruned. The landing change set's entry names them under `pruned`. Failed attempts and undos are not change sets and do not count.
- The journal still records a pruned change set, with its operations, its sheets and its files, and says its undo state was pruned (`undo_state: pruned`, `pruned_by`).
- Undoing a change set whose undo state is pruned, or one that needs a later pruned state, is refused with the error `pruned`, which says which change set's state was pruned and when, and nothing is changed.
- A change set that has been undone needs its undo state no more, so it goes too.

## Accept

Accept issues the working revision: the reviewer's accept from the viewer, or an agent's on their behalf. Zach decided on 2026-11-11 that **accept is a command like every other**, in the core's registry, so the command line, the HTTP API, the MCP server, the Python library and the viewer all reach it, and an agent can accept when the reviewer asks it to.

```
agentdrafter accept <drawing-set-folder> [--despite-failed-checks] [--newest-seen <entry>] [--dry-run] [--fonts <folder>]...
```

- **It is refused while the set is inconsistent**, with the error `inconsistent`, which says which sheets failed. Fix them, or undo the change set, first.
- **It checks every sheet first**, with the [checker](check.md), from the saved files. When checks fail, it lists them under `checks` and issues nothing: the reply is not ok, with the error `checks_failed`. A caller that has seen them accepts despite them with `despite_failed_checks` (`--despite-failed-checks`); the viewer shows them to the reviewer and asks first. The accept's entry records the failed checks it was accepted despite.
- **It marks every change set still in place issued**: each one not undone that no earlier accept issued, pruned ones among them. An issued change set cannot be undone ([above](#undo)).
- **The journal records it, with the interface it came through**, `viewer`, `cli`, `http`, `mcp` or `python`, so the reviewer can tell an agent's accept from their own. The interface is the one the command reached the core through; the input does not say it. The viewer's page reaches the core through the HTTP API, and a request it sends is the viewer's ([servers.md](servers.md#the-http-api)).
- **It records each file of the set as it issues it**, under `revision`: the settings, each rows file, in the order the set builds them, each template the rows name and the block library each names, and each sheet's DWG in the output folder. A PNG or a PDF made from those files, byte for byte, says in its stamp that it came from an issued revision, and which accept issued it ([the stamp](render.md#the-stamp)).
- **`newest_seen`** (`--newest-seen`) is the journal's newest entry the caller has looked at: the accept is refused with the error `moved_on` if the journal holds a newer one, so a change set that landed while the reviewer was deciding is not issued unseen. The viewer always sends it.
- **There is nothing to accept** when no change set has landed since the last accept and every file of the set is as it issued it: the error `nothing_to_accept`. A drawing set no change set has touched can still be accepted once: that issues the set as it was built. An unrevised original DWG has no revision to issue yet and returns `nothing_to_accept`.
- **A dry run**, `--dry-run`, checks and reports everything an accept would do, and records nothing.

```json
{"ok":true,"result":{"set":"demo-set","dry_run":false,"journal_entry":5,"via":"cli","message":"accepted: issued change sets 1 and 4, which landed on `DEMO-001`, `DEMO-002` and `DEMO-003`, and the set's 7 files, recorded in entry 5; an issued change set cannot be undone. Every check passes.","issued":[1,4],"sheets":["DEMO-001","DEMO-002","DEMO-003"],"checks":{"...":"..."},"revision":[{"path":"set.yaml","sha256":"4e78…"},"..."]}}
```

The accept's entry in the journal:

```json
{"entry":5,"kind":"accept","at":"2026-11-11T21:40:02Z","via":"viewer","issued":[1,4],"revision":[{"path":"set.yaml","sha256":"4e78…"},{"path":"rows.yaml","sha256":"7b10…"},"..."]}
```

## The set as it was at an entry

The viewer steps back through the journal and shows the set as it was just after each entry, read-only. `agentdrafter display-list <set> --entry <n>` (`entry` in the request) draws a sheet so: the set's files are rebuilt in memory from the undo states, and nothing is written. Each file a later entry wrote is as the next entry to write it found it, its bytes `before`, which the undo states hold, or the file on disk when it is still those bytes; a file no later entry wrote is as it is now. A file is named as the journal names it, by the path the set's reader and a change set both join onto the set's folder and the journal takes back off it, so a template or a rows file outside the set's folder, such as `../shared/rows.yaml`, or one written with `..`, is drawn from the bytes the journal kept, and never from the file on disk as it is now.

An entry cannot be shown once the bytes it needs are gone: when the undo state of a later change set that held a file as it was has been pruned, or that change set was undone, since the journal keeps no copy of a file as an undone change set left it. The reply is then the error `pruned`, which names the change set and why. Since only the 50 newest change sets keep their undo states, the entries before the newest pruned change set cannot be shown; the newest pruned one still can, from the undo states of the change sets after it.

## Errors

| Code | In the journal and undo it means |
|---|---|
| `unknown_name` | The journal has no entry of that number. The message lists the change sets an undo can take. |
| `bad_value` | The entry is a failed attempt, an undo, an accept or a discard, or was rolled back, or the change set was undone already. |
| `issued` | A change set the undo would take was issued by an accept. |
| `pruned` | A change set the undo needs has had its undo state pruned; or, drawing the set as it was at an entry, a file it needs is no longer kept. |
| `changed_by_hand` | A file the undo would put back was changed since the change sets left it; or, for any command on the set, a file the rollback of an entry left pending would put back was changed since its commit stopped. |
| `read_failed` | The set's settings, the journal or an undo state cannot be read, or an undo state is missing or damaged, or a line of the journal other than the last is not an entry. |
| `write_failed` | A file could not be put back; every file is as it was before the undo. |
| `usage` | The command's arguments are wrong, such as a change set that is not a number. |
| `inconsistent` | An accept: the set is inconsistent. |
| `checks_failed` | An accept: checks failed, and it was not told to accept despite them. The reply lists them, and nothing was issued. |
| `moved_on` | The `newest_seen` sent to `change`, `undo` or `accept` is behind or ahead of the newest journal entry. The refusal records nothing. |
| `nothing_to_accept` | An accept: the working revision is the one the last accept issued. |
| `rollback_failed` | Any command on the set: its journal holds an entry a commit that never finished left pending, and it could not be rolled back. Nothing more was changed. Also `display-list` with a change set, a preview, which writes nothing and so rolls nothing back, on a set whose journal holds such an entry or a last line written in part. |

## How it works

`crates/agentdrafter-core/src/change/journal.rs` holds the journal: its entries and the lines that mark them, reading it, its lock, a change set's undo state and entry, a failed attempt's entry, an accept's entry, and pruning. `undo.rs` holds the undo, `accept.rs` the accept and what a stamp says of the revision its files came from, `history.rs` the set's files as they were at an entry, and `recover.rs` the rollback of an entry a commit that never finished left pending, which the registry of commands (`src/commands.rs`) runs before a command reads the set. A change set, an undo and an accept put their files in place through `commit.rs`, which writes the entry pending first, then the undo state, then the files, and marks the entry done last, and whose `restore` puts every file back from the undo state, both for a commit that fails and for a rollback. A test-only seam stops a commit at any step, as a killed process stops, and the command line's tests kill the process there (the `test-seams` feature, which nothing that ships has). Every command on a set reads its journal whole, with the same reader as `journal`, before it runs: on forge that costs about 3 ms a megabyte of journal, 31 ms for 2,000 change sets that each list a 100-sheet template edit's objects (9.6 MB), and nothing a command can measure for a journal of a few entries. Nothing reads or runs git.

## What is not offered yet

- Redo: an undone change set is applied again by sending it again; its operations are in its entry.
- Durability through a power cut: each line of the journal and each new file is synced, but the folders are not after a file is moved into place.
- A record that was a link before a change set comes back as a file holding the same bytes, as the change set left it.
- Revisions named by letter, such as Rev B, as the picked prototype named them: an accept is known by its entry in the journal.
