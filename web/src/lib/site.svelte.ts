export class OpenSite {
	/** The page's own <title>, once the Site has been served. */
	title = $state<string>();

	constructor(public projectId: string, public path: string) {}

	get id() {
		return `site:${this.projectId}:${this.path}`;
	}

	get name() {
		return this.title || this.path.split('/').at(-1) || 'Site';
	}
}
