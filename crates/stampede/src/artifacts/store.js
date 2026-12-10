(() => {
	const endpoint = new URL('/__stampede/store', location.origin);
	const parsed = document.readyState === 'loading'
		? new Promise(resolve => document.addEventListener('DOMContentLoaded', resolve, { once: true }))
		: Promise.resolve();

	async function request(method, key, value) {
		if (typeof key !== 'string') throw new TypeError('An Artifact store key must be a string.');
		await parsed;
		const version = document.querySelector('meta[name="stampede-store-version"]')?.content ?? '1';
		const response = await fetch(endpoint, {
			method, mode: 'same-origin', headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify({ version, key, value })
		});
		if (!response.ok) throw new Error(await response.text());
		if (response.status !== 204) return response.json();
	}

	(window.stampede ??= {}).store = {
		get: key => request('POST', key),
		set: (key, value) => request('PUT', key, value)
	};
})();
