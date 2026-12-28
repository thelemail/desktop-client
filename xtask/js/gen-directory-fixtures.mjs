import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire, register } from 'node:module';
import { core } from './core-loader.mjs';

const webRoot = new URL('../../web-client/', import.meta.url);
const official = readFileSync(new URL('trust-roots/official-sender.json', webRoot), 'utf8').trim();
const rotation = JSON.parse(
	readFileSync(new URL('packages/core/src/directory/fixtures/rotation-vectors.json', webRoot), 'utf8')
);

globalThis.__directory = {
	seen: new Map(),
	policy: null,
	tlog: null,
	signer: { armored: '', fingerprint: '' },
	official
};

const stubs = {
	'./signing-key': `let a = '', f = '';
globalThis.__directory.setSigner = (armored, fingerprint) => { a = armored; f = fingerprint; };
export { a as DIRECTORY_SIGNING_PUBLIC_KEY_ARMORED, f as DIRECTORY_SIGNING_KEY_FINGERPRINT_HEX };`,
	'./seen-idb': `const d = globalThis.__directory;
export async function getSeen(address) { const r = d.seen.get(address); return r ? { ...r } : null; }
export async function ownPostQuantumSeen(accountId) {
	return [...d.seen].some(([key, r]) => key.startsWith('own:' + accountId + ':') && r.pqKeyFingerprint);
}
export async function upsertSeen(record) { d.seen.set(record.address, { ...record }); }`,
	'./tlog/policy': `let p = null;
globalThis.__directory.setPolicy = (v) => { p = v; };
export { p as TLOG_POLICY };`,
	'./tlog/log-client': `import { DirectoryVerificationError } from ${JSON.stringify(core + 'directory/errors.ts')};
export function logClient() {
	return {
		check: async () => {
			const t = globalThis.__directory.tlog;
			if (t.failed) throw new DirectoryVerificationError(t.failed.code, 'tlog', t.failed.details);
			return { ...t.verified };
		}
	};
}`,
	'$core/api/accounts': `export async function lookupAccount() { throw new Error('offline'); }`,
	'$app/env/public': `export const PUBLIC_OFFICIAL_SENDER_POLICY = globalThis.__directory.official;`
};

