import { spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

if (!process.execArgv.includes('--experimental-transform-types')) {
	const run = spawnSync(process.execPath, ['--experimental-transform-types', '--no-warnings', fileURLToPath(import.meta.url)], { stdio: 'inherit' });
	process.exit(run.status ?? 1);
}

const { core } = await import('./core-loader.mjs');
const { extractMime, LIMITS } = await import(core + 'search/extract/extract.ts');
const { htmlToText } = await import(core + 'search/extract/html.ts');
const { regions } = await import(core + 'search/extract/regions.ts');

const CRLF = '\r\n';
const lines = (...l) => l.join(CRLF);
const head = (extra = []) =>
	lines(
		'From: Mara Calloway <mara@thelemail.test>',
		'To: Ivo Calloway <ivo@thelemail.test>, "Calloway, June" <june@thelemail.test>',
		'Subject: Harbour survey',
		'Message-ID: <survey-1@thelemail.test>',
		'Date: Tue, 01 Sep 2026 10:00:00 +0000',
		'MIME-Version: 1.0',
		...extra
	);
const b64 = (text) => Buffer.from(text, 'utf8').toString('base64').replace(/(.{76})/g, '$1\r\n');
const nested = (subject, body) =>
	lines('From: Ivo Calloway <ivo@thelemail.test>', `Subject: ${subject}`, 'Content-Type: text/plain; charset=utf-8', '', body);

const cases = [
	['plain', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'The tide tables arrived this morning.', '')],
	['html only', lines(head(['Content-Type: text/html; charset=utf-8']), '', '<html><head><title>x</title><style>p{}</style></head><body><p>Hello <b>harbour</b> crew</p><div style="display:none">secret tracking</div><p hidden>hidden text</p><a href="https://example.test/map">the map</a> and <a href="mailto:mara@thelemail.test">mara@thelemail.test</a><img alt="Lighthouse photo" src="x.png"><table><tr><td>Berth</td><td>7</td></tr></table>&amp; &euro;10 &#x263A; &#0; &bogus;</body></html>', '')],
	['alternative same words', lines(head(['Content-Type: multipart/alternative; boundary="alt"']), '', '--alt', 'Content-Type: text/plain; charset=utf-8', '', 'Bring the survey forms.', '--alt', 'Content-Type: text/html; charset=utf-8', '', '<p>Bring the <i>survey</i> forms.</p>', '--alt--', '')],
	['alternative html adds words', lines(head(['Content-Type: multipart/alternative; boundary="alt"']), '', '--alt', 'Content-Type: text/plain; charset=utf-8', '', 'Bring the forms.', '--alt', 'Content-Type: text/html; charset=utf-8', '', '<p>Bring the forms and the <b>sextant</b>.</p>', '--alt--', '')],
	['quoted reply and signature', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'Sounds good, see you at the pier.', '', 'On Mon, 31 Aug 2026, Ivo Calloway wrote:', '> Can we meet at nine?', '> The boat leaves early.', '', '-- ', 'Mara', 'Harbour office', '')],
	['original message marker', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'Forwarding this.', '----- Original Message -----', 'From: Ivo', 'Subject: Tides', '', 'High tide at 6.', '')],
	['german attribution', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'Danke!', '', 'Am Montag schrieb Ivo:', '> Bis morgen', '')],
	['cyrillic quoted printable', lines(head(['Content-Type: text/plain; charset=utf-8', 'Content-Transfer-Encoding: quoted-printable']), '', '=D0=9F=D1=80=D0=B8=D0=B2=D0=B5=D1=82, =D0=BC=D0=B8=D1=80', '')],
	['cjk and thai base64', lines(head(['Content-Type: text/plain; charset=utf-8', 'Content-Transfer-Encoding: base64']), '', b64('港口调查报告 ภาษาไทยทดสอบ 日本語のテスト'), '')],
	['latin1 charset', lines(head(['Content-Type: text/plain; charset=iso-8859-1', 'Content-Transfer-Encoding: quoted-printable']), '', 'Caf=E9 au port, d=E9j=E0 vu.', '')],
	['unknown charset', lines(head(['Content-Type: text/plain; charset=x-unknown-harbour']), '', 'Plain ascii in an unknown charset.', '')],
	['broken utf8', head(['Content-Type: text/plain; charset=utf-8']) + CRLF + CRLF + 'Broken ÿþ bytes' + CRLF, 'latin1'],
	['encoded words', lines('From: =?UTF-8?B?0JzQsNGA0LA=?= <mara@thelemail.test>', 'To: ivo@thelemail.test', 'Subject: =?UTF-8?Q?Caf=C3=A9_survey?=', 'Message-ID: <enc@thelemail.test>', 'Content-Type: text/plain; charset=utf-8', '', 'Body', '')],
	['groups sender reply-to cc bcc', lines('From: Mara Calloway <mara@thelemail.test>', 'Sender: Office <office@thelemail.test>', 'To: Crew: ivo@thelemail.test, june@thelemail.test;', 'Cc: Pilot <pilot@thelemail.test>', 'Bcc: archive@thelemail.test', 'Reply-To: Desk <desk@thelemail.test>', 'List-ID: Harbour crew <crew.thelemail.test>', 'Subject: Roster', 'Content-Type: text/plain', '', 'Roster attached.', '')],
	['repeated headers', lines('From: First <first@thelemail.test>', 'From: Second <second@thelemail.test>', 'To: a@thelemail.test', 'To: b@thelemail.test', 'Subject: One', 'Subject: Two', 'List-ID: <one.thelemail.test>', 'List-ID: <two.thelemail.test>', 'Content-Type: text/plain', '', 'x', '')],
	['attachments inline and related', lines(head(['Content-Type: multipart/mixed; boundary="mix"']), '', '--mix', 'Content-Type: multipart/related; boundary="rel"', '', '--rel', 'Content-Type: text/html; charset=utf-8', '', '<p>Chart below</p><img src="cid:chart@x">', '--rel', 'Content-Type: image/png', 'Content-ID: <chart@x>', 'Content-Transfer-Encoding: base64', '', 'iVBORw0KGgo=', '--rel--', '--mix', 'Content-Type: application/pdf; name="Survey Report.pdf"', 'Content-Disposition: attachment; filename="Survey Report.pdf"', 'Content-Transfer-Encoding: base64', '', b64('%PDF-1.4 fake'), '--mix', 'Content-Type: image/jpeg', 'Content-Disposition: inline; filename="=?UTF-8?Q?pi=C3=A8r.jpg?="', 'Content-Transfer-Encoding: base64', '', '/9j/4AAQ', '--mix', 'Content-Type: text/plain; name="notes.txt"', 'Content-Disposition: attachment', '', 'not body text', '--mix', 'Content-Type: text/calendar; method=request; charset=utf-8', '', 'BEGIN:VCALENDAR\r\nEND:VCALENDAR', '--mix--', '')],
	['nested message', lines(head(['Content-Type: multipart/mixed; boundary="mix"']), '', '--mix', 'Content-Type: text/plain', '', 'See the forwarded note.', '--mix', 'Content-Type: message/rfc822', '', nested('Inner tides', 'Inner body about the lock gates.'), '--mix--', '')],
	['nested too deep', (() => {
		let inner = nested('Level 5', 'deepest');
		for (let level = 4; level >= 1; level--) {
			inner = lines(`From: Level ${level} <l${level}@thelemail.test>`, `Subject: Level ${level}`, 'Content-Type: multipart/mixed; boundary="n' + level + '"', '', '--n' + level, 'Content-Type: text/plain', '', `body ${level}`, '--n' + level, 'Content-Type: message/rfc822', '', inner, '--n' + level + '--', '');
		}
		return lines(head(['Content-Type: multipart/mixed; boundary="top"']), '', '--top', 'Content-Type: text/plain', '', 'top', '--top', 'Content-Type: message/rfc822', '', inner, '--top--', '');
	})()],
	['too many attachments', lines(head(['Content-Type: multipart/mixed; boundary="mix"']), '', '--mix', 'Content-Type: text/plain', '', 'many', ...Array.from({ length: 6 }, (_, i) => lines('--mix', `Content-Type: application/octet-stream; name="f${i}.bin"`, 'Content-Disposition: attachment', '', `data${i}`)), '--mix--', ''), { ...LIMITS, maxAttachments: 4 }],
	['text over the limit', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'alpha beta gamma delta epsilon zeta eta theta iota kappa', ''), { ...LIMITS, maxText: 20 }],
	['too many parts', lines(head(['Content-Type: text/plain; charset=utf-8']), '', 'one', '> two', 'three', '> four', 'five', ''), { ...LIMITS, maxParts: 3 }],
	['no content type', lines('From: a@thelemail.test', 'Subject: bare', '', 'Bare body without headers.', '')],
	['empty body', lines(head(['Content-Type: text/plain']), '', '')],
	['format flowed', lines(head(['Content-Type: text/plain; charset=utf-8; format=flowed']), '', 'This line is soft ', 'wrapped here.', '')],
	['delivery report', lines(head(['Content-Type: multipart/report; report-type=delivery-status; boundary="r"']), '', '--r', 'Content-Type: text/plain', '', 'Delivery failed.', '--r', 'Content-Type: message/delivery-status', '', 'Status: 5.1.1', '--r', 'Content-Type: message/rfc822', '', nested('Original', 'original text'), '--r--', '')]
];

