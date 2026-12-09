/** `projectId` is absent for a Chat in the Drawer. */
export type Attention = { projectId?: string; host?: string; label: string; status: 'waiting' | 'done'; since?: number; why?: { text: string; code?: string }; failed?: true } & ({ chatId: string } | { epic: string } | { terminalId: string });

export function tabOf(item: Attention): string {
	return 'terminalId' in item ? item.terminalId : 'chatId' in item ? item.chatId : `epic:${item.projectId}:${item.epic}`;
}
