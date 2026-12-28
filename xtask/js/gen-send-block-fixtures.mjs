import { core, setLocale } from './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';

const SIGNER = '6e2f3c81a0b4d7e95c13f02a8b7d4e6f9a0c1b2d';

globalThis.__send = { lookup: null, failure: null };

const stubs = {
	'$app/env/public': `export const PUBLIC_TLOG_POLICY = '';
export const PUBLIC_OFFICIAL_SENDER_POLICY = '';`,
	'$core/stores/auth.svelte': 'export const auth = {};',
	'$core/keystore/keystore-client': 'export const keystore = {};',
	'$core/stores/accountKeys.svelte': 'export const accountKeys = {};',
	'$core/api/messages': 'export async function sendInternal() { throw new Error("unused"); }',
	'$core/directory/lookup': 'export async function lookupDirectory() { return globalThis.__send.lookup; }',
	'$core/directory/verify':
		'export async function verifyDirectoryLookup() { throw globalThis.__send.failure; }',
	'$core/directory/signing-key': `export const DIRECTORY_SIGNING_KEY_FINGERPRINT_HEX = ${JSON.stringify(SIGNER)};`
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
	if (specifier.endsWith('.svelte') && !specifier.endsWith('locale.svelte')) {
		const file = specifier.startsWith('$core/')
			? src + specifier.slice('$core/'.length) + '.ts'
			: new URL(specifier + '.ts', context.parentURL).href;
		return mod(inert(file));
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

const { resolveRecipient, externalKeyChangePayload, SendError } = await import(
	'../../web-client/packages/core/src/mail/send.ts'
);
const { DirectoryVerificationError } = await import(
	'../../web-client/packages/core/src/directory/errors.ts'
);

const CODES = [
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
	'tlog_not_current',
	'tlog_checkpoint_conflict'
];

const full = {
	statementAddress: 'ada@other.thelemail.test',
	requestedAddress: 'ada@thelemail.test',
	signedKeyFingerprint: 'a1b2c3d4e5f60718293a4b5c6d7e8f9012345678',
	servedKeyFingerprint: 'ffeeddccbbaa99887766554433221100ffeeddcc',
	expectedSignerFingerprint: '0123456789abcdef0123456789abcdef01234567',
	actualSignerFingerprint: '89abcdef0123456789abcdef0123456789abcdef',
	previousFingerprint: '1111222233334444555566667777888899990000',
	currentFingerprint: 'aaaabbbbccccddddeeeeffff0000111122223333',
	previousVersion: 3,
	currentVersion: 4,
	previousVerifiedAtMillis: 1767571200000,
	keyAlgorithm: 'curve25519-v6',
	servedKeyAlgorithm: 'rsa-4096',
	statementField: 'keyFingerprint'
};

const sparse = {
	currentFingerprint: '9f8e7d6c5b4a39281706f5e4d3c2b1a098765432'
};

const v6 = {
	previousFingerprint: '1'.repeat(64),
	currentFingerprint: 'c'.repeat(64),
	previousVersion: 9,
	currentVersion: 12,
	previousVerifiedAtMillis: 1782864000000
};

const DETAILS = { full, sparse, v6, empty: {} };

async function capture(address, failure, shared) {
	globalThis.__send.lookup = { publicKeyArmored: '', fullName: 'Ada', shared };
	globalThis.__send.failure = failure;
	try {
		await resolveRecipient(address);
	} catch (e) {
		if (e instanceof SendError) return { code: e.code, inner: e.inner ?? null, payload: e.payload ?? null };
		throw e;
	}
	throw new Error('resolveRecipient did not refuse');
}

const directory = [];
const external = [];
for (const locale of ['en', 'de', 'fr', 'pt']) {
	setLocale(locale);
	for (const code of CODES) {
		for (const [name, details] of Object.entries(DETAILS)) {
			for (const shared of [false, true]) {
				if (shared && code !== 'fingerprint_changed') continue;
				const address = ' Ada@TheleMail.test ';
				const error = new DirectoryVerificationError(code, 'refused', details);
				directory.push({
					locale,
					name: `${code} ${name}${shared ? ' shared' : ''}`,
					address,
					code,
					details,
					shared,
					result: await capture(address, error, shared)
				});
			}
		}
	}
	directory.push({
		locale,
		name: 'unverified',
		address: 'ada@thelemail.test',
		code: null,
		details: null,
		shared: false,
		result: await capture('ada@thelemail.test', new Error('verifier threw'), false)
	});
	const trusts = [
		{
			name: 'changed with history',
			trust: {
				fingerprint: 'pwV4+KcFePinBXj4pwV4+KcFePg=',
				previousFingerprint: 'q83Nq83Nq83Nq83Nq83Nq83Nq80=',
				previousFirstSeenAt: '2026-01-05T09:30:00Z'
			}
		},
		{ name: 'changed bare', trust: { fingerprint: 'pwV4+KcFePinBXj4pwV4+KcFePg=' } },
		{
			name: 'changed bad date',
			trust: {
				fingerprint: 'pwV4+KcFePinBXj4pwV4+KcFePg=',
				previousFingerprint: '',
				previousFirstSeenAt: 'not a date'
			}
		}
	];
	for (const { name, trust } of trusts) {
		external.push({
			locale,
			name,
			address: 'ana@proton.me',
			trust,
			payload: externalKeyChangePayload('ana@proton.me', trust)
		});
	}
}

const dir = new URL('../../fixtures/trust/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('send-block.json', dir),
	JSON.stringify({ signer: SIGNER, directory, external }, null, '\t') + '\n'
);
