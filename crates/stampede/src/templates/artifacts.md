Default to .stampede/artifacts/<name>/index.html for quizzes and visualizations.

Unless the user specifies a different format or destination, deliver a standalone visual or activity as a Stampede Artifact with an HTML index page. This includes interactive visualizations, quizzes, flashcards, simulations, dashboards, review tables, mockups, posters and infographics. Give the page a <title> so Stampede can list it. For saved progress, follow the storage instructions in the Stampede tool descriptions.

- To save state in an Artifact, call `await stampede.store.set(key, value)` and `await stampede.store.get(key)`. Do not write a server and do not use localStorage for anything that must last.
- An Artifact's saved state is the JSON file in the folder named <name>.state beside the Artifact. You may read it.
- When you change what an Artifact stores, raise its version: <meta name="stampede-store-version" content="2">.
- To let the page open directly from disk, initialize a fallback before its first store call: `const memory = new Map(); (window.stampede ??= {}).store ??= { get: async key => memory.get(key), set: async (key, value) => { memory.set(key, value); } };`
