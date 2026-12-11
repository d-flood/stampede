import type { HandleClientError } from '@sveltejs/kit/hooks';

export const handleError: HandleClientError = ({ kind, error }) => {
	if (kind === 'unknown') console.error(error);
	else if (error.status !== 500) return;
	try {
		if (sessionStorage.getItem('reloadAfterError')) return;
		sessionStorage.setItem('reloadAfterError', 'true');
		location.reload();
	} catch {
		// Leave the error visible if the browser cannot remember the retry.
	}
};
