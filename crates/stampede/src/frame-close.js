if (parent !== window && parent === top) {
	addEventListener('keydown', (event) => {
		if (event.isComposing || event.defaultPrevented || event.ctrlKey === event.metaKey || event.altKey || event.shiftKey || event.key.toLowerCase() !== 'w') return;
		event.preventDefault();
		event.stopPropagation();
		if (!event.repeat) parent.postMessage({ type: 'stampede-close-tab' }, '*');
	}, true);
}