const hooks = `
const stubs = ${JSON.stringify(stubs)};
export async function resolve(specifier, context, next) {
	const fromDirectory = context.parentURL?.includes('/packages/core/src/directory/');
	const local = specifier.startsWith('.') && fromDirectory && stubs[specifier];
	if (local || (!specifier.startsWith('.') && stubs[specifier])) {
		return { url: 'data:text/javascript,' + encodeURIComponent(stubs[specifier]), shortCircuit: true };
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

const require = createRequire(new URL('packages/core/package.json', webRoot));
const openpgp = require('openpgp');

const { verifyDirectoryLookup, verifyOwnStatement } = await import(core + 'directory/verify.ts');
const { DirectoryVerificationError } = await import(core + 'directory/errors.ts');
const { signStatement, toBase64 } = await import(core + 'directory/fixtures/signedStatement.ts');
const officialModule = await import(core + 'directory/official.ts');
const retired = await import(core + 'directory/retired.ts');

const d = globalThis.__directory;
const signer = await openpgp.generateKey({
	type: 'curve25519',
	userIDs: [{ name: 'Thelemail Directory', email: 'directory@thelemail.test' }],
	format: 'object'
});
d.setSigner(signer.publicKey.armor(), signer.publicKey.getFingerprint().toLowerCase());

const rotated = rotation.statements.find((s) => s.name === 'transitions-three-mixed').expected;
const keyOf = (fp) => rotation.keys.find((k) => k.fingerprint === fp);
const ADDRESS = rotated.address;
const ACCOUNT = rotated.accountId;
const OTHER_ACCOUNT = '9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d';
const CURRENT = keyOf(rotated.keyFingerprint);
const V6_B = keyOf(rotated.keyTransitions[0].previousKeyFingerprint);
const V4 = keyOf(rotated.keyTransitions[2].previousKeyFingerprint);
const UNRELATED = rotation.keys.find((k) => k.name === 'unrelated');
const NOW = Date.parse('2026-11-20T09:30:00Z');

const POLICY = {
	origin: 'thelemail.com/keys',
	logVerifierKey: 'thelemail.com/keys+76ead63c+ASduViYkPgYHzuTuDnuTdEkjR/DIprnavuFA3vom4YZT',
	vrfPublicKey: 'AFye6B/Tm9oZVs25OmoSyDWn16PFdnIhG2vpOJGSzEE=',
	witnessVerifierKeys: [],
	witnessThreshold: 0,
	maxCosignatureAgeSeconds: 86400
};
const LOGGED = { origin: 'thelemail.com/keys', treeSize: 10, leafIndex: 9, validWitnessCount: 2, witnessThreshold: 2 };
const failedLog = (code) => ({ failed: { code, details: { logOrigin: 'thelemail.com/keys', treeSize: 10 } } });

const statement = (over = {}) => {
	const fields = {
		accountId: ACCOUNT,
		address: ADDRESS,
		issuedAt: rotated.issuedAt,
		keyAlgorithm: rotated.keyAlgorithm,
		keyFingerprint: CURRENT.fingerprint,
		keyTransitions: rotated.keyTransitions,
		signingKeyFingerprint: d.signer.fingerprint,
		version: rotated.version,
		...over
	};
	return fields;
};
d.signer = { fingerprint: signer.publicKey.getFingerprint().toLowerCase() };

const pin = (key, version, accountId) => ({
	address: ADDRESS,
	version,
	keyFingerprint: key.fingerprint,
	...(accountId ? { accountId } : {}),
	firstSeenAt: NOW - 86_400_000,
	lastSeenAt: NOW - 3_600_000
});
const prev = (key) => ({ fingerprint: key.fingerprint, publicKeyArmored: key.publicKeyArmored });

const serialStatement = (s) => ({
	accountId: s.accountId,
	address: s.address,
	issuedAt: s.issuedAt,
	keyAlgorithm: s.keyAlgorithm,
	keyFingerprint: s.keyFingerprint,
	keyTransitions: s.keyTransitions.map((t) => ({
		previousKeyFingerprint: t.previousKeyFingerprint,
		retiredAt: t.retiredAt,
		retiredAtMillis: t.retiredAtMillis,
		signature: toBase64(t.signature)
	})),
	signingKeyFingerprint: s.signingKeyFingerprint,
	version: s.version
});

const serialError = (e) => ({
	code: e.code,
	details: Object.fromEntries(Object.entries(e.details).filter(([, v]) => v !== undefined)),
	...(e.tlog ? { tlog: e.tlog } : {})
});

async function run(s) {
	d.seen = new Map([...s.seen, ...(s.ownSeen ?? [])].map((r) => [r.address, r]));
	d.setPolicy(s.mode === 'none' ? null : { ...POLICY, mode: s.mode });
	d.tlog = s.tlog ?? { verified: LOGGED };
	const realNow = Date.now;
	Date.now = () => NOW;
	const signed = s.raw === null ? { directoryStatementRaw: undefined, directorySignature: '' } : await signStatement(signer.privateKey, statement(s.statement));
	const lookup = {
		publicKeyArmored: (s.served ?? CURRENT).publicKeyArmored,
		...signed,
		tlogProof: 'proof',
		...(s.previousKey ? { previousKey: s.previousKey } : {})
	};
	let result;
	try {
		if (s.own) {
			const own = await verifyOwnStatement(lookup, s.requested ?? ADDRESS, s.own);
			result = { own: { state: own.state, statement: serialStatement(own.statement), ...(own.code ? { code: own.code } : {}) } };
		} else {
			const ok = await verifyDirectoryLookup(lookup, s.requested ?? ADDRESS, s.accept ? { acceptFingerprint: s.accept } : {});
			result = {
				ok: {
					statement: serialStatement(ok.statement),
					publicKeyArmored: ok.publicKeyArmored,
					verifiedAtMillis: ok.verifiedAt.getTime(),
					firstContact: ok.firstContact,
					tlog: ok.tlog,
					...(ok.transition ? { transition: ok.transition } : {})
				}
			};
		}
	} catch (e) {
		if (!(e instanceof DirectoryVerificationError)) throw e;
		result = { error: serialError(e) };
	} finally {
		Date.now = realNow;
	}
	const baseline = (r) => (r.address.startsWith('own:') ? { ...r, address: r.address.split(':').slice(2).join(':') } : r);
	return {
		name: s.name,
		mode: s.mode,
		tlog: s.mode === 'none' ? null : d.tlog,
		seen: s.seen,
		ownSeen: (s.ownSeen ?? []).map(baseline),
		...(s.own ? { own: s.own } : {}),
		...(s.accept ? { accept: s.accept } : {}),
		requested: s.requested ?? ADDRESS,
		lookup,
		nowMillis: NOW,
		result,
		seenAfter: [...d.seen.values()].filter((r) => !r.address.startsWith('own:')),
		ownSeenAfter: [...d.seen.values()].filter((r) => r.address.startsWith('own:')).map(baseline)
	};
}

const own = { accountId: ACCOUNT, keyFingerprint: CURRENT.fingerprint };
const ownPin = (version, key = CURRENT) => ({ ...pin(key, version, ACCOUNT), address: `own:${ACCOUNT}:${ADDRESS}` });

const scenarios = [
	{ name: 'first-sight-pins', mode: 'none', seen: [] },
	{ name: 'same-key-again', mode: 'none', seen: [pin(CURRENT, rotated.version, ACCOUNT)] },
	{ name: 'higher-pinned-version-kept', mode: 'none', seen: [pin(CURRENT, rotated.version - 1, ACCOUNT)] },
	{ name: 'lower-version-rolled-back', mode: 'none', seen: [pin(CURRENT, rotated.version + 1, ACCOUNT)] },
	{ name: 'same-version-other-key-rolled-back', mode: 'none', seen: [pin(V6_B, rotated.version, ACCOUNT)] },
	{ name: 'change-not-endorsed', mode: 'none', seen: [pin(UNRELATED, 1)], previousKey: prev(UNRELATED) },
	{ name: 'change-without-transitions', mode: 'none', seen: [pin(V6_B, 1)], statement: { keyTransitions: undefined }, previousKey: prev(V6_B) },
	{ name: 'change-from-another-account', mode: 'none', seen: [pin(V6_B, 1, OTHER_ACCOUNT)], previousKey: prev(V6_B) },
	{ name: 'change-previous-key-missing', mode: 'none', seen: [pin(V6_B, 1)] },
	{ name: 'change-previous-key-is-another', mode: 'none', seen: [pin(V6_B, 1)], previousKey: { fingerprint: V6_B.fingerprint, publicKeyArmored: UNRELATED.publicKeyArmored } },
	{ name: 'change-log-not-configured', mode: 'none', seen: [pin(V6_B, 1)], previousKey: prev(V6_B) },
	{ name: 'change-endorsement-invalid', mode: 'none', seen: [pin(V6_B, 1)], statement: { accountId: OTHER_ACCOUNT }, previousKey: prev(V6_B) },
	{ name: 'accept-moves-the-pin', mode: 'none', seen: [pin(UNRELATED, 1)], accept: CURRENT.fingerprint.toUpperCase() },
	{ name: 'accept-other-fingerprint-prompts', mode: 'none', seen: [pin(UNRELATED, 1)], accept: UNRELATED.fingerprint },
	{ name: 'accept-cannot-roll-back', mode: 'none', seen: [pin(UNRELATED, rotated.version + 1)], accept: CURRENT.fingerprint },
	{ name: 'statement-missing', mode: 'none', seen: [], raw: null },
	{ name: 'requested-another-address', mode: 'none', seen: [], requested: 'zoe@thelemail.test' },
	{ name: 'served-key-differs', mode: 'none', seen: [], served: UNRELATED },
	{ name: 'signed-by-another-directory', mode: 'none', seen: [], statement: { signingKeyFingerprint: UNRELATED.fingerprint } },
	{ name: 'own-verified', mode: 'none', seen: [], own },
	{ name: 'own-verified-raises-baseline', mode: 'none', seen: [], ownSeen: [ownPin(rotated.version - 1)], own },
	{ name: 'own-other-key', mode: 'none', seen: [], own: { accountId: ACCOUNT, keyFingerprint: UNRELATED.fingerprint } },
	{ name: 'own-other-account', mode: 'none', seen: [], own: { accountId: OTHER_ACCOUNT, keyFingerprint: CURRENT.fingerprint } },
	{ name: 'own-baseline-rolled-back', mode: 'none', seen: [], ownSeen: [ownPin(rotated.version + 1)], own },
	{ name: 'own-contact-pin-rolled-back', mode: 'none', seen: [pin(CURRENT, rotated.version + 1, ACCOUNT)], own },
	{ name: 'monitor-transition-moves-the-pin', mode: 'monitor', seen: [pin(V6_B, 6, ACCOUNT)], previousKey: prev(V6_B) },
	{ name: 'monitor-transition-from-v4', mode: 'monitor', seen: [pin(V4, 1)], previousKey: prev(V4) },
	{ name: 'monitor-first-sight-log-failed', mode: 'monitor', seen: [], tlog: failedLog('tlog_not_current') },
	{ name: 'monitor-transition-log-pending', mode: 'monitor', seen: [pin(V6_B, 1)], previousKey: prev(V6_B), tlog: failedLog('tlog_proof_missing') },
	{ name: 'monitor-transition-log-failed', mode: 'monitor', seen: [pin(V6_B, 1)], previousKey: prev(V6_B), tlog: failedLog('tlog_vrf_invalid') },
	{ name: 'monitor-own-pending', mode: 'monitor', seen: [], own, tlog: failedLog('tlog_proof_missing') },
	{ name: 'monitor-own-log-failed', mode: 'monitor', seen: [], own, tlog: failedLog('tlog_checkpoint_stale') },
	{ name: 'enforce-first-sight-logged', mode: 'enforce', seen: [] },
	{ name: 'enforce-first-sight-log-failed', mode: 'enforce', seen: [], tlog: failedLog('tlog_not_current') },
	{ name: 'enforce-change-log-failed', mode: 'enforce', seen: [pin(UNRELATED, 1)], tlog: failedLog('tlog_tree_rolled_back') },
	{ name: 'enforce-accept-log-failed', mode: 'enforce', seen: [pin(UNRELATED, 1)], accept: CURRENT.fingerprint, tlog: failedLog('tlog_checkpoint_conflict') },
	{ name: 'enforce-rollback-before-log', mode: 'enforce', seen: [pin(CURRENT, rotated.version + 1)], tlog: failedLog('tlog_not_current') },
	{ name: 'enforce-own-log-failed', mode: 'enforce', seen: [], own, tlog: failedLog('tlog_vrf_invalid') },
	{ name: 'enforce-own-pending', mode: 'enforce', seen: [], own, tlog: failedLog('tlog_proof_missing') }
];

const out = [];
for (const s of scenarios) out.push(await run(s));

const policy = JSON.parse(official);
const officialCases = [
	...policy.addresses.flatMap((a) => [a, ` ${a.toUpperCase()} `, `${a}.evil`, `x${a}`]),
	'',
	'nora@thelemail.test'
].map((address) => ({ address, official: officialModule.isOfficialAddress(address) }));
const fingerprintCases = [
	...policy.fingerprints.flatMap((f) => [f, f.toUpperCase(), ` ${f} `, f.slice(0, -1), f + '0']),
	'',
	null
].map((fingerprint) => ({ fingerprint, official: officialModule.isOfficialFingerprint(fingerprint ?? undefined) }));

const RETIRED = Date.parse('2026-10-18T10:00:00Z');
const skew = retired.RETIRED_KEY_SKEW_MS;
const instants = [null, RETIRED - 1, RETIRED, RETIRED + skew - 1, RETIRED + skew, RETIRED + skew + 1];
const retiredCases = instants.flatMap((server) =>
	instants.map((signed) => ({
		server,
		signed,
		retiredAtMillis: RETIRED,
		beforeRetirement: retired.beforeRetirement(signed ?? undefined, RETIRED),
		signedWhileCurrent: retired.signedWhileCurrent(server ?? undefined, signed ?? undefined, RETIRED)
	}))
);

const file = {
	schema: 'thelemail-directory-scenarios/v1',
	directorySigningKey: signer.publicKey.armor(),
	scenarios: out,
	official: { addresses: officialCases, fingerprints: fingerprintCases },
	retired: retiredCases
};
writeFileSync(new URL('../../fixtures/directory/scenarios.json', import.meta.url), JSON.stringify(file, null, '\t') + '\n');
console.log(`${out.length} scenarios`);
