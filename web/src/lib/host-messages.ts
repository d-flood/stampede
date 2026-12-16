import type { Chat, ClientMessage, ServerMessage, Terminal } from '#lib/device.svelte.ts';
import { projectId, remoteId } from '#lib/host.ts';

/** Namespaces a Host's Project ids. Undefined when only the Home Host may say it. */
export function incoming(message: ServerMessage, host?: string): ServerMessage | undefined {
	if (message.type === 'projects.changed') {
		return host ? undefined : { ...message, projects: message.projects.map((project) => ({ ...project, id: projectId(project.id, project.host) })) };
	}
	if (message.type === 'hello' && !host && message.projects) {
		return { ...message, projects: message.projects.map((project) => ({ ...project, id: projectId(project.id, project.host) })) };
	}
	if (message.type === 'attention.changed' && !host) {
		return { ...message, items: message.items.map((item) => (item.projectId ? { ...item, projectId: projectId(item.projectId, item.host) } : item)) };
	}
	if (message.type === 'cloud.chats') {
		return host ? undefined : { ...message, hosts: Object.fromEntries(Object.entries(message.hosts).map(([id, chats]) => [id, chats.map((chat) => (chat.owner === 'drawer' ? chat : { ...chat, owner: { project: projectId(chat.owner.project, id) } }))])) };
	}
	if (!host) return message;
	const named = (id: string) => projectId(id, host);
	const chat = (chat: Chat) => (chat.owner === 'drawer' ? chat : { ...chat, owner: { project: named(chat.owner.project) } });
	const terminal = (terminal: Terminal) => (terminal.owner === 'drawer' ? terminal : { ...terminal, owner: { project: named(terminal.owner.project) } });
	switch (message.type) {
		case 'config.changed':
		case 'usage.changed':
		case 'attention.changed':
		case 'project.opened':
		case 'project.error':
		case 'picker.listed':
			return;
		case 'hello':
			return { ...message, terminals: message.terminals.map(terminal), chats: message.chats.map(chat) };
		case 'terminal.created':
			return { ...message, terminal: terminal(message.terminal) };
		case 'terminals.changed':
			return message.projectId ? { ...message, projectId: named(message.projectId), terminals: message.terminals.map(terminal) } : undefined;
		case 'chat.created':
		case 'chat.moved':
			return { ...message, chat: chat(message.chat) };
		case 'sessions.listed':
			return { ...message, projectId: named(message.projectId), sessions: message.sessions.map(session => (session.project ? { ...session, project: { ...session.project, id: named(session.project.id) } } : session)) };
		case 'sessions.found':
			return { ...message, results: message.results.map((found) => (found.project ? { ...found, project: { ...found.project, id: named(found.project.id) } } : found)) };
		case 'chats.changed':
			return message.projectId ? { ...message, projectId: named(message.projectId), chats: message.chats.map(chat) } : undefined;
		case 'origin.changed':
			return { ...message, trunks: Object.fromEntries(Object.entries(message.trunks).map(([id, trunk]) => [named(id), trunk])) };
		case 'lsp':
		case 'lsp.state':
			return { ...message, channel: rename(message.channel, named) };
		default:
			return 'projectId' in message && message.projectId ? { ...message, projectId: named(message.projectId) } : message;
	}
}

export function outgoing(message: ClientMessage, host?: string): ClientMessage {
	if (!host) return message;
	if (message.type === 'lsp' || message.type === 'lsp.open' || message.type === 'lsp.close') return { ...message, channel: rename(message.channel, remoteId) };
	return 'projectId' in message ? { ...message, projectId: remoteId(message.projectId) } : message;
}

function rename(channel: string, name: (id: string) => string): string {
	return channel.replace(/(?<=^lsp:)[^:]+/, name);
}
