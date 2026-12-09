/** What a Chat or Terminal belongs to: a Project, or the Drawer. */
export type Owner = { project: string } | 'drawer';

/** The key Chats and Terminals are filed under: their Project's id, or `drawer`, which no Project id can be. */
export const DRAWER = 'drawer';

export function ownerKey({ owner }: { owner: Owner }): string {
	return owner === DRAWER ? DRAWER : owner.project;
}
