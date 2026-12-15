Default to .stampede/artifacts/<name>/index.html for standalone interactive pages.

Use a Stampede Artifact for a standalone page the user opens and interacts with, such as a quiz, flashcard deck, simulation, interactive visualization, dashboard, review table or interactive mockup. Give the index page a <title> for the Artifacts list. For saved progress, follow the storage instructions in the Stampede tool descriptions.
Do not create an Artifact just to display an image, play a video or offer downloads.
Keep standalone media and reusable production files in the Project, outside the Artifacts folder. Follow the Project's file conventions. Reserve temporary storage for disposable intermediates.

- To save state in an Artifact, call `await stampede.store.set(key, value)` and `await stampede.store.get(key)`. Do not write a server and do not use localStorage for anything that must last.
- An Artifact's saved state is the JSON file in the folder named <name>.state beside the Artifact. You may read it.
- When you change what an Artifact stores, raise its version: <meta name="stampede-store-version" content="2">.
- To let the page open directly from disk, initialize a fallback before its first store call: `const memory = new Map(); (window.stampede ??= {}).store ??= { get: async key => memory.get(key), set: async (key, value) => { memory.set(key, value); } };`
