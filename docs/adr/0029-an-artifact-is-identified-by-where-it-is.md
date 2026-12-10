# An Artifact is identified by where it is, not by a record

An Artifact is a folder with an index page in the Project's `.stampede/artifacts` folder, in a plain folder and a repository alike. Nothing else marks it: Stampede lists that folder in the Artifacts section, leaves `.stampede` out of a plain folder's Files tree, and serves each Artifact as a Site.

- Artifacts stay ordinary files in the Project, so Snapshots and sync services reach them, and Project search does unless a repository ignores them.
- The folder is hidden because Artifacts are for use inside Stampede; sharing one outside it belongs to a future publish feature, not to where it is kept.
- A repository may list the folder in `.gitignore`; Stampede still watches it, records it in Snapshots and lists its Artifacts.
- An Agent makes one by writing there, which works the same for every Agent and needs no tool.
- Renaming or moving an Artifact in another app can't leave a stale record behind, and another Host sees the same Artifacts.
- Only the display order lives on the Host, keyed by folder name, so losing it costs only the order.
- Rejected: a record of which Project files are Artifacts, because it drifts when files move outside Stampede and doesn't travel with the folder.
- Rejected: keeping Artifacts in Stampede's storage like Canvases, because they would lose search, Snapshots and sync.
