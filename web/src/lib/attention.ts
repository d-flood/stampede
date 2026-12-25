import { assistantKey, DRAWER } from '#lib/owner.ts';

/** `projectId` and `assistantId` are absent for a Chat in the Drawer. */
export type Attention = { projectId?: string; assistantId?: string; label: string; status: 'waiting' | 'done'; since?: number; why?: { text: string; code?: string }; failed?: true } & ({ chatId: string } | { epic: string } | { terminalId: string } | { automationId: string; /** The Occurrence to open. */ occurrence: number });

export type Marks = { unseen: boolean; failed: boolean };

export function chatMarks(items: Attention[]): Map<string, Marks> {
	return new Map(items.flatMap((item): [string, Marks][] => ('chatId' in item ? [[item.chatId, { unseen: item.status === 'done', failed: !!item.failed }]] : [])));
}

/** The `ownerKey` of the Tab that needs attention. */
export function placeOf({ projectId, assistantId }: Attention): string {
	return projectId ?? (assistantId ? assistantKey(assistantId) : DRAWER);
}

export function tabOf(item: Attention): string {
	return 'terminalId' in item ? item.terminalId : 'chatId' in item ? item.chatId : 'automationId' in item ? `automation:${item.automationId}:${item.occurrence}` : `epic:${item.projectId}:${item.epic}`;
}
