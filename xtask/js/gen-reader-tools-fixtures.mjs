import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';
import { core } from './core-loader.mjs';

const stub = `
export async function resolve(specifier, context, next) {
	if (specifier === '$core/api/messages' || (specifier === './originalHeaders' && context.parentURL?.includes('/mail/'))) {
		return { url: 'data:text/javascript,export const reportMessage = () => {}; export const loadOriginalHeaders = () => {};', shortCircuit: true };
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(stub));

const { splitMimeHeaders } = await import(core + 'mail/render/mimeHeaders.ts');
const { buildReportRequest, capHeaderBytes } = await import(core + 'mail/report.ts');
const { parseMailto, unsubscribeMethod } = await import(core + 'mail/unsubscribe.ts');

const dir = new URL('../../fixtures/reader-tools/', import.meta.url);
mkdirSync(dir, { recursive: true });

const mimes = [
	'',
	'From: a@example.com\nTo: b@example.com\n\nHello there\n\nBye',
	'From: a@example.com\r\nTo: b@example.com\r\n\r\nBody',
	'Subject: a very long\n subject that folds\nReceived: from relay\n\tby mx.example.com\n\nBody',
	'From: a@example.com\r\nSubject: hi\r\n\r\nfirst\n\nsecond',
	'From: a@example.com\nTo: b@example.com\n',
	'From: a@example.com\nTo: b@example.com\r\n\r\n',
	'From: a@example.com\n\r\nBody',
	'From: a@example.com\r\n\nBody',
	'From: a@example.com\r\r\n\nBody',
	'just a plain body with no headers',
	'\nBody after leading blank line',
	'\r\nBody',
	': no name\n\nBody',
	'X:y',
	'Bad Name: value\n\nBody',
	'Content-Type: multipart/mixed; boundary="b"\nMIME-Version: 1.0\n\n--b\nContent-Type: text/plain\n\nhi\n--b--',
	'Subject: Café ✓ 😀\nFrom: Zoë <z@example.com>\n\nBody'
];
const split = mimes.map((mime) => ({ mime, headers: splitMimeHeaders(mime) }));

const line = (n, width) => `X-Line-${String(n).padStart(5, '0')}: ${'v'.repeat(width)}`;
const big = (lines, width, sep = '\n') => Array.from({ length: lines }, (_, i) => line(i, width)).join(sep);
const caps = [
	['short', 100],
	[big(3, 30), 64],
	[big(3, 30, '\r\n'), 64],
	[big(3, 30, '\r\n'), 51],
	['é'.repeat(40), 31],
	['😀'.repeat(20), 30],
	['a'.repeat(50), 20],
	['\n' + 'b'.repeat(50), 20],
	['ab\n' + 'é'.repeat(30), 20],
	[big(200, 40), 4096],
	[big(80, 60, '\r\n'), 4096]
].map(([block, max]) => ({ block, max, out: capHeaderBytes(block, max) }));

const reports = [];
for (const kind of ['phishing', 'spam']) {
	for (const consent of [false, true]) {
		for (const headers of [null, '', '  \n  ', '  From: a@example.com\nTo: b  \n']) {
			for (const sender of [null, undefined, '', '  ada@calloway.test  ', 'x'.repeat(400) + '@example.com', '😀'.repeat(200)]) {
				reports.push({ kind, consent, headers, sender: sender ?? null, request: buildReportRequest(kind, consent, headers, sender) });
			}
		}
	}
}

const oversized = big(1000, 60);
reports.push({ kind: 'spam', consent: true, headers: oversized, sender: 'ada@calloway.test', request: buildReportRequest('spam', true, oversized, 'ada@calloway.test') });

const uris = [
	'mailto:unsub@list.example.com',
	'MAILTO:unsub@list.example.com?subject=Remove%20me&body=Please%0D%0Aremove',
	'mailto:%20unsub@list.example.com%20',
	'mailto:?to=unsub@list.example.com',
	'mailto:not-an-address,unsub@list.example.com',
	'mailto:a@b,unsub@list.example.com',
	'mailto:unsub@list.example.com?subject=%E0%A4%A',
	'mailto:%E0%A4%A,unsub@list.example.com',
	'mailto:unsub@list.example.com?subject=line%0Aone%0D%0Atwo%0D',
	'mailto:unsub@list.example.com?subject=%20%20&body=',
	'mailto:unsub@list.example.com?Subject=Hi&BODY=There&cc=x@example.com',
	'mailto:unsub@list.example.com?subject=a&subject=b',
	'mailto:unsub@list.example.com?subject',
	'mailto:unsub@list.example.com?subject=' + 'é'.repeat(1200),
	'mailto:unsub@list.example.com?body=' + 'z'.repeat(12000),
	'mailto:unsub@list.example.com?body=a%0D%0Ab%0Dc%0Ad',
	'mailto:',
	'mailto:just-text',
	'mailto:a@b.c',
	'mailto:a@.c',
	'mailto:a@b.',
	'mailto:a b@c.d',
	'mailto:<a@b.c>',
	'mailto:a@b@c.d',
	'mailto:a@b.c.d?to=e@f.g',
	'mailto:unsub@list.example.com?subject=%2B+plus',
	'mailto:unsub@list.example.com?subject=%F0%9F%98%80',
	'mailto:unsub@list.example.com?subject=%ED%A0%80',
	'http://example.com'
];
const mailtos = uris.map((uri) => ({ uri, target: parseMailto(uri) }));

const oneClick = { url: 'https://list.example.com/u/1', tag: 'abc_DEF-123' };
const linkSets = [
	undefined,
	{},
	{ oneClick },
	{ oneClick, mailto: 'mailto:unsub@list.example.com', page: 'https://list.example.com/page' },
	{ mailto: 'mailto:unsub@list.example.com?subject=Go', page: 'https://list.example.com/page' },
	{ mailto: 'mailto:nobody', page: 'https://list.example.com/page' },
	{ mailto: 'mailto:nobody' },
	{ page: 'https://list.example.com/page' }
];
const methods = linkSets.map((links) => ({ links: links ?? null, method: unsubscribeMethod(links) }));

writeFileSync(
	new URL('cases.json', dir),
	JSON.stringify({ split, caps, reports, mailtos, methods }, null, '\t') + '\n'
);
