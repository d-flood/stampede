import type { HostInfo, Tool } from '#lib/paths.ts';

type Feature = Tool | 'cloud-hosts' | 'desktop';

export function supports(host: HostInfo, feature: Feature): boolean {
	switch (feature) {
		case 'terminals':
		case 'dev-browser':
			return host.tools.includes(feature);
		case 'language-servers':
			return host.os !== 'windows' && host.tools.includes('language-servers');
		case 'cloud-hosts':
		case 'desktop':
			return host.os !== 'windows';
	}
}
