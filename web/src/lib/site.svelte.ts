export class OpenSite {
	constructor(public projectId: string, public path: string) {}

	get id() {
		return `site:${this.projectId}:${this.path}`;
	}

	get name() {
		return this.path.split('/').at(-1) || 'Site';
	}
}
