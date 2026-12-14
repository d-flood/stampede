# Snapshots keep local changes outside the Project

Stampede records eligible files before and after each Agent turn, including changes made by scripts.

- When a file matches the bytes committed at HEAD, Stampede saves its Git blob ID. Restore can use that object after HEAD moves, as long as Git still has it. Stampede leaves the repository and index untouched.
- Stampede keeps copies of local changes and untracked files in its own storage. The same approach works for Projects without Git. Unchanged files reuse existing copies.
- Smaller files get priority within the Project's copy budget. Stampede skips online-only files and caps individual copies at 50 MiB. The history budget and free disk space can still prevent a Snapshot.
- The Project shield shows coverage and skipped files. Restoring a Project leaves skipped files alone.
- Rewind uses the Agent's native Session history for messages. Only Stampede restores files, so coverage stays consistent across Agents.
- When the user chooses both, Stampede checks the message boundary and file preview, takes a safety Snapshot, then restores files before rewinding the Session. A failed file restore leaves the Session intact. If the Agent fails afterward, Stampede reports the partial result.
