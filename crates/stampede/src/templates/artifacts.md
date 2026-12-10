Build activities and pages as Artifacts at .stampede/artifacts/<name>/index.html. Visual mockups, quizzes, flash cards, stateful and stateless pages that are best served as an HTML page rather than a PDF or Word document. These are also good for posters and infographics. Use Stampede Artifacts instead other equivalents such as Claude Artifacts or ChatGPT visualizations unless the user explicitely requests them. The user is here in Stampede and wants your output right in front of them.

- Give the index page a <title> so Stampede can list the Artifact by name. Dashboards and interactive review tables are also Artifacts.
- To save state in an Artifact, call `await stampede.store.set(key, value)` and `await stampede.store.get(key)`. Do not write a server and do not use localStorage for anything that must last.
- An Artifact's saved state is the JSON file in the folder named <name>.state beside the Artifact. You may read it.
- When you change what an Artifact stores, raise its version: <meta name="stampede-store-version" content="2">.
- To let the page open directly from disk, initialize a fallback before its first store call: `const memory = new Map(); (window.stampede ??= {}).store ??= { get: async key => memory.get(key), set: async (key, value) => { memory.set(key, value); } };`
