import { image, mediaKind } from '#lib/files.svelte.ts';
import File from '~icons/ph/file?raw';
import FileCode from '~icons/ph/file-code?raw';
import FileImage from '~icons/ph/file-image?raw';
import FileAudio from '~icons/ph/file-audio?raw';
import FileVideo from '~icons/ph/file-video?raw';
import FilePdf from '~icons/ph/file-pdf?raw';
import FileText from '~icons/ph/file-text?raw';
import GitDiff from '~icons/ph/git-diff?raw';

const icons = new Map<string, string>([
	['.ts', FileCode], ['.mts', FileCode], ['.cts', FileCode], ['.tsx', FileCode],
	['.js', FileCode], ['.mjs', FileCode], ['.cjs', FileCode], ['.jsx', FileCode],
	['.py', FileCode], ['.pyi', FileCode],
	['.css', FileCode], ['.html', FileCode],
	['.svg', FileImage], ['.xml', FileCode],
	['.json', FileCode], ['.jsonc', FileCode], ['.jsonl', FileCode], ['.jsonld', FileCode], ['.webmanifest', FileCode],
	['.md', FileText], ['.markdown', FileText],
	['.rs', FileCode], ['.yaml', FileCode], ['.yml', FileCode],
	['.sh', FileCode], ['.bash', FileCode], ['.zsh', FileCode],
	['.toml', FileCode], ['.dockerfile', FileCode], ['Dockerfile', FileCode],
	['.diff', GitDiff], ['.patch', GitDiff],
	['.svelte', FileCode], ['.astro', FileCode], ['.vue', FileCode]
]);

export function fileIcon(path: string): string {
	const name = path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1);
	const dot = name.lastIndexOf('.');
	const ext = dot > 0 ? name.slice(dot).toLowerCase() : '';
	const matched = icons.get(name) ?? (ext ? icons.get(ext) : undefined);
	if (matched) return matched;
	const media = mediaKind(path);
	return image(path) ? FileImage : media === 'audio' ? FileAudio : media === 'video' ? FileVideo : /\.pdf$/i.test(path) ? FilePdf : File;
}
