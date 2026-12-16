import { clearDraft } from '#lib/chat/questions.ts';
import { claimPrefetchedChat, type Capabilities, type Device, type Request, type ServerMessage, type SideProgress, type SideQuestion } from '#lib/device.svelte.ts';

/** What attaching a Chat delivers, shared by every holder of that Chat on one Device. */
export class Attachment {
	attached = $state(false);
	requests = $state<Request[]>([]);
	capabilities = $state<Capabilities>({ ready: false, models: [], efforts: [], speeds: [], ultracode: false, modes: [], commands: [], forks: false, rewinds: false, compacts: false, sideQuestions: false });
	side = $state.raw<{ thread: SideQuestion[]; progress?: SideProgress }>({ thread: [] });
	holders = 0;
	readonly close: () => void;

	constructor(device: Device, chatId: string, buffered?: ServerMessage[]) {
		const handle = (message: ServerMessage) => {
			switch (message.type) {
				case 'hello':
					this.attached = false;
					device.send({ type: 'chat.attach', chatId });
					break;
				case 'chat.items':
					if (message.chatId !== chatId) break;
					this.attached = true;
					this.requests = [];
					break;
				case 'chat.request':
					if (message.chatId === chatId) this.requests = [...this.requests.filter(({ id }) => id !== message.request.id), message.request];
					break;
				case 'chat.resolved':
					if (message.chatId !== chatId) break;
					clearDraft(message.requestId);
					this.requests = this.requests.filter(({ id }) => id !== message.requestId);
					break;
				case 'chat.capabilities':
					if (message.chatId === chatId) this.capabilities = message.capabilities;
					break;
				case 'chat.sideQuestions':
					if (message.chatId === chatId) this.side = { thread: message.thread, progress: message.progress };
					break;
			}
		};
		if (buffered) for (const message of buffered) handle(message);
		this.close = device.listen({ message: handle });
	}
}

const held = new WeakMap<Device, Map<string, Attachment>>();

/** Holds a Chat attached on a Device. The Host keeps one attachment per Device, so only the first holder attaches. */
export function attach(device: Device, chatId: string): Attachment {
	let chats = held.get(device);
	if (!chats) held.set(device, (chats = new Map()));
	let attachment = chats.get(chatId);
	if (!attachment) {
		const prefetched = claimPrefetchedChat(device, chatId);
		attachment = new Attachment(device, chatId, prefetched?.buffered);
		chats.set(chatId, attachment);
		if (!prefetched?.sent) device.send({ type: 'chat.attach', chatId });
	}
	attachment.holders++;
	return attachment;
}

/** Lets go of a Chat; the Device detaches it once its last holder has. */
export function detach(device: Device, chatId: string) {
	const chats = held.get(device);
	const attachment = chats?.get(chatId);
	if (!chats || !attachment || --attachment.holders) return;
	attachment.close();
	chats.delete(chatId);
	device.send({ type: 'chat.detach', chatId });
}
