import './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';

const stub = `
export async function resolve(specifier, context, next) {
	if (specifier === '$core/stores/platformDomains.svelte') {
		return { url: 'data:text/javascript,export const platformDomains = { default: "thelemail.test" };', shortCircuit: true };
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(stub));

const { deriveStage } = await import('../../web-client/packages/core/src/lifecycle/context.ts');
const { recoveryGateTarget } = await import('../../web-client/packages/core/src/recovery/gate.ts');

const dir = new URL('../../fixtures/guard/', import.meta.url);
mkdirSync(dir, { recursive: true });

const lifecycle = (stage, expiryScreenShown) => ({
	stage,
	day0: '2026-10-01T00:00:00Z',
	suspendAt: '2026-10-15T00:00:00Z',
	deletionDate: '2026-11-15T00:00:00Z',
	expiryScreenShown
});

const infos = [null];
for (const stage of ['active', 'grace', 'suspended', 'pending_deletion', 'something_new']) {
	for (const shown of [false, true]) infos.push(lifecycle(stage, shown));
}
const stages = infos.map((info) => ({ info, stage: deriveStage(info) }));

const paths = [
	['/u/0', ''],
	['/u/0/', ''],
	['/u/0/mail/inbox', ''],
	['/u/0/mail/inbox/abc', '?q=from%3Aada'],
	['/u/0/mail/l-7', '?scope=direct'],
	['/u/0/settings/account', ''],
	['/u/0/recovery', ''],
	['/u/0/recovery/', ''],
	['/u/0/recoveryx', ''],
	['/u/0/billing', ''],
	['/u/0/billing/choose', ''],
	['/u/0/lifecycle/suspended', ''],
	['/u/0/deletion-pending', ''],
	['/u/3/mail/sent', ''],
	['/u/3/recovery', '?redirect=%2Fu%2F3%2Fmail%2Fsent'],
	['/u/12/mail/inbox/a b&c', '?x=1 2']
];
const gates = [];
for (const [pathname, search] of paths) {
	const slot = Number(pathname.split('/')[2]);
	for (const recoveryEnabled of [null, false, true]) {
		gates.push({ pathname, search, slot, recoveryEnabled, target: recoveryGateTarget(pathname, search, slot, recoveryEnabled) });
	}
}

writeFileSync(new URL('cases.json', dir), JSON.stringify({ stages, gates }, null, '\t') + '\n');
console.log(`wrote ${stages.length} stage and ${gates.length} gate cases`);
