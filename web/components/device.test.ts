import { establish } from '#lib/device.svelte.ts';
import { savedSection } from '#lib/shell/Sidebar.svelte';
import { expect, test, vi } from 'vitest';

test('saved Sidebar sections follow their moved controls', () => {
	expect(['changes', 'history', 'search', 'compare'].map(savedSection)).toEqual(['git', 'git', 'files', 'compare']);
});

class FakeSocket {
	static readonly CONNECTING = 0;
	static readonly OPEN = 1;
	static readonly CLOSING = 2;
	static readonly CLOSED = 3;
	static dialed: FakeSocket[] = [];
	readyState = FakeSocket.CONNECTING;
	binaryType = 'blob';
	sent: unknown[] = [];
	onopen: (() => void) | null = null;
	onmessage: ((event: { data: string }) => void) | null = null;
	onclose: (() => void) | null = null;
	constructor() {
		FakeSocket.dialed.push(this);
	}
	send(data: string) {
		this.sent.push(JSON.parse(data));
	}
	close() {
		this.readyState = FakeSocket.CLOSING;
	}
	accept() {
		this.readyState = FakeSocket.OPEN;
		this.onopen?.();
	}
	say(message: object) {
		this.onmessage?.({ data: JSON.stringify(message) });
	}
}

test('a reconnecting Device redials what hangs and keeps what is getting through', () => {
	vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
	vi.stubGlobal('WebSocket', FakeSocket);
	const device = establish();
	const dials = () => FakeSocket.dialed.length;
	const latest = () => FakeSocket.dialed.at(-1)!;
	const wake = () => window.dispatchEvent(new Event('online'));
	try {
		device.open();
		latest().accept();
		latest().say({ type: 'chat.status', chatId: 'c', status: 'working' });
		vi.advanceTimersByTime(10000);
		expect(dials()).toBe(2);

		vi.advanceTimersByTime(6000 + 6000);
		expect(dials()).toBe(4);
		vi.advanceTimersByTime(2900);
		wake();
		expect(dials()).toBe(4);
		vi.advanceTimersByTime(200);
		wake();
		expect(dials()).toBe(5);
		vi.advanceTimersByTime(3000);
		expect(dials()).toBe(6);

		vi.advanceTimersByTime(5900);
		latest().accept();
		vi.advanceTimersByTime(5000);
		expect(dials()).toBe(6);
		latest().say({ type: 'hello', terminals: [], chats: [] });
		expect(device.connection).toBe('connected');
		wake();
		expect(latest().sent.at(-1)).toEqual({ type: 'ping' });
		vi.advanceTimersByTime(1500);
		expect(device.connection).toBe('reconnecting');
		FakeSocket.dialed.at(-2)!.say({ type: 'hello', terminals: [], chats: [] });
		expect(device.connection).toBe('reconnecting');
		vi.advanceTimersByTime(3000);
		expect(dials()).toBe(8);
		latest().accept();
		latest().say({ type: 'hello', terminals: [], chats: [] });
		latest().readyState = FakeSocket.CLOSED;
		latest().onclose?.();
		expect(device.connection).toBe('reconnecting');
		vi.advanceTimersByTime(500);
		expect(dials()).toBe(9);

		const kept = latest();
		kept.accept();
		kept.say({ type: 'hello', terminals: [], chats: [] });
		wake();
		vi.advanceTimersByTime(250);
		expect(dials()).toBe(10);
		kept.say({ type: 'pong' });
		expect(latest().readyState).toBe(FakeSocket.CLOSING);
		vi.advanceTimersByTime(10000);
		expect([device.connection, dials()]).toEqual(['connected', 10]);
		wake();
		vi.advanceTimersByTime(250);
		latest().accept();
		expect(kept.readyState).toBe(FakeSocket.CLOSING);
		expect(latest().sent).toMatchObject([{ type: 'hello' }]);
		latest().say({ type: 'hello', terminals: [], chats: [] });
		vi.advanceTimersByTime(10000);
		expect([device.connection, dials()]).toEqual(['connected', 11]);
		wake();
		latest().onclose?.();
		expect(dials()).toBe(12);
	} finally {
		device.close();
		vi.unstubAllGlobals();
		vi.useRealTimers();
	}
});

test('a Cloud Host gets longer to open than the Home Host', () => {
	vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
	vi.stubGlobal('WebSocket', FakeSocket);
	FakeSocket.dialed = [];
	const device = establish('cloud');
	try {
		device.open();
		vi.advanceTimersByTime(3000 + 6000 + 12000 + 23900);
		expect(FakeSocket.dialed.length).toBe(4);
	} finally {
		device.close();
		vi.unstubAllGlobals();
		vi.useRealTimers();
	}
});
