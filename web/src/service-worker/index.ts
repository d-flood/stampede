import { self } from '$app/service-worker';
import { placeOf, tabOf, type Attention } from '#lib/attention.ts';

self.addEventListener('install', () => self.skipWaiting());

self.addEventListener('push', (event) => {
	const item: Attention = event.data?.json();
	event.waitUntil(self.registration.showNotification('automationId' in item ? item.label : `${item.label} — ${item.status}`, { data: item }));
});

self.addEventListener('notificationclick', (event) => {
	event.notification.close();
	event.waitUntil(open(event.notification.data));
});

async function open(item: Attention) {
	const [client] = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
	if (!client) {
		const tab = tabOf(item);
		const query = new URLSearchParams({ tab });
		if (item.projectId || item.assistantId) query.set('project', placeOf(item));
		await self.clients.openWindow(`/?${query}`);
		return;
	}
	await client.focus();
	client.postMessage(item);
}
