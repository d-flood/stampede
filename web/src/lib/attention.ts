/** `projectId` is absent for a Chat in the Drawer. */
export type Attention = { projectId?: string; host?: string; label: string; status: 'waiting' | 'done'; since?: number; why?: { text: string; code?: string }; failed?: true } & ({ chatId: string } | { epic: string } | { terminalId: string });

export type Marks = { unseen: boolean; failed: boolean };

export function chatMarks(items: Attention[]): Map<string, Marks> {
	return new Map(items.flatMap((item): [string, Marks][] => ('chatId' in item ? [[item.chatId, { unseen: item.status === 'done', failed: !!item.failed }]] : [])));
}

export function tabOf(item: Attention): string {
	return 'terminalId' in item ? item.terminalId : 'chatId' in item ? item.chatId : `epic:${item.projectId}:${item.epic}`;
}
