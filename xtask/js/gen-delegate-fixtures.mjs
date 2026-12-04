import './core-loader.mjs';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';

const messages = JSON.parse(
	readFileSync(new URL('../../web-client/packages/core/messages/en.json', import.meta.url), 'utf8')
);
globalThis.__m = new Proxy({}, { get: (_, key) => () => messages[key] });

const forwardingKey = await import('../../web-client/packages/core/src/keys/forwardingKey.ts');
const delivery = await import('../../web-client/packages/core/src/settings/forwarding/deliveryStatus.ts');
const { delegationStatus } = await import('../../web-client/packages/core/src/settings/delegations/status.ts');

const decoder = new TextDecoder();

const authorizations = [
	{
		accountId: '6d2b1f0e-3c4a-4e1b-9f7d-2a8c5e6b4d10',
		address: 'Hello@Abbaye.Example',
		destination: ' Support@Helpdesk.Example ',
		encryptionKeyFingerprint: 'ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789',
		issuedAt: '2026-12-04T15:36:54Z',
		signerKeyFingerprint: '0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF',
		permission: 'decrypt-forwarded'
	},
	{
		accountId: '6d2b1f0e-3c4a-4e1b-9f7d-2a8c5e6b4d10',
		address: 'hello@abbaye.example',
		destination: 'zoë@exämple.test',
		encryptionKeyFingerprint: '',
		issuedAt: '2026-12-04T15:36:54Z',
		signerKeyFingerprint: '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
		permission: 'forward-plaintext'
	},
	{
		accountId: 'acct "quoted" \\ back',
		address: 'a@b.example',
		destination: 'c@d.example',
		encryptionKeyFingerprint: 'ff',
		issuedAt: '2026-01-01T00:00:00Z',
		signerKeyFingerprint: 'EE',
		permission: 'decrypt-forwarded'
	}
].map((input) => ({ input, canonical: decoder.decode(forwardingKey.canonicaliseAuthorization(input)) }));

const timestamps = [0, 999, 1000, 1764862614000, 1764862614999, 1764862614001].map((millis) => ({
	millis,
	text: forwardingKey.authorizationTimestamp(millis)
}));

const NOW = Date.parse('2026-12-04T12:00:00Z');
const statuses = [
	{ revokedAt: null, notAfter: '2027-01-01T00:00:00Z' },
	{ revokedAt: '2026-11-01T00:00:00Z', notAfter: '2027-01-01T00:00:00Z' },
	{ revokedAt: null, notAfter: '2026-12-04T12:00:00Z' },
	{ revokedAt: null, notAfter: '2026-12-04T11:59:59.999Z' },
	{ revokedAt: null, notAfter: '2026-12-04T12:00:00.001Z' },
	{ revokedAt: '', notAfter: '2020-01-01T00:00:00Z' },
	{ revokedAt: null, notAfter: 'not a date' }
].map((d) => ({ ...d, now: NOW, status: delegationStatus(d, NOW) }));

const allStatuses = [
	'pending',
	'sending',
	'queued',
	'delivered',
	'failed',
	'not_forwarded_encrypted',
	'not_forwarded_missing_copy',
	'not_forwarded_needs_key',
	'not_forwarded_spam',
	'loop_suppressed',
	'something_new'
];
const labels = allStatuses.map((status) => ({
	status,
	label: delivery.deliveryLabel(status),
	tone: delivery.deliveryTone(status)
}));

const entry = (id, status) => ({ id, source: 'inbound', status, attempts: 1, createdAt: '2026-12-01T00:00:00Z' });
const summaries = [
	[],
	['delivered'],
	['failed', 'delivered', 'delivered'],
	['not_forwarded_spam', 'sending', 'loop_suppressed', 'failed', 'queued', 'something_new']
].map((list) => {
	const recent = list.map((s, i) => entry(`fd-${i}`, s));
	return { recent, summary: delivery.summarise({ recent }) };
});

const dir = new URL('../../fixtures/addresses/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('delegates.json', dir),
	JSON.stringify({ authorizations, timestamps, statuses, labels, summaries }, null, '\t') + '\n'
);
console.log(`wrote ${authorizations.length} authorizations, ${statuses.length} statuses, ${summaries.length} summaries`);