const enc = (s, encoding) => Buffer.from(s, encoding ?? 'utf8');
const out = [];
for (const [name, mime, third] of cases) {
	const encoding = typeof third === 'string' ? third : undefined;
	const limits = typeof third === 'object' ? third : LIMITS;
	const bytes = new Uint8Array(enc(mime, encoding));
	const got = await extractMime(bytes, limits);
	out.push({
		name,
		mime: Buffer.from(bytes).toString('base64'),
		limits,
		expected: {
			outcome: got.outcome,
			subject: got.subject,
			participants: got.participants,
			parts: got.parts.map((p) => ({ field: p.field, text: p.text, locator: p.locator })),
			attachments: got.attachments,
			messageId: got.messageId,
			listId: got.listId,
			warnings: got.warnings
		}
	});
}

const html = [
	'<p>a</p><p>b</p>',
	'x<br>y<br/>z',
	'<ul><li>one</li><li>two</li></ul>',
	'<a href="https://a.test">https://a.test</a> <a href="https://b.test">bee</a> <a href="javascript:x">js</a>',
	'<a href="mailto:x@thelemail.test">x@thelemail.test</a>',
	'<span style="mso-hide:all">gone</span>kept',
	'<div style="color:red; display : none">gone</div>kept',
	'<script>var x = "<p>";</script>after',
	'<!-- c --><!DOCTYPE html><?xml x?>text',
	'a < b and c > d',
	'<p>&nbsp;&nbsp;spaced&nbsp;</p>',
	'<svg><svg><title>x</title></svg></svg>visible',
	'<img src="x">',
	'<td>a</td><td>b</td>',
	'line\n\n\n\nbreaks',
	'<P CLASS=x>Upper</P>',
	'<input value="v"><b>bold',
	'&#55296; &#x110000; &#65; &lt;&GT;'
];

const text = [
	'Body\n> quoted\nmore',
	'\n\n  \n',
	'Top\nOn x, y wrote:\n\n> q',
	'a\r\nb\rc',
	'--\nsig',
	'-- \nsig\n> quoted after sig',
	'a\n -- \nb'
];

const dir = new URL('../../fixtures/search/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('extract.json', dir),
	JSON.stringify(
		{
			limits: LIMITS,
			messages: out,
			html: html.map((input) => ({ input, expected: htmlToText(input) })),
			regions: text.map((input) => ({ input, expected: regions(input) }))
		},
		null,
		'\t'
	) + '\n'
);
