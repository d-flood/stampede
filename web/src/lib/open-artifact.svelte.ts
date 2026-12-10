export class OpenArtifact {
	/** The page's own <title>, once the Artifact has been served. */
	title = $state<string>();

	constructor(public projectId: string, public path: string) {}

	get id() {
		return `artifact:${this.projectId}:${this.path}`;
	}

	get name() {
		return this.title || this.path.split('/').at(-1) || 'Artifact';
	}
}
