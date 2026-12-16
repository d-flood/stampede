import { LanguageDescription, LanguageSupport, StreamLanguage, type StreamParser } from '@codemirror/language';
import type { Extension } from '@codemirror/state';

type Load = () => Promise<LanguageSupport>;
type Language = { extensions: string[]; filenames?: string[]; load: Load; servers?: string[] };

const stream = <T>(parser: StreamParser<T>) => new LanguageSupport(StreamLanguage.define(parser));

const javascript = (options: { typescript?: boolean; jsx?: boolean }): Load => async () =>
	(await import('@codemirror/lang-javascript')).javascript(options);
const markdown: Load = async () => {
	const [{ markdown, markdownLanguage }, { yamlFrontmatter }, { footnotes }] = await Promise.all([
		import('@codemirror/lang-markdown'),
		import('@codemirror/lang-yaml'),
		import('#lib/markdown-editor')
	]);
	return yamlFrontmatter({ content: markdown({ base: markdownLanguage, codeLanguages, extensions: [footnotes] }) });
};
const xml: Load = async () => stream((await import('@codemirror/legacy-modes/mode/xml')).xml);
const shell: Load = async () => {
	const { shell } = await import('@codemirror/legacy-modes/mode/shell');
	return stream({
		...shell,
		token(stream, state) {
			const style = shell.token(stream, state);
			if (style === 'builtin') return 'variableName.function';
			if (style) return style;
			if (/^[|&;()<>]+$/.test(stream.current())) return 'operator';
			if (/^[\w./-]+$/.test(stream.current()) && /(?:^|[|;&(])\s*$/.test(stream.string.slice(0, stream.start))) {
				stream.eatWhile(/[\w./-]/);
				return 'variableName.function';
			}
			return null;
		}
	});
};

// Keys double as LSP language IDs for entries with servers.
const languages: Record<string, Language> = {
	typescript: { extensions: ['ts', 'mts', 'cts'], load: javascript({ typescript: true }), servers: ['typescript', 'eslint'] },
	typescriptreact: { extensions: ['tsx'], load: javascript({ typescript: true, jsx: true }), servers: ['typescript', 'eslint'] },
	javascript: { extensions: ['js', 'mjs', 'cjs'], load: javascript({}), servers: ['typescript', 'eslint'] },
	javascriptreact: { extensions: ['jsx'], load: javascript({ jsx: true }), servers: ['typescript', 'eslint'] },
	python: { extensions: ['py', 'pyi'], load: async () => (await import('@codemirror/lang-python')).python(), servers: ['python', 'ruff'] },
	css: { extensions: ['css'], load: async () => (await import('@codemirror/lang-css')).css() },
	html: { extensions: ['html'], load: async () => (await import('@codemirror/lang-html')).html() },
	svg: { extensions: ['svg'], load: xml },
	xml: { extensions: ['xml'], load: xml },
	json: { extensions: ['json', 'jsonc', 'jsonl', 'jsonld', 'webmanifest'], load: async () => (await import('@codemirror/lang-json')).json() },
	markdown: { extensions: ['md', 'markdown'], load: markdown },
	rust: { extensions: ['rs'], load: async () => (await import('@codemirror/lang-rust')).rust() },
	yaml: { extensions: ['yaml', 'yml'], load: async () => (await import('@codemirror/lang-yaml')).yaml() },
	shell: { extensions: ['sh', 'bash', 'zsh'], load: shell },
	toml: { extensions: ['toml'], load: async () => stream((await import('@codemirror/legacy-modes/mode/toml')).toml) },
	dockerfile: {
		extensions: ['dockerfile'],
		filenames: ['Dockerfile'],
		load: async () => stream((await import('@codemirror/legacy-modes/mode/dockerfile')).dockerFile)
	},
	diff: { extensions: ['diff', 'patch'], load: async () => stream((await import('@codemirror/legacy-modes/mode/diff')).diff) },
	svelte: { extensions: ['svelte'], load: async () => (await import('@replit/codemirror-lang-svelte')).svelte(), servers: ['svelte', 'eslint'] },
	astro: { extensions: ['astro'], load: async () => (await import('./astro.ts')).astro(), servers: ['astro', 'eslint'] },
	vue: { extensions: ['vue'], load: async () => (await import('@codemirror/lang-vue')).vue() }
};

const lookup = new Map(
	Object.entries(languages).flatMap(([name, { extensions, filenames = [] }]) => [
		...extensions.map((extension) => [`.${extension}`, name] as const),
		...filenames.map((filename) => [filename, name] as const)
	])
);

const codeLanguages = Object.entries(languages).map(([name, { extensions, load }]) => LanguageDescription.of({ name, alias: extensions, load }));

export function languageOf(path: string): string | undefined {
	const name = path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1);
	return lookup.get(name) ?? lookup.get(name.match(/\.[^.]+$/)?.[0].toLowerCase() ?? '');
}

export function fenceLanguage(info: string): string | undefined {
	return LanguageDescription.matchLanguageName(codeLanguages, info)?.name;
}

export function syntax(name: string | undefined): Promise<Extension> {
	return name ? languages[name].load() : Promise.resolve([]);
}

export function language(path: string): Promise<Extension> {
	return syntax(languageOf(path));
}

export function languageServers(path: string): [servers: string[], languageId: string] | undefined {
	const name = languageOf(path);
	const servers = name && languages[name].servers;
	return name && servers ? [servers, name] : undefined;
}

export { fileIcon } from '#lib/editor/file-icon.ts';
