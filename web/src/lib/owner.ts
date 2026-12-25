/** What a Chat or Terminal belongs to: a Project, an Assistant, or the Drawer. */
export type Owner = { project: string } | { assistant: string } | 'drawer';

/** The key Chats and Terminals are filed under: their Project's id, their Assistant's behind a prefix, or `drawer`. No Project id can be either of the last two. */
export const DRAWER = 'drawer';
const ASSISTANT = 'assistant:';

export function ownerKey({ owner }: { owner: Owner }): string {
	if (owner === DRAWER) return DRAWER;
	return 'assistant' in owner ? assistantKey(owner.assistant) : owner.project;
}

export function assistantKey(id: string): string {
	return ASSISTANT + id;
}

export function projectOf({ owner }: { owner: Owner }): string | undefined {
	return owner !== DRAWER && 'project' in owner ? owner.project : undefined;
}

/** What the Drawer shows under a key it holds, rather than a Project. */
export function drawerPlace(key: string): 'Drawer' | 'Home' | undefined {
	return key === DRAWER ? 'Drawer' : key.startsWith(ASSISTANT) ? 'Home' : undefined;
}
