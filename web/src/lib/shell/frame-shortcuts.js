if (parent !== window && parent === top) {
	const { port1, port2 } = new MessageChannel();
	const send = port1.postMessage.bind(port1);
	/** @type {[keyof KeyboardEvent, string | boolean][][]} */
	let bindings = [];
	port1.onmessage = ({ data }) => { bindings = data; };
	parent.postMessage({ type: 'stampede-shortcuts' }, '*', [port2]);

	addEventListener('pagehide', (event) => {
		if (event.isTrusted) send(null);
	});
	addEventListener('keydown', (event) => {
		if (!event.isTrusted || event.isComposing || event.defaultPrevented) return;
		const key = event.key.toLowerCase();
		const index = bindings.findIndex((pairs) => pairs.every(([name, value]) => (name === 'key' ? key : event[name]) === value));
		if (index < 0) return;
		event.preventDefault();
		event.stopPropagation();
		if (!event.repeat) send(index);
	}, true);
}
