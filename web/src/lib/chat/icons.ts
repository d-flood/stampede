import type { Item, ToolCall } from '#lib/device.svelte.ts';
import type { Component } from 'svelte';
import FilePlus from '~icons/ph/file-plus';
import FileText from '~icons/ph/file-text';
import Globe from '~icons/ph/globe';
import Link from '~icons/ph/link';
import ListChecks from '~icons/ph/list-checks';
import MagnifyingGlass from '~icons/ph/magnifying-glass';
import PencilSimple from '~icons/ph/pencil-simple';
import Plug from '~icons/ph/plug';
import Robot from '~icons/ph/robot';
import ShieldCheck from '~icons/ph/shield-check';
import ShieldSlash from '~icons/ph/shield-slash';
import Terminal from '~icons/ph/terminal';
import Wrench from '~icons/ph/wrench';

export const icons: Record<ToolCall['kind'] | 'command' | 'edit' | 'write' | 'todos' | 'subagent', Component> = {
	read: FileText,
	search: MagnifyingGlass,
	fetch: Link,
	web: Globe,
	command: Terminal,
	edit: PencilSimple,
	write: FilePlus,
	mcp: Plug,
	approval: ShieldCheck,
	swarm: Robot,
	other: Wrench,
	todos: ListChecks,
	subagent: Robot
};

export function toolIcon(call: ToolCall): Component {
	return call.kind === 'approval' && call.name !== 'approved' ? ShieldSlash : icons[call.kind];
}

export function icon(item: Item): Component | undefined {
	if (item.kind === 'command') return icons.command;
	if (item.kind === 'edit' || item.kind === 'canvas') return icons[item.write ? 'write' : 'edit'];
}
