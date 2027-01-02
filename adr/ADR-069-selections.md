# ADR-069: A Selection Is Part of the Document, and the Engine Holds It as Pixels

Status: Approved
Date: 2027-01-01
Owners: Rihoj
Approvers: Rihoj

## Context

Tyrian needs selections: rectangle, ellipse and lasso, combined, softened, and turned into masks and back (#349). Later ones select by colour (#352) and move what is selected (#351). Every user action has to be a typed command, an edit stack has to save and reload as a recipe, and strokes are painted again from their points when a document opens (ADR-059, ADR-063).

Three questions are expensive to answer differently later: whose a selection is, what it is made of, and how the window gets to draw it.

| Option | For | Against |
| --- | --- | --- |
| Part of the document: each change is an edit | Undo, saving and recipes work as for everything else; a stroke painted again has the selection it was made under | Selecting adds steps to the history |
| Part of the window, as the tool in hand | The history holds only what changes pixels | A recipe or workflow cannot select; a saved stroke would need the selection copied into it |

| Option | For | Against |
| --- | --- | --- |
| One number per pixel | Soft edges, colour selections and masks need nothing more; one rule for how it limits a stroke | 24 MB for a 24 MP document at 8 bits |
| Shapes | Small, sharp at any size | Cannot hold what #352 selects; each engine would have to draw them alike |

## Decision

- What is selected belongs to the document. Each change is an edit: undone, saved, and written to a recipe as the command that made it. The pixels are never saved, they are worked out again.
- The raster port holds a selection as one number from 0 to 1 per pixel of the canvas, at the document's depth. Strokes and fills change each pixel as much as it is selected. No selection means that everything can be changed, which is not the same as selecting nothing.
- A stroke keeps the selection it was made under. Changing the selection later does not change it.
- An app names its commands for a rectangle, an ellipse, a lasso and for dropping the selection in its manifest (app interface 1.6). Hadal's four tools run them, so the tools work for every app that selects, and nothing in Hadal names an app.
- The app sends Hadal the outline as closed loops along pixel edges, where a pixel is at least half selected. Hadal draws it on the canvas, with the graphics card, over the picture.

## Consequences and Tradeoffs

- Selecting is in the history, so Undo after a stroke and a new selection first undoes the selection. Photoshop and GIMP do the same.
- A selection is worked out again when a document opens. Growing one by hundreds of pixels takes seconds on 24 MP, and then again on opening.
- The outline leaves out what is less than half selected. A very soft selection can have none at all, though strokes inside it still show faintly.
- An outline has at most 2^18 corners. Noise loses its smallest loops in the drawing, not in the selection.
- An app built for an older interface has no selection tools, and nothing else changes for it.

## Open Questions

- The selection drops when the canvas changes its size or turns. Taking it along could come later without changing a saved file.

## Related

- ADR-048 (raster port), ADR-059 (strokes are points), ADR-062 (apps are programs), ADR-063 (painted tiles in documents)
- `docs/design-raster-port.md` "Selections and fills", `docs/design-app-interface.md` "Selections"
- #349, #351, #352
