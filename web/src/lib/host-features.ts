import type { HostInfo } from '#lib/paths.ts';

type Feature = 'cloud-hosts' | 'language-servers' | 'desktop';

export function supports(host: HostInfo, feature: Feature): boolean {
	switch (feature) {
		case 'cloud-hosts':
		case 'language-servers':
		case 'desktop':
			return host.os !== 'windows';
	}
}
