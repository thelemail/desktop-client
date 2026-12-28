import { readFileSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';
import { core, setLocale } from './core-loader.mjs';

const webRoot = new URL('../../web-client/', import.meta.url);
const official = readFileSync(new URL('trust-roots/official-sender.json', webRoot), 'utf8').trim();
const LOCALES = { en: 'en', de: 'de', fr: 'fr', pt: 'pt-PT' };

globalThis.__trust = {
	official,
	messages: Object.fromEntries(
		Object.keys(LOCALES).map((l) => [
			l,
			JSON.parse(readFileSync(new URL(`packages/core/messages/${l}.json`, webRoot), 'utf8'))
		])
	),
	tags: LOCALES
};

const paraglide = `
const t = globalThis.__trust;
function fill(text, args) {
	return text.replace(/\\{(\\w+)\\}/g, (_, k) => String(args?.[k] ?? ''));
}
function render(entry, args, tag) {
	if (typeof entry === 'string') return fill(entry, args);
	const variant = entry[0];
	const selected = Object.fromEntries(Object.entries(args ?? {}).map(([k, v]) => [k, String(v)]));
	for (const d of variant.declarations ?? []) {
		const local = d.match(/^local (\\w+) = (\\w+): plural/);
		if (local) selected[local[1]] = new Intl.PluralRules(tag).select(Number(args?.[local[2]]));
	}
	const sel = variant.selectors ?? [];
	for (const [key, text] of Object.entries(variant.match)) {
		const parts = key.split(',').map((p) => p.trim().split('='));
		if (parts.every(([name, value], i) => value === '*' || selected[name ?? sel[i]] === value)) {
			return fill(text, args);
		}
	}
	throw new Error('no variant');
}
export const m = new Proxy({}, {
	get: (_, key) => (args) => {
		const locale = globalThis.__i18n.locale;
		const entry = t.messages[locale][key] ?? t.messages.en[key];
		if (entry === undefined) throw new Error('missing message ' + String(key));
		return render(entry, args, t.tags[locale]);
	}
});`;

const env = `export const PUBLIC_OFFICIAL_SENDER_POLICY = globalThis.__trust.official;`;

const hooks = `
const paraglide = ${JSON.stringify(paraglide)};
const env = ${JSON.stringify(env)};
const mod = (code) => ({ url: 'data:text/javascript,' + encodeURIComponent(code), shortCircuit: true });
export async function resolve(specifier, context, next) {
	if (specifier === '$paraglide/messages.js') return mod(paraglide);
	if (specifier === '$app/env/public') return mod(env);
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

const { m } = await import('$paraglide/messages.js');
const { deriveTrust } = await import(core + 'mail/trust.ts');
const { officialFacts } = await import(core + 'mail/officialSender.ts');
const { OFFICIAL_FINGERPRINTS } = await import(core + 'directory/official.ts');
const { summarizeEncryption } = await import(core + 'mail/encSummary.ts');

const NOW = Date.UTC(2026, 7, 27, 12, 0, 0);
const OFFICIAL_ADDRESS = 'no-reply@thel.email';
const OFFICIAL_FP = [...OFFICIAL_FINGERPRINTS][0];
const FP = 'a70578f8'.repeat(5);

function directory(overrides = {}) {
	return {
		ok: true,
		statement: {
			address: 'ada@thelemail.com',
			accountId: 'acc-1',
			keyFingerprint: 'aa'.repeat(32),
			keyAlgorithm: 'openpgp-curve25519-v6',
			keyTransitions: [],
			version: 3,
			issuedAt: '2026-08-01T00:00:00Z',
			signingKeyFingerprint: 'bb'.repeat(20)
		},
		publicKeyArmored: 'armored',
		firstContact: false,
		sameWorkspace: true,
		verifiedAtMillis: NOW - 30_000,
		tlog: {
			state: 'verified',
			origin: 'thelemail.com/keys',
			treeSize: 1200,
			leafIndex: 42,
			validWitnessCount: 0,
			witnessThreshold: 0
		},
		...overrides
	};
}

const WITNESSED = {
	state: 'verified',
	origin: 'thelemail.com/keys',
	treeSize: 1200,
	leafIndex: 42,
	validWitnessCount: 2,
	witnessThreshold: 2,
	cosignatureTimestamp: Math.floor(NOW / 1000) - 60
};

function internal(overrides = {}) {
	return {
		channel: 'internal',
		senderAddress: 'ada@thelemail.com',
		e2e: true,
		signature: { state: 'valid', keyFingerprintHex: 'aa'.repeat(32) },
		directory: directory(),
		nowMillis: NOW,
		...overrides
	};
}

function gmail(overrides = {}) {
	return {
		channel: 'inbound_external',
		senderAddress: 'someone@gmail.com',
		e2e: false,
		domainAuth: { spf: 'pass', dkim: 'pass', dmarc: 'pass' },
		domainAuthState: 'pass',
		nowMillis: NOW,
		...overrides
	};
}

function delegated(overrides = {}) {
	return gmail({
		senderAddress: 'billing@acme.test',
		delegatedSigner: { label: 'Stripe invoices', address: 'billing@acme.test' },
		...overrides
	});
}

function proton(overrides = {}) {
	return gmail({
		senderAddress: 'someone@proton.me',
		serverSignature: { status: 'verified', keyFingerprintHex: FP },
		...overrides
	});
}

function signedMime(from = OFFICIAL_ADDRESS) {
	return [
		`From: Thelemail <${from}>`,
		'To: <anna@thelemail.com>',
		'Subject: Your mailbox is ready',
		'Content-Type: text/plain; charset=utf-8',
		'',
		'hello'
	].join('\r\n');
}

function officialCase(overrides = {}, mime = signedMime()) {
	const senderAddress = overrides.senderAddress ?? OFFICIAL_ADDRESS;
	const channel = overrides.channel ?? 'internal';
	const signature =
		'signature' in overrides ? overrides.signature : { state: 'valid', keyFingerprintHex: OFFICIAL_FP };
	const input = { senderAddress, channel, signature, signedMime: mime };
	return {
		input,
		facts: {
			channel,
			senderAddress,
			e2e: true,
			signature,
			nowMillis: NOW,
			...overrides,
			official: officialFacts(input)
		}
	};
}

const DIRECTORY_CODES = [
	'signature_invalid',
	'address_mismatch',
	'fingerprint_mismatch',
	'algorithm_mismatch',
	'signing_key_mismatch',
	'version_rolled_back',
	'fingerprint_changed',
	'key_transition_invalid',
	'tlog_pending',
	'statement_malformed',
	'tlog_proof_missing',
	'tlog_proof_malformed',
	'tlog_checkpoint_unverified',
	'tlog_witness_policy_unmet',
	'tlog_policy_invalid',
	'tlog_checkpoint_stale',
	'tlog_vrf_invalid',
	'tlog_tree_rolled_back',
	'tlog_checkpoint_conflict',
	'tlog_consistency_unavailable',
	'tlog_consistency_invalid',
	'tlog_checkpoint_behind',
	'tlog_not_current',
	'tlog_records_incomplete',
	'tlog_equivocation',
	'tlog_record_unknown',
	'tlog_index_unavailable',
	'tlog_clock_behind'
];
const TLOG_CODES = DIRECTORY_CODES.filter((c) => c.startsWith('tlog_') && c !== 'tlog_pending');

const missing = { ...directory(), ok: false, missing: true, statement: undefined };
const cases = [];
const add = (name, facts, official) => cases.push({ name, facts, ...(official ? { official } : {}) });

add('internal unwitnessed', internal());
add('internal witnessed', internal({ directory: directory({ tlog: WITNESSED }) }));
add('internal witnessed hours ago', internal({ directory: directory({ tlog: WITNESSED, verifiedAtMillis: NOW - 5 * 3600_000 }) }));
add('internal witnessed minutes ago', internal({ directory: directory({ tlog: WITNESSED, verifiedAtMillis: NOW - 90_000 }) }));
add('internal witnessed without verifiedAt', internal({ directory: directory({ tlog: WITNESSED, verifiedAtMillis: undefined }) }));
add('internal one of two witnesses verified', internal({ directory: directory({ tlog: { ...WITNESSED, validWitnessCount: 1 } }) }));
add('internal first contact', internal({ directory: directory({ firstContact: true }) }));
add(
	'internal rotated key',
	internal({
		directory: directory({
			tlog: WITNESSED,
			transition: { previousFingerprint: 'cc'.repeat(32), retiredAt: '2026-08-10T00:00:00Z', retiredAtMillis: Date.UTC(2026, 7, 10) }
		})
	})
);
add(
	'internal signed with the previous key',
	internal({
		signature: {
			state: 'valid',
			keyFingerprintHex: 'cc'.repeat(32),
			signedAtMillis: Date.UTC(2026, 7, 9, 8, 30, 15, 250),
			previousKeyRetiredAtMillis: Date.UTC(2026, 7, 10)
		},
		directory: directory({ tlog: WITNESSED })
	})
);
add('internal signature none', internal({ signature: { state: 'none' } }));
add('internal signature unknown key', internal({ signature: { state: 'unknown_key' } }));
add('internal signature invalid', internal({ signature: { state: 'invalid', keyFingerprintHex: 'dd'.repeat(32) } }));
add('internal unsigned', internal({ signature: undefined }));
add('internal no key on record', internal({ senderAddress: 'no-reply@thelemail.com', directory: missing, signature: undefined }));
add('internal directory unreachable', internal({ directory: null, signature: undefined }));
add('internal directory unreachable but signed', internal({ directory: null }));
add('internal not e2e', internal({ e2e: false }));
add(
	'internal key changed upwards',
	internal({
		directory: directory({
			ok: false,
			statement: undefined,
			code: 'fingerprint_changed',
			details: {
				previousFingerprint: 'aa'.repeat(32),
				currentFingerprint: 'bc'.repeat(32),
				previousVersion: 3,
				currentVersion: 4,
				previousVerifiedAtMillis: NOW - 3 * 24 * 3600 * 1000
			}
		})
	})
);
add(
	'internal key changed without a version bump',
	internal({
		directory: directory({
			ok: false,
			statement: undefined,
			code: 'fingerprint_changed',
			details: { previousFingerprint: 'aa'.repeat(32), currentFingerprint: 'bc'.repeat(32), previousVersion: 4, currentVersion: 4 }
		})
	})
);
add(
	'internal key changed without details',
	internal({ directory: directory({ ok: false, statement: undefined, code: 'fingerprint_changed' }) })
);
add(
	'internal key change waiting for the log',
	internal({
		directory: directory({
			ok: false,
			statement: undefined,
			code: 'tlog_pending',
			details: { previousFingerprint: 'aa'.repeat(32), currentFingerprint: 'bc'.repeat(32), previousVersion: 3, currentVersion: 4, transition: 'log_unverified' }
		})
	})
);
for (const code of DIRECTORY_CODES) {
	add(
		`enforced ${code}`,
		internal({
			directory: directory({
				ok: false,
				statement: undefined,
				code,
				tlog: code.startsWith('tlog_') ? { state: 'failed', code, details: { treeSize: 90, logOrigin: 'thelemail.com/keys' } } : { state: 'not_configured' },
				details: { previousVersion: 5, currentVersion: 3, treeSize: 90, previousTreeSize: 90 }
			})
		})
	);
}
for (const code of TLOG_CODES) {
	add(
		`monitored ${code}`,
		internal({
			directory: directory({
				tlog: {
					state: 'failed',
					code,
					details: { treeSize: 90, previousTreeSize: 80, logOrigin: 'thelemail.com/keys', validWitnessCount: 1, witnessThreshold: 2 }
				}
			})
		})
	);
}
add('monitored tlog without witness details', internal({ directory: directory({ tlog: { state: 'failed', code: 'tlog_proof_missing', details: {} } }) }));
add('tlog not configured', internal({ directory: directory({ tlog: { state: 'not_configured' } }) }));

add('gmail authenticated', gmail());
add('gmail no domain auth', gmail({ domainAuth: undefined, domainAuthState: undefined }));
add('gmail partial domain auth', gmail({ domainAuth: { spf: 'softfail', dkim: '', dmarc: 'none' }, domainAuthState: undefined }));
add('gmail dmarc fail', gmail({ domainAuth: { spf: 'fail', dmarc: 'fail' }, domainAuthState: 'fail' }));
add('gmail outbound', gmail({ channel: 'outbound_external' }));
add('external pinned key', gmail({ e2e: true, externalKey: { status: 'pinned', fingerprintHex: 'cd'.repeat(20), source: 'wkd', firstSeenAtMillis: Date.UTC(2026, 0, 5) } }));
add('external changed key', gmail({ e2e: true, externalKey: { status: 'changed', fingerprintHex: 'ef'.repeat(20), previousFingerprintHex: 'cd'.repeat(20), source: 'keyserver' } }));
add('external changed key without fingerprint', gmail({ e2e: true, externalKey: { status: 'changed' } }));
add('external unverified key', gmail({ e2e: true, externalKey: { status: 'unverified', source: 'manual' } }));
add('external e2e without key', gmail({ e2e: true }));
add('external e2e dmarc fail', gmail({ e2e: true, domainAuthState: 'fail', externalKey: { status: 'pinned', fingerprintHex: 'cd'.repeat(20) } }));

add('delegated', delegated());
add('delegated dmarc fail', delegated({ domainAuth: { spf: 'fail', dkim: 'fail', dmarc: 'fail' }, domainAuthState: 'fail' }));
add('delegated signer missing', delegated({ delegatedSigner: null }));
add('delegated without domain auth', delegated({ domainAuth: undefined, domainAuthState: undefined }));
add('delegated and encrypted', delegated({ e2e: true }));
add('delegated with a server signature', delegated({ serverSignature: { status: 'verified', keyFingerprintHex: FP } }));

add('signed external', proton());
add('signed external without domain auth', proton({ domainAuth: undefined, domainAuthState: undefined }));
add('signed external unverified', proton({ serverSignature: { status: 'unverified', keyFingerprintHex: FP } }));
add('signed external unknown key', proton({ serverSignature: { status: 'unknown_key', keyFingerprintHex: FP } }));
add('signed external unknown key no fingerprint', proton({ serverSignature: { status: 'unknown_key' } }));
add('signed external weak key', proton({ serverSignature: { status: 'weak_key', keyFingerprintHex: FP } }));
add('signed external unsigned', proton({ serverSignature: { status: 'unsigned', keyFingerprintHex: FP } }));
add('signed external dmarc fail', proton({ domainAuth: { spf: 'fail', dmarc: 'fail' }, domainAuthState: 'fail' }));
add('signed external encrypted', proton({ e2e: true, externalKey: { status: 'pinned', fingerprintHex: FP, source: 'wkd' } }));

add('forged internal', internal({ attestedSender: 'mallory@thelemail.com' }));
add(
	'forged outranks official',
	internal({
		senderAddress: 'team@thelemail.com',
		attestedSender: 'mallory@thelemail.com',
		official: { claimed: true, signedByOfficial: true, headerBound: true, channelOk: true }
	})
);
add('forged outranks a directory failure', internal({ attestedSender: 'mallory@thelemail.com', directory: directory({ ok: false, code: 'address_mismatch' }) }));
add('forged external', gmail({ attestedSender: 'bounce@mailer.test' }));
add('forged with an empty preview address', gmail({ senderAddress: '', attestedSender: 'bounce@mailer.test' }));
add('attested match ignores case and space', internal({ attestedSender: ' Ada@thelemail.com' }));
add('attested match across normalization forms', internal({ senderAddress: 'josé@thelemail.com', attestedSender: 'josé@thelemail.com' }));
add('attested empty string', internal({ attestedSender: '' }));
add('attested match on external mail', gmail({ attestedSender: 'someone@gmail.com' }));

const officials = [
	['official', officialCase()],
	['official without a signature', officialCase({ signature: undefined })],
	['official signed by another key', officialCase({ signature: { state: 'valid', keyFingerprintHex: 'ab'.repeat(32) } })],
	['official signed from header mismatch', officialCase({}, signedMime('no-reply@thel.email.evil.com'))],
	['official from outside', officialCase({ channel: 'inbound_external' })],
	['official without directory', officialCase({ directory: null })],
	['official with a verified log', officialCase({ directory: directory({ tlog: WITNESSED }) })],
	['official invalid signature', officialCase({ signature: { state: 'invalid', keyFingerprintHex: OFFICIAL_FP } })],
	['official with folded headers', officialCase({}, 'Subject: x\r\nFrom: "Thelemail"\r\n <No-Reply@Thel.Email>\r\n\r\nbody')],
	['official mime without headers', officialCase({}, '\r\nFrom: no-reply@thel.email')],
	['official case-insensitive address', officialCase({ senderAddress: 'No-Reply@Thel.Email' })],
	['ordinary sender signed with the official key', officialCase({ senderAddress: 'ada@thelemail.com', directory: directory() })]
];
for (const [name, { input, facts }] of officials) add(name, facts, input);

const out = [];
for (const locale of Object.keys(LOCALES)) {
	setLocale(locale);
	const kind = m.trust_row_signature_kind();
	for (const c of cases) {
		const trust = deriveTrust(c.facts);
		for (const check of trust.checks) check.rows = check.rows.filter((row) => row.label !== kind);
		out.push({ locale, ...c, trust });
	}
}

const target = new URL('../../fixtures/trust/tiers.json', import.meta.url);
writeFileSync(target, JSON.stringify({ now: NOW, officialFingerprint: OFFICIAL_FP, cases: out }) + '\n');
console.log(`wrote ${out.length} cases (${cases.length} per locale)`);

const lists = [
	[],
	['internal'],
	['encrypted', 'internal'],
	['checking'],
	[null],
	['failed'],
	['failed', 'checking'],
	['cleartext', 'failed'],
	['cleartext'],
	['cleartext', 'cleartext'],
	['cleartext', 'internal', 'encrypted'],
	['cleartext', 'cleartext', 'internal'],
	['cleartext', 'cleartext', 'cleartext', 'encrypted', 'internal']
];
const summaries = [];
for (const locale of Object.keys(LOCALES)) {
	setLocale(locale);
	for (const statuses of lists) summaries.push({ locale, statuses, summary: summarizeEncryption(statuses) });
}
writeFileSync(new URL('../../fixtures/trust/enc.json', import.meta.url), JSON.stringify({ cases: summaries }, null, 1) + '\n');
console.log(`wrote ${summaries.length} encryption summaries`);
