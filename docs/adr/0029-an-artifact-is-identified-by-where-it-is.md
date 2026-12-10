# An Artifact is identified by where it is, not by a record

An Artifact is a folder with an index page in the Project's Artifacts folder. Nothing else marks it: Stampede lists that folder in the Artifacts section, leaves it out of a plain folder's Files tree, and serves each Artifact as a Site.

- Artifacts stay ordinary files in the Project, so Project search, Snapshots, sync services and collaborators without Stampede reach them unchanged.
- An Agent makes one by writing there, which works the same for every Agent and needs no tool.
- Renaming or moving an Artifact in another app can't leave a stale record behind, and another Host sees the same Artifacts.
- Only the display order lives on the Host, keyed by folder name, so losing it costs only the order.
- Rejected: a record of which Project files are Artifacts, because it drifts when files move outside Stampede and doesn't travel with the folder.
- Rejected: keeping Artifacts in Stampede's storage like Canvases, because they would lose search, Snapshots and sync.
