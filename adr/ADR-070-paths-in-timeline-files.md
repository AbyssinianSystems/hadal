# ADR-070: Exported Timeline Files Name Their Media with Full Paths

Status: Approved
Date: 2027-01-02
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-045 says that an export carries no source paths, whatever its format, and that there is no option to include them. A picture or a film is complete without them. A timeline file (OpenTimelineIO, which Moray exports) is not: it is only a list of pieces of other files, and of no use to an editor that cannot find those.

| Option | For | Against |
| --- | --- | --- |
| Full paths | Other editors and Moray find the media again, wherever the timeline file is | Whoever gets the file sees the names of the user's folders, often with the user name in them |
| File names only | ADR-045 holds without an exception | Media is found only if it is in the same folder as the timeline file; two files with the same name cannot be told apart |

Rihoj chose full paths.

## Decision

- An exported timeline file names each media file with its full path, as a `file:` URL.
- The export says so every time, in its message.
- This is the only exception to ADR-045. Every other export, films included, still carries no source paths, and no export carries history.

## Consequences and Tradeoffs

- Sharing a timeline file shares the folder names in it. The message after the export is the only warning.
- On another computer the paths lead nowhere, and the other editor has to be told where the media is.
- Moray opens its own exports with `file.open`.

## Related

- ADR-045 (exports carry no source paths, amended here), ADR-067 (video engine)
- AbyssinianSystems/moray#4
