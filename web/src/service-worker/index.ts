import { self } from '$app/service-worker';
import { tabOf, type Attention } from '#lib/attention.ts';
import { projectId } from '#lib/host.ts';

self.addEventListener('install', () => self.skipWaiting());

self.addEventListener('push', (event) => {
	const item: Attention = event.data?.json();
	const data = item.projectId ? { ...item, projectId: projectId(item.projectId, item.host) } : item;
	event.waitUntil(self.registration.showNotification(`${item.label} — ${item.status}`, { data }));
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
		if (item.projectId) query.set('project', item.projectId);
		await self.clients.openWindow(`/?${query}`);
		return;
	}
	await client.focus();
	client.postMessage(item);
}
