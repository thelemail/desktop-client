import { core, setLocale } from './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';

const SIGNER = '6e2f3c81a0b4d7e95c13f02a8b7d4e6f9a0c1b2d';

globalThis.__send = { lookup: null, failure: null };

const stubs = {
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

setLocale('en');

const { sendErrorFromApi, buildPreview, releaseDate, SendError } = await import(
	'../../web-client/packages/core/src/mail/send.ts'
);
const { ApiCallError } = await import('../../web-client/packages/core/src/api/types.ts');

const envelope = (code, extra = {}) => ({ error: { code, message: `server says ${code}`, ...extra } });
const errorCases = [
	[400, envelope('shared_alias_key_stale')],
	[409, envelope('account_key_stale')],
	[403, envelope('sender_address_suspended')],
	[403, envelope('sending_not_verified')],
	[403, envelope('domain_paused')],
	[413, envelope('payload_too_large')],
	[422, envelope('invalid_message')],
	[404, envelope('intent_not_found')],
	[429, envelope('rate_limited', { retryAfterSeconds: 42 })],
	[429, null],
	[503, envelope('scanner_unavailable', { retryAfterSeconds: 7 })],
	[503, envelope('scanner_unavailable')],
	[401, envelope('unauthorized')],
	[401, null],
	[422, envelope('content_rejected')],
	[500, envelope('internal_error')],
	[502, null],
	[403, envelope('client_not_allowed')],
	[400, envelope('invalid_request', { message: '' })],
	[404, null],
	[302, null]
];
const errors = errorCases.map(([status, env]) => {
	const e = sendErrorFromApi(new ApiCallError(status, env, 'x'), 'fallback');
	return {
		status,
		envelope: env,
		code: e.code,
		retryAfterSeconds: e.payload?.kind === 'rate_limited' ? e.payload.retryAfterSeconds : null
	};
});
const network = sendErrorFromApi(new Error('offline'), 'fallback').code;

const at = new Date(Date.UTC(2026, 11, 1, 9, 5, 7, 123));
const party = (display, address) => ({ display, address });
const previewInputs = [
	{
		to: [party('Ben', 'ben@thelemail.test')],
		subject: 'Lunch',
		body: 'Hi Ben,\nlunch?',
		fromEmail: 'ada@thelemail.test',
		fromName: 'Ada Calloway'
	},
	{
		to: [party('Ben', 'ben@thelemail.test')],
		cc: [party('', 'carla@thelemail.test')],
		bcc: [party('Hidden', 'h@thelemail.test')],
		subject: '',
		body: `  ${'Long line of text 😀 '.repeat(20)}\n\n---------- Forwarded message ---------\nFrom: x`,
		fromEmail: 'ada@thelemail.test',
		calendar: { method: 'REQUEST', ics: 'x' }
	},
	{
		to: [party('Ben "B"', 'ben@thelemail.test')],
		subject: 'Ünïcode   subject',
		body: 'é'.repeat(300),
		fromEmail: 'ada@thelemail.test',
		fromName: 'Ada'
	}
];
const previews = previewInputs.map((input) => ({
	input,
	withBcc: JSON.stringify(buildPreview(input, true, at)),
	withoutBcc: JSON.stringify(buildPreview(input, false, at))
}));

const releases = ['', '2026-12-24T08:00:00Z', '2026-12-24T08:00:00.250+02:00', 'tomorrow'].map((s) => {
	try {
		return { input: s, ms: s ? releaseDate(s).getTime() : null };
	} catch (e) {
		return { input: s, error: e instanceof SendError ? e.code : 'other' };
	}
});

mkdirSync(new URL('../../fixtures/send/', import.meta.url), { recursive: true });
writeFileSync(
	new URL('../../fixtures/send/vectors.json', import.meta.url),
	JSON.stringify({ errors, network, nowMs: at.getTime(), previews, releases }, null, '\t') + '\n'
);
console.log(`wrote ${errors.length} error, ${previews.length} preview, ${releases.length} release vectors`);
