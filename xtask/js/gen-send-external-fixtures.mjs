import { core, setLocale } from './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';

globalThis.__ext = { answers: {} };

const stubs = {
	'$core/stores/auth.svelte': 'export const auth = {};',
	'$core/keystore/keystore-client': 'export const keystore = { subscribe() {} };',
	'$core/stores/accountKeys.svelte': 'export const accountKeys = {};',
	'$core/api/messages': 'export async function sendInternal() { throw new Error("unused"); }',
	'$core/api/submission':
		'export async function submitExternal() { throw new Error("unused"); } export async function uploadIntentMessage() { throw new Error("unused"); }',
	'$platform': 'export const platform = {};',
	'$core/directory/lookup': 'export async function lookupDirectory() { throw new Error("unused"); }',
	'$core/directory/verify': 'export async function verifyDirectoryLookup() { throw new Error("unused"); }',
	'$core/directory/signing-key': 'export const DIRECTORY_SIGNING_KEY_FINGERPRINT_HEX = "";',
	'$core/api/externalKeys': `export async function lookupExternalKey(email) {
		const a = globalThis.__ext.answers[email];
		if (a.status === 200) return a.body;
		const { ApiCallError } = await import(${JSON.stringify(core + 'api/types.ts')});
		throw new ApiCallError(a.status, a.body, 'x');
	}`
};

