import { spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

if (!process.execArgv.includes('--experimental-transform-types')) {
	const run = spawnSync(process.execPath, ['--experimental-transform-types', '--no-warnings', fileURLToPath(import.meta.url)], { stdio: 'inherit' });
	process.exit(run.status ?? 1);
}

const { core } = await import('./core-loader.mjs');
const { encodeDocument, decodeDocument } = await import(core + 'search/artifacts/document.ts');

const b64 = (bytes) => Buffer.from(bytes).toString('base64');
const utf8 = (text) => new TextEncoder().encode(text);

const base = {
	extractorEpoch: 1,
	size: 48213,
	sizeVersion: 1,
	warnings: 0,
	messageId: '<survey-1@thelemail.test>',
	listId: null,
	subject: 'Harbour survey',
	participants: [
		{ role: 1, name: 'Mara Calloway', address: 'mara@thelemail.test' },
		{ role: 2, name: 'Ivo Calloway', address: 'ivo@thelemail.test' },
		{ role: 7, name: '', address: 'june@thelemail.test' }
	],
	attachments: [],
	parts: [{ field: 3, text: 'The tide tables arrived this morning.', locator: 0 }],
	attachmentStates: [],
	ocrStates: [],
	body: 2,
	attachmentMetadata: null
};

const attachments = [
	{ attachmentId: '6a3c2f0e-6c1d-4f7a-9b8e-1d2c3b4a5f60', filename: 'Survey Report.pdf', mime: 'application/pdf', size: 182044 },
	{ attachmentId: 'mime:1', filename: 'pièr.jpg', mime: 'image/jpeg', size: 4096, inline: true },
	{ attachmentId: 'mime:2', filename: 'notes.txt', mime: 'text/plain', size: 13 }
];

const documents = [
	['plain', base],
	['empty', { ...base, messageId: null, subject: null, participants: [], parts: [], size: 0, sizeVersion: 0 }],
	['list and warnings', { ...base, listId: 'crew.thelemail.test', warnings: 5 }],
	[
		'regions',
		{
			...base,
			parts: [
				{ field: 3, text: 'Sounds good, see you at the pier.', locator: 0 },
				{ field: 4, text: 'Can we meet at nine?\nThe boat leaves early.', locator: 0 },
				{ field: 8, text: 'Mara\nHarbour office', locator: 0 },
				{ field: 7, text: 'survey-1@thelemail.test' }
			]
		}
	],
	[
		'attachments',
		{
			...base,
			attachments,
			parts: [
				{ field: 3, text: 'Report attached.', locator: 0 },
				{ field: 6, text: 'Tide heights for the north berth', attachmentId: attachments[0].attachmentId, locator: 0, place: 'p1' },
				{ field: 6, text: 'High tide at six', attachmentId: 'mime:2', locator: 0, place: '' }
			],
			attachmentStates: [
				{ attachmentId: attachments[0].attachmentId, state: 2, epoch: 1 },
				{ attachmentId: 'mime:2', state: 0, epoch: 0 }
			],
			attachmentMetadata: 2
		}
	],
	[
		'settled attachment states',
		{
			...base,
			attachments: attachments.filter((a) => !a.inline),
			parts: [],
			attachmentStates: [
				{ attachmentId: attachments[0].attachmentId, state: 9, epoch: 1 },
				{ attachmentId: 'mime:2', state: 6, epoch: 1 }
			],
			attachmentMetadata: 0
		}
	],
	[
		'unicode',
		{
			...base,
			subject: 'Café 港口调查 🌊 "quoted" \\ back\tslash',
			participants: [{ role: 3, name: 'Іво Келловей', address: 'ivo@thelemail.test' }],
			parts: [
				{ field: 3, text: 'ภาษาไทย 日本語 \u0000 \u001f \u007f     </script> ﻿bom', locator: 0 },
				{ field: 3, text: '😀'.repeat(40), locator: 1 }
			]
		}
	],
	[
		'ocr',
		{
			...base,
			attachments: attachments.filter((a) => !a.inline),
			parts: [
				{ field: 6, text: 'Berth survey signed off', attachmentId: attachments[0].attachmentId, locator: 0, place: 'ocr:page:3' },
				{ field: 6, text: 'Ebbe und Flut', attachmentId: 'mime:2', locator: 0, place: 'ocr:image' }
			],
			attachmentStates: [
				{ attachmentId: attachments[0].attachmentId, state: 2, epoch: 1 },
				{ attachmentId: 'mime:2', state: 2, epoch: 1 }
			],
			ocrStates: [
				{ attachmentId: attachments[0].attachmentId, state: 10, epoch: 1, pack: 'tessdata_fast-65727574', confidence: 58, low: true, from: 1, to: 50 },
				{ attachmentId: 'mime:2', state: 0, epoch: 0, pack: '', confidence: 0, low: false, from: 0, to: 0 }
			],
			attachmentMetadata: 2
		}
	],
	['large numbers', { ...base, size: Number.MAX_SAFE_INTEGER, warnings: 2 ** 40 }],
	['every role', { ...base, participants: [1, 2, 3, 4, 5, 6, 7].map((role) => ({ role, name: `R${role}`, address: `r${role}@thelemail.test` })) }],
	['long body', { ...base, parts: [{ field: 3, text: 'harbour '.repeat(20000), locator: 0 }] }]
];

const wire = (overrides) => {
	const w = JSON.parse(new TextDecoder().decode(encodeDocument(base)));
	return utf8(JSON.stringify({ ...w, ...overrides }));
};

const normalizing = [
	[
		'old attachment epoch',
		utf8(
			JSON.stringify({
				...JSON.parse(new TextDecoder().decode(encodeDocument({ ...base, attachments: attachments.slice(2) }))),
				q: [['mime:2', 2, 0]]
			})
		)
	],
	[
		'old ocr epoch',
		utf8(
			JSON.stringify({
				...JSON.parse(new TextDecoder().decode(encodeDocument({ ...base, attachments: attachments.slice(2) }))),
				o: [['mime:2', 2, 0, 'tessdata_fast-65727574', 90, 0, 1, 1]]
			})
		)
	],
	[
		'before ocr',
		utf8(new TextDecoder().decode(encodeDocument(base)).replace(',"o":[]', ''))
	],
	['float integers', utf8(new TextDecoder().decode(encodeDocument(base)).replace('"s":48213', '"s":48213.0').replace('"v":1', '"v":1e0'))],
	['whitespace and order', utf8(JSON.stringify(JSON.parse(new TextDecoder().decode(encodeDocument(base))), null, 2))],
	['bom', new Uint8Array([0xef, 0xbb, 0xbf, ...encodeDocument(base)])]
];

const rejected = [
	['not json', utf8('{')],
	['not utf8', new Uint8Array([0x7b, 0xff, 0x7d])],
	['array', utf8('[]')],
	['null', utf8('null')],
	['version', wire({ v: 2 })],
	['epoch', wire({ e: 2 })],
	['negative epoch', wire({ e: -1 })],
	['participants not a list', wire({ p: {} })],
	['participant tuple', wire({ p: [[1, 'a']] })],
	['role', wire({ p: [[9, 'a', 'b']] })],
	['name too long', wire({ p: [[1, 'x'.repeat(513), 'b']] })],
	['attachment tuple', wire({ a: [['a', 'b', 'c', 1]] })],
	['inline', wire({ a: [['a', 'b', 'c', 1, 2]] })],
	['duplicate attachment', wire({ a: [['a', 'b', 'c', 1, 0], ['a', 'd', 'e', 2, 0]] })],
	['field', wire({ t: [[1, 'subject', null, null, null]] })],
	['part attachment', wire({ t: [[6, 'x', 'missing', null, null]] })],
	['locator', wire({ t: [[3, 'x', null, -1, null]] })],
	['attachment state id', wire({ q: [['missing', 2, 1]] })],
	['attachment state', wire({ a: [['a', 'b', 'c', 1, 0]], q: [['a', 1, 1]] })],
	['attachment epoch', wire({ a: [['a', 'b', 'c', 1, 0]], q: [['a', 2, 2]] })],
	['body', wire({ b: 0 })],
	['size', wire({ s: 1.5 })],
	['unsafe size', utf8(new TextDecoder().decode(wire({})).replace('"s":48213', '"s":9007199254740992'))],
	['message id', wire({ m: 7 })],
	['missing list id', utf8(new TextDecoder().decode(wire({})).replace('"l":null,', ''))],
	['attachment metadata', wire({ am: 12 })],
	['ocr state id', wire({ o: [['missing', 2, 1, 'p', 90, 0, 1, 1]] })],
	['ocr tuple', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, 'p', 90, 0, 1]] })],
	['ocr state', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 1, 1, 'p', 90, 0, 1, 1]] })],
	['ocr epoch', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 2, 'p', 90, 0, 1, 1]] })],
	['ocr confidence', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, 'p', 101, 0, 1, 1]] })],
	['ocr low', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, 'p', 90, 2, 1, 1]] })],
	['ocr range', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, 'p', 90, 0, 3, 2]] })],
	['ocr pack', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, '', 90, 0, 1, 1]] })],
	['ocr pack too long', wire({ a: [['a', 'b', 'c', 1, 0]], o: [['a', 2, 1, 'p'.repeat(65), 90, 0, 1, 1]] })]
];

const reject = (bytes) => {
	try {
		decodeDocument(bytes);
	} catch (error) {
		return error.message;
	}
	throw new Error('accepted');
};

const dir = new URL('../../fixtures/search/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('artifacts.json', dir),
	JSON.stringify(
		{
			documents: documents.map(([name, doc]) => {
				const bytes = encodeDocument(doc);
				decodeDocument(bytes);
				return { name, bytes: b64(bytes) };
			}),
			normalized: normalizing.map(([name, input]) => ({ name, input: b64(input), output: b64(encodeDocument(decodeDocument(input))) })),
			rejected: rejected.map(([name, input]) => ({ name, input: b64(input), error: reject(input) }))
		},
		null,
		'\t'
	) + '\n'
);
