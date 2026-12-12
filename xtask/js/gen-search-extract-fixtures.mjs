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
	['delivery report', lines(head(['Content-Type: multipart/report; report-type=delivery-status; boundary="r"']), '', '--r', 'Content-Type: text/plain', '', 'Delivery failed.', '--r', 'Content-Type: message/delivery-status', '', 'Status: 5.1.1', '--r', 'Content-Type: message/rfc822', '', nested('Original', 'original text'), '--r--', '')],
	['mixed plain and html parts', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/plain; charset=utf-8', '', 'Plain first part.', '--m', 'Content-Type: text/html; charset=utf-8', '', '<!DOCTYPE html><html><head><title>t</title></head><body><p>Html&nbsp;part &hellip; &copy 2026 &amp &#X41; &#x1F600; &#55296;</p><ul><li> one</li><li>two</li></ul><a href="https://example.test/a">link</a><script>bad()</script><!-- note --><hr>end<br>line</body></html>', '--m--', '')],
	['html part before plain part', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/html; charset=utf-8', '', '<div>Charts <b>attached</b></div><table><tr><td>A</td><td>B</td></tr></table>', '--m', 'Content-Type: text/plain; charset=utf-8', '', 'Plain <second> part & more?', '--m--', '')],
	['rfc2231 continuations', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/plain', '', 'files', '--m', 'Content-Type: application/pdf', "Content-Disposition: attachment; filename*0*=utf-8''%D0%9E%D1%82%D1%87; filename*1=%D0%B5%D1%82.pdf", '', 'x', '--m', "Content-Type: text/plain; name*=iso-8859-1'fr'caf%E9.txt", 'Content-Disposition: attachment', '', 'y', '--m', 'Content-Type: application/octet-stream; name="plain name.bin"; NAME*2=ignored', 'Content-Disposition: attachment; filename*1="b.bin"; filename*0="a "', '', 'z', '--m--', '')],
	['encoded words joined and mixed', lines('From: =?utf-8?Q?Mara_=C3=96berg?= <mara@thelemail.test>', 'To: =?UTF-8?B?0JjQstC+?= <ivo@thelemail.test>, =?ISO-8859-1?Q?Jos=E9?= <jose@thelemail.test>', 'Subject: =?UTF-8?B?8J+Mig==?= =?UTF-8?B?IHRpZGU=?=  =?UTF-8?B?w6k=?= plain =?UTF-8?Q?a?= =?UTF-8?Q?_b?= =?iso-8859-1?q?caf=E9?=', 'Message-ID: =?UTF-8?Q?<weird@thelemail.test>?=', 'Content-Type: text/plain', '', 'x', '')],
	['encoded words split multibyte', lines('From: a@thelemail.test', 'Subject: =?UTF-8?B?w6nDqQ==?= =?UTF-8?B?w6k=?= =?UTF-8?B?4oKs?= =?UTF-8?B?4o?= =?UTF-8?B?KsIA==?=', 'Content-Type: text/plain', '', 'x', '')],
	['address edge cases', lines('From: "Calloway, Mara" (harbour) <mara@thelemail.test>', 'To: undisclosed-recipients:;, Ivo ivo@thelemail.test, "quoted@evil.test" <real@thelemail.test>, (only comment) bare@thelemail.test, "Name Only", <angle@thelemail.test>, a@thelemail.test b@thelemail.test, =?UTF-8?B?PGVuY0B0aGVsZW1haWwudGVzdD4=?=', 'Cc: Team: one@thelemail.test, Inner: two@thelemail.test;;, three@thelemail.test', 'Bcc: "esc\\"aped" <esc@thelemail.test>; semi@thelemail.test', 'Reply-To: =?UTF-8?Q?Desk?= <desk@thelemail.test>', 'Subject: addresses', 'Content-Type: text/plain', '', 'x', '')],
	['quoted printable edges', lines(head(['Content-Type: text/plain; charset=utf-8', 'Content-Transfer-Encoding: Quoted-Printable']), '', 'soft=', 'wrapped =3D equals ==3D =ZZ =4', 'lower =c3=a9 and trailing=20=20', '=E2=82', '=AC euro', 'last line=', '')],
	['quoted printable latin1 raw bytes', head(['Content-Type: text/plain; charset=iso-8859-1', 'Content-Transfer-Encoding: quoted-printable']) + CRLF + CRLF + 'r\u00e9sum\u00e9 and caf=E9' + CRLF, 'latin1'],
	['base64 unpadded and junk', lines(head(['Content-Type: text/plain; charset=utf-8', 'Content-Transfer-Encoding: BASE64 (comment)']), '', 'SGFyYm91ciBzdXJ2', '!!ZXkgZG9uZQ', '')],
	['base64 one extra char', lines(head(['Content-Type: text/plain; charset=utf-8', 'Content-Transfer-Encoding: base64']), '', 'SGVsbG8gd29ybGQhQ', '')],
	['utf16 body with bom', Buffer.concat([Buffer.from(lines(head(['Content-Type: text/plain; charset=utf-16', 'Content-Transfer-Encoding: base64']), '', Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from('Tide \u{1F30A} table', 'utf16le')]).toString('base64'), ''))])],
	['iso-2022-jp body', Buffer.concat([Buffer.from(head(['Content-Type: text/plain; charset=ISO-2022-JP', 'Content-Transfer-Encoding: 7bit']) + CRLF + CRLF), Buffer.from([0x1b, 0x24, 0x42, 0x46, 0x7c, 0x4b, 0x5c, 0x38, 0x6c, 0x1b, 0x28, 0x42]), Buffer.from(' ok' + CRLF)])],
	['shift_jis and koi8 parts', Buffer.concat([Buffer.from(lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/plain; charset=shift_jis', '', '')), Buffer.from([0x93, 0xfa, 0x96, 0x7b]), Buffer.from(lines('', '--m', 'Content-Type: text/plain; charset=koi8-r', '', '')), Buffer.from([0xf0, 0xd2, 0xc9, 0xd7, 0xc5, 0xd4]), Buffer.from(lines('', '--m--', ''))])],
	['charset outside whatwg', Buffer.concat([Buffer.from(head(['Content-Type: text/plain; charset=cp437']) + CRLF + CRLF), Buffer.from([0x82, 0x20, 0x81]), Buffer.from(CRLF)])],
	['charset label padding', lines(head(['Content-Type: text/plain; charset=" UTF-8 "']), '', 'padded label', '')],
	['digest', lines(head(['Content-Type: multipart/digest; boundary="d"']), '', '--d', '', nested('First', 'first digest body'), '--d', '', nested('Second', 'second digest body'), '--d--', '')],
	['folded headers', lines('From: Mara', '\t<mara@thelemail.test>', 'Subject: Harbour', '  survey\tfolded', 'Content-Type: text/plain;', ' charset="utf-8";', '\tformat=flowed; delsp=yes', '', 'Soft ', 'join with delsp.', '')],
	['content type comments and case', lines(head(['Content-Type: TEXT/HTML (rich) ; CHARSET="UTF-8" (x)']), '', '<P>Shouting <BR>tags</P>', '')],
	['boundary prefix and trailing space', lines(head(['Content-Type: multipart/mixed; boundary="b"']), '', '--b  ', 'Content-Type: multipart/alternative; boundary="b1"', '', '--b1', 'Content-Type: text/plain', '', 'inner plain', '--b1', 'Content-Type: text/html', '', '<p>inner html extra words</p>', '--b1--', '--b \t', 'Content-Type: text/plain', '', 'second', '--bx', 'not a boundary', '--b--', 'epilogue', '')],
	['missing terminator', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', 'preamble', '--m', 'Content-Type: text/plain', '', 'unterminated part', '--m', 'Content-Type: application/zip; name=archive.zip', '', 'PK')],
	['attachment names and global', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/plain', '', 'body', '--m', 'Content-Type: application/octet-stream', 'Content-Disposition: attachment', '', 'noname', '--m', 'Content-Type: message/global', '', nested('Global inner', 'global body'), '--m', 'Content-Type: IMAGE/PNG; name="=?UTF-8?B?w6kucG5n?="', 'Content-Disposition: INLINE', '', 'png', '--m', 'Content-Type: text/calendar; charset=utf-8; method=" publish "', 'Content-Transfer-Encoding: base64', '', b64('BEGIN:VCALENDAR\r\n\r\n\n'), '--m--', '')],
	['bom and empty list id', Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(lines('From: a@thelemail.test', 'List-ID:   ', 'Subject: bom', 'Content-Type: text/plain; charset=utf-8', '', '\ufeffbody after bom', ''))])],
	['no blank line', 'From: a@thelemail.test' + CRLF + 'Subject: headers only'],
	['lf only and bare cr', 'From: a@thelemail.test\nSubject: lf\nContent-Type: text/plain\n\nline one\rstill one\nline two\n'],
	['message id and subject encoded', lines('From: a@thelemail.test', 'Message-ID:   <spaced@thelemail.test>  ', 'Subject: =?UTF-8?Q?=E2=9C=93_done?=', 'Content-Type: text/plain', '', 'x', '')],
	['nested html only rfc822', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/plain', '', 'outer', '--m', 'Content-Type: message/rfc822', 'Content-Disposition: inline', '', lines('From: "Ivo" <ivo@thelemail.test>', 'To: Crew: a@thelemail.test;', 'Subject: inner html', 'Content-Type: text/html', '', '<p>inner <b>html</b> body</p>'), '--m--', '')],
	['html with plain alternative empty', lines(head(['Content-Type: multipart/alternative; boundary="a"']), '', '--a', 'Content-Type: text/plain', '', '   ', '--a', 'Content-Type: text/html', '', '<p>only html counts</p>', '--a--', '')],
	['attachment disposition on text', lines(head(['Content-Type: multipart/mixed; boundary="m"']), '', '--m', 'Content-Type: text/html; charset=utf-8', 'Content-Disposition: attachment; filename=page.html', '', '<p>attached page</p>', '--m', 'Content-Type: text/csv; name=rows.csv', '', 'a,b', '--m--', '')]
];

const enc = (s, encoding) => Buffer.from(s, encoding ?? 'utf8');
const out = [];
for (const [name, mime, third] of cases) {
	const encoding = typeof third === 'string' ? third : undefined;
	const limits = typeof third === 'object' ? third : LIMITS;
	const bytes = new Uint8Array(Buffer.isBuffer(mime) ? mime : enc(mime, encoding));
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
	'&#55296; &#x110000; &#65; &lt;&GT;',
	'<a href=https://u.test/x?a=1&amp;b=2>unquoted</a> <a HREF = "  MAILTO:Desk@thelemail.test ">desk@thelemail.test</a>',
	'<div style="DISPLAY:NONE"><p>nested <span>hidden</span></p></div>shown <p style="visibility : hidden">no</p><p style="x;  visibility:hidden">no</p>',
	'<div hidden=false>gone</div><template><p>t</p></template><noscript>n</noscript><iframe>f</iframe>ok',
	'&#x1F30A; &#0; &#xD800; &AMP; &Nbsp; &shy;soft &zwnj;x &unknown; & bare &#; &#x;',
	'<p>tab\there</p><pre>  pre  </pre><h1>Head</h1>text\u00a0nbsp\u2028sep',
	'<' + 'x'.repeat(80) + ' a=1>long tag</' + 'x'.repeat(80) + '>',
	'<img alt="Chart &amp; table" src=x><img alt="">',
	'<a href="https://a.test">outer <a href="https://b.test">inner</a> tail</a>',
	'<p>unclosed <b attr="never closed',
	'<style>p{}</style><STYLE>q{}</STYLE>after style',
	'<br><br><br><br>gap',
	'<td> cell </td><th>head</th>',
	'<span style="mso-hide: ALL ;">x</span><span style=";display:none">y</span><span style="xdisplay:none">z</span>'
];

const text = [
	'Body\n> quoted\nmore',
	'\n\n  \n',
	'Top\nOn x, y wrote:\n\n> q',
	'a\r\nb\rc',
	'--\nsig',
	'-- \nsig\n> quoted after sig',
	'a\n -- \nb',
	'Thanks\n\nOn Tue, Ivo Calloway <ivo@thelemail.test> wrote:\n\n\n> one\n>two',
	'Merci\nLe lundi, Ivo a écrit :\n> salut',
	'Спасибо\nИво написала:\n> привет',
	'Top\n-- Original Message --\nrest\n> q\n-- \nnot sig',
	'Text\n  > indented quote\nWROTE:\n> upper',
	'Para\n\n-----Ursprüngliche Nachricht-----\nVon: x'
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
