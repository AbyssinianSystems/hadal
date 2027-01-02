# ADR-068: A Picture Placed in a Document Is a Copy

Status: Approved
Date: 2026-12-31
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-063 (its open question on placing a second picture)

## Context

Tyrian can place a picture file as a layer (issue #348). ADR-063 left open whether the document then holds a copy of the file or a link to it.

| Option | For | Against |
| --- | --- | --- |
| Copy (chosen) | The document works after the file moved, changed or went. Undo, saving, crash recovery and recipes need nothing new: brush images already work like this | The document grows by the size of the file. A later change of the file does not show |
| Link | Small documents. A change of the file shows in every document that uses it | The picture is missing when the file moves or the document goes to another computer. The history no longer says what the document looks like |

## Decision

- The document holds a copy of each file that is placed in it, in `files/<hash>.<ext>` as ADR-063 has it for brush images. The same file twice is held once.
- The command names the copy. Its path parameter says so with `kept`, so any app can do the same.
- An exported recipe writes the copies to the folder beside it.
- Other path parameters stay as they are.

## Consequences and Tradeoffs

- A document grows by each picture placed in it, also if the layer is deleted while the history still has it.
- The file is copied and hashed when it is placed, on the window's thread.
- An update of the original has to be placed again.
- Links can be added later as a choice of their own. They need their own rules for a missing or changed file.

## Related

- Issue #348. ADR-063 (what a document holds), ADR-008 (paths), ADR-056 (container and journal).