const hooks = `
import { readFileSync } from 'node:fs';
const stubs = ${JSON.stringify(stubs)};
const src = ${JSON.stringify(core)};
const mod = (code) => ({ url: 'data:text/javascript,' + encodeURIComponent(code), shortCircuit: true });
function inert(file) {
	const names = new Set();
	for (const match of readFileSync(new URL(file), 'utf8').matchAll(/export\\s+(?:async\\s+)?(?:const|let|function|class)\\s+([A-Za-z_$][\\w$]*)/g)) {
		names.add(match[1]);
	}
	const body = 'const inert = new Proxy(function () {}, { get: (_, k) => k === Symbol.toPrimitive ? () => "" : inert, apply: () => inert });';
	return body + [...names].map((n) => 'export const ' + n + ' = inert;').join('');
}
export async function resolve(specifier, context, next) {
	if (Object.hasOwn(stubs, specifier)) return mod(stubs[specifier]);
	if (specifier === '$core/api/client' || (specifier === './client' && context.parentURL?.includes('/api/'))) return mod(inert(src + 'api/client.ts'));
	if (specifier.endsWith('.svelte') && !specifier.endsWith('locale.svelte')) {
		const file = specifier.startsWith('$core/')
			? src + specifier.slice('$core/'.length) + '.ts'
			: new URL(specifier + '.ts', context.parentURL).href;
		return mod(inert(file));
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

setLocale('en');

const { resolveExternalKeys, encryptionGroups } = await import(
	'../../web-client/packages/core/src/mail/sendExternal.ts'
);
const { pendingSendGuards } = await import('../../web-client/packages/core/src/mail/sendGuards.ts');
const { sendBlock, attachmentStatusText, dockAttention, hasFailedAttachment } = await import(
	'../../web-client/packages/core/src/mail/sendBlock.ts'
);

const p = (display, address) => ({ display, address });
const k = (address) => ({ address, display: '', armoredKey: `key-${address}`, fingerprint: '' });

const groupCases = [
	{ keyed: [k('a@x.org'), k('B@x.org')], visible: [p('', 'a@x.org'), p('', 'b@x.org')] },
	{ keyed: [k('a@x.org'), k('c@x.org')], visible: [p('', 'A@X.org ')] },
	{ keyed: [k('c@x.org'), k('d@x.org'), k('c@x.org')], visible: [] },
	{ keyed: [k('h@x.org'), k('a@x.org')], visible: [p('', 'a@x.org')] },
	{ keyed: [], visible: [p('', 'a@x.org')] }
];
const groups = groupCases.map((c) => ({ ...c, groups: encryptionGroups(c.keyed, c.visible) }));

const trust = (address, status, armoredKey, extra = {}) => ({
	status: 200,
	body: {
		address,
		fingerprint: 'q83vASNFZ4mrze8BI0VniavN7wE=',
		algorithm: 'ed25519',
		armoredKey,
		source: 'wkd',
		status,
		firstSeenAt: '2026-10-01T09:00:00Z',
		...extra
	}
});
const fail = (status, code) => ({ status, body: code ? { error: { code, message: code } } : null });
const answers = {
	'pinned@x.org': trust('pinned@x.org', 'pinned', 'KEY-P'),
	'unverified@x.org': trust('unverified@x.org', 'unverified', 'KEY-U'),
	'nokey@x.org': trust('nokey@x.org', 'pinned', ''),
	'gone@x.org': fail(404, 'not_found'),
	'changed@x.org': trust('changed@x.org', 'changed', 'KEY-C', {
		previousFingerprint: 'ASNFZ4mrze8BI0VniavN7wEjRWc=',
		previousFirstSeenAt: '2026-03-04T10:00:00Z'
	}),
	'broken@x.org': fail(500, 'internal_error'),
	'limited@x.org': fail(429, 'rate_limited'),
	'bad@x.org': fail(400, 'invalid_request')
};
globalThis.__ext.answers = answers;

const resolveCases = [
	{ recipients: ['pinned@x.org', 'unverified@x.org'], approved: null },
	{ recipients: ['pinned@x.org', 'Pinned@x.org', 'nokey@x.org', 'gone@x.org'], approved: null },
	{ recipients: ['nokey@x.org'], approved: {} },
	{ recipients: ['nokey@x.org'], approved: { 'nokey@x.org': 'cleartext' } },
	{ recipients: ['gone@x.org'], approved: { 'gone@x.org': 'encrypted' } },
	{ recipients: ['gone@x.org'], approved: { 'gone@x.org': 'internal' } },
	{ recipients: ['pinned@x.org'], approved: { 'pinned@x.org': 'cleartext' } },
	{ recipients: ['pinned@x.org', 'changed@x.org', 'gone@x.org'], approved: null },
	{ recipients: ['gone@x.org', 'changed@x.org'], approved: {} },
	{ recipients: ['broken@x.org'], approved: null },
	{ recipients: ['limited@x.org'], approved: null },
	{ recipients: ['bad@x.org'], approved: null }
];
const resolved = [];
for (const c of resolveCases) {
	const approved = c.approved ? new Map(Object.entries(c.approved)) : undefined;
	try {
		const out = await resolveExternalKeys(c.recipients.map((a) => p('', a)), approved);
		resolved.push({
			...c,
			keyed: out.keyed.map((r) => r.address),
			keyless: out.keyless.map((r) => r.address)
		});
	} catch (e) {
		resolved.push({ ...c, error: e.code, address: e.payload?.address ?? null });
	}
}

const statusSets = [
	[],
	['internal'],
	['internal', 'encrypted'],
	['internal', 'cleartext'],
	['encrypted', 'cleartext'],
	['checking'],
	['failed'],
	[null, 'internal']
];
const settingsSets = [];
for (const confirmExternal of [true, false])
	for (const confirmSubject of [true, false])
		for (const confirmUnencrypted of [true, false])
			settingsSets.push({ confirmExternal, confirmSubject, confirmUnencrypted });
const subjects = [undefined, '', '   \t', 'Hello'];
const guards = [];
for (const settings of settingsSets)
	for (const statuses of statusSets)
		for (const subject of subjects)
			guards.push({
				settings,
				statuses,
				subject: subject ?? null,
				guards: pendingSendGuards({ settings, statuses, subject })
			});

const a = (id, name, status) => ({ id, file: { name }, status });
const blockCases = [
	{ noSender: true, revokedFrom: 'old@x.org', attachments: [a('1', 'a.pdf', 'error')] },
	{ noSender: false, revokedFrom: 'old@x.org', attachments: [a('1', 'a.pdf', 'error')] },
	{ noSender: false, revokedFrom: '', attachments: [a('1', 'a.pdf', 'uploading'), a('2', 'b.pdf', 'cancelled')] },
	{ noSender: false, revokedFrom: null, attachments: [a('1', 'a.pdf', 'queued'), a('2', 'b.pdf', 'encrypting')] },
	{ noSender: false, revokedFrom: null, attachments: [a('1', 'a.pdf', 'ready')] },
	{ noSender: false, revokedFrom: null, attachments: [] }
];
const blocks = blockCases.map((c) => {
	const block = sendBlock(c);
	return {
		noSender: c.noSender,
		revokedFrom: c.revokedFrom,
		attachments: c.attachments.map((x) => ({ id: x.id, name: x.file.name, status: x.status })),
		block,
		dock: dockAttention(block),
		statusText: attachmentStatusText(c.attachments),
		failed: hasFailedAttachment(c.attachments)
	};
});

mkdirSync(new URL('../../fixtures/send/', import.meta.url), { recursive: true });
writeFileSync(
	new URL('../../fixtures/send/external.json', import.meta.url),
	JSON.stringify({ groups, answers, resolved, guards, blocks }, null, '\t') + '\n'
);
console.log(
	`wrote ${groups.length} group, ${resolved.length} resolve, ${guards.length} guard, ${blocks.length} block vectors`
);
