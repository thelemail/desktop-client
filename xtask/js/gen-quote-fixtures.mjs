import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { core, setLocale, setMailLocale } from './core-loader.mjs';

const require = createRequire(new URL('../../web-client/packages/core/package.json', import.meta.url));
const { JSDOM } = require('jsdom');
const dom = new JSDOM('<!doctype html><html><head></head><body></body></html>');
globalThis.window = dom.window;
globalThis.document = dom.window.document;
globalThis.DOMParser = dom.window.DOMParser;
globalThis.Element = dom.window.Element;
globalThis.Node = dom.window.Node;
globalThis.NodeFilter = dom.window.NodeFilter;

const { splitQuotedHtml, splitQuotedText } = await import(core + 'mail/render/quoteSplit.ts');
const { renderBody, buildSrcDoc } = await import(core + 'mail/render/renderBody.ts');
const quote = await import(core + 'mail/quote.ts');
const { focusIdOf, foldRows, initialOpenIds } = await import(core + 'mail/threadFold.ts');

const dir = new URL('../../fixtures/render/', import.meta.url);
const write = (name, value, indent = '\t') => writeFileSync(new URL(name, dir), JSON.stringify(value, null, indent) + '\n');

setLocale('en');
setMailLocale('dmy', '24', 'UTC');

const LONG = 'A long paragraph of earlier discussion that keeps going for a while. '.repeat(12);

const src = (n, html, text) => ({
	fromDisplay: n % 2 ? 'Ada Calloway' : 'Bo Calloway',
	fromAddress: n % 2 ? 'ada@calloway.test' : 'bo@calloway.test',
	toLine: 'cy@calloway.test',
	epoch: Date.UTC(2026, 8, n + 1, 9, 30),
	subject: 'Re: Plans',
	html,
	text
});

const growingHtml = [];
{
	let html = `<p>${LONG}</p>`;
	for (let n = 1; n <= 6; n++) {
		html = `<p>Reply number ${n}.</p>${quote.replyQuoteHtml(src(n, html))}`;
		growingHtml.push([`growing-${n}`, html]);
	}
}

const growingText = [];
{
	let text = LONG;
	for (let n = 1; n <= 6; n++) {
		text = `Reply number ${n}.\n\n${quote.replyQuoteText(src(n, undefined, text))}`;
		growingText.push([`growing-${n}`, text]);
	}
}

const gmailAttr = (who) =>
	`<div dir="ltr" class="gmail_attr">On Tue, 3 Nov 2026 at 10:00, ${who} &lt;<a href="mailto:bo@calloway.test">bo@calloway.test</a>&gt; wrote:<br></div>`;
const gmailBq = (inner) =>
	`<blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex">${inner}</blockquote>`;

const htmlCases = [
	['gmail-reply', `<div dir="ltr">Thanks!</div><br>${quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))}`],
	...growingHtml,
	['gmail-native', `<div dir="ltr">Sounds good, see you then.</div><br><div class="gmail_quote">${gmailAttr('Bo Calloway')}${gmailBq('<div dir="ltr">Lunch on Friday?</div>')}</div>`],
	['gmail-container', `<div dir="ltr">Ok</div><br><div class="gmail_quote gmail_quote_container">${gmailAttr('Bo')}${gmailBq('<div>x</div>')}</div>`],
	['gmail-signature', `<div dir="ltr">See below.<br clear="all"><div><br></div>-- <br><div dir="ltr" class="gmail_signature" data-smartmail="gmail_signature">Ada Calloway<br>Calloway &amp; Co</div></div><br><div class="gmail_quote">${gmailAttr('Bo')}${gmailBq('<div>Earlier</div>')}</div>`],
	['gmail-class-case', `<div>Ok</div><div class="GMAIL_QUOTE">${gmailAttr('Bo')}${gmailBq('<div>x</div>')}</div>`],
	['gmail-nested', `<div>Top</div><div class="gmail_quote">${gmailAttr('Bo')}${gmailBq(`<div>Middle</div><div class="gmail_quote">${gmailAttr('Cy')}${gmailBq('<div>Bottom</div>')}</div>`)}</div>`],
	['forward-in-quote', `<p>Got it.</p>${quote.replyQuoteHtml(src(2, `<p>fyi</p>${quote.forwardQuoteHtml(src(1, `<p>${LONG}</p>`))}`))}`],
	['forward-in-main', `<p>fyi</p>${quote.forwardQuoteHtml(src(1, `<p>${LONG}</p>`))}`],
	['forward-gmail-native', '<div dir="ltr"><br><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">---------- Forwarded message ---------<br>From: <strong class="gmail_sendername" dir="auto">Bo Calloway</strong> <span dir="auto">&lt;<a href="mailto:bo@calloway.test">bo@calloway.test</a>&gt;</span><br>Date: Tue, 3 Nov 2026 at 10:00<br>Subject: Plans<br>To: &lt;<a href="mailto:ada@calloway.test">ada@calloway.test</a>&gt;<br></div><br><br><div dir="ltr">Original body</div></div></div>'],
	['forward-apple', '<html><body><div>FYI</div><div><br><blockquote type="cite"><div>Begin forwarded message:</div><br class="Apple-interchange-newline"><div><span><b>From: </b></span>Bo Calloway &lt;bo@calloway.test&gt;<br><span><b>Subject: </b></span>Plans<br><span><b>Date: </b></span>3 November 2026 at 10:00:00 CET<br></div><br><div>Body</div></blockquote></div></body></html>'],
	['forward-only-text', '<p>---------- Forwarded message ---------<br>From: Bo</p><p>Body</p>'],
	['wrapper-many-children', `<div class="wrap"><p>First line.</p><p>Second line.</p><p>Third line.</p>${quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))}</div>`],
	['deep-wrapper', `<div><div><section><div><p>Deep reply.</p>${quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))}</div></section></div></div>`],
	['outlook-divrplyfwdmsg', `<div class="WordSection1"><p>Sounds good.</p></div><hr><div id="divRplyFwdMsg"><b>From:</b> Ada &lt;ada@calloway.test&gt;<br><b>Sent:</b> Monday, September 1, 2026 9:30 AM<br><b>Subject:</b> Plans</div><div><p>${LONG}</p></div>`],
	['outlook-prefixed-id', `<div><p>Fine.</p></div><div id="x_divRplyFwdMsg"><b>From:</b> Ada<br><b>Sent:</b> Monday</div><div>${LONG}</div>`],
	['outlook-id-case', `<div><p>Fine.</p></div><div id="DIVRPLYFWDMSG"><b>Von:</b> Ada<br><b>Gesendet:</b> Montag</div><div>${LONG}</div>`],
	['outlook-appendonsend', `<div>Sounds good.</div><div id="appendonsend"></div><hr><div><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> Bo</div><div><p>${LONG}</p></div>`],
	['outlook-message-header', `<p>Agreed.</p><div class="OutlookMessageHeader"><b>From:</b> Bo<br><b>Date:</b> Mon</div><p>Older</p>`],
	['outlook-desktop', `<div class="WordSection1"><p class="MsoNormal">Thanks, approved.<o:p></o:p></p><p class="MsoNormal"><o:p>&nbsp;</o:p></p><div style="border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0cm 0cm 0cm"><p class="MsoNormal"><b>From:</b> Bo Calloway &lt;bo@calloway.test&gt;<br><b>Sent:</b> 03 November 2026 10:00<br><b>To:</b> Ada Calloway &lt;ada@calloway.test&gt;<br><b>Subject:</b> Budget<o:p></o:p></p></div><p class="MsoNormal"><o:p>&nbsp;</o:p></p><p class="MsoNormal">Please approve.<o:p></o:p></p></div>`],
	['outlook-desktop-de', `<div class="WordSection1"><p class="MsoNormal">Passt.</p><div style="border:none;border-top:solid #E1E1E1 1.0pt"><p class="MsoNormal"><b>Von:</b> Bo Calloway &lt;bo@calloway.test&gt;<br><b>Gesendet:</b> Dienstag, 3. November 2026 10:00<br><b>An:</b> Ada<br><b>Betreff:</b> Budget</p></div><p class="MsoNormal">Bitte freigeben.</p></div>`],
	['outlook-desktop-fr', `<div><p>Parfait.</p><div><p><b>De :</b> Bo Calloway<br><b>Envoyé :</b> mardi 3 novembre 2026 10:00<br><b>À :</b> Ada</p></div><p>Merci</p></div>`],
	['outlook-desktop-ru', `<div><p>Да.</p><div><p><b>От:</b> Bo Calloway<br><b>Отправлено:</b> 3 ноября 2026 г. 10:00<br><b>Кому:</b> Ada</p></div><p>Текст</p></div>`],
	['outlook-original-message', `<div><p>See below.</p><div>-----Original Message-----<br>From: Bo &lt;bo@calloway.test&gt;<br>Sent: Monday<br>Subject: x</div><div>${LONG}</div></div>`],
	['outlook-starred-header', `<p>Ok</p><p>*From:* Bo<br>*Sent:* Monday</p><p>Old</p>`],
	['header-too-far', `<p>Ok</p><div>From: Bo<br>a<br>b<br>c<br>d<br>Sent: Monday</div><p>Old</p>`],
	['header-from-only', `<p>Ok</p><div>From: Bo Calloway</div><p>Body</p>`],
	['header-from-empty', `<p>Ok</p><div>From:<br>Sent: x</div><p>Body</p>`],
	['header-in-span', `<p>Ok</p><span>From: Bo<br>Sent: Monday</span><p>Old</p>`],
	['header-leading-dash', `<p>Ok</p><div>- note<br>From: Bo<br>Sent: x</div><p>Old</p>`],
	['header-first', `<div>From: Bo<br>Sent: Monday</div><p>Old</p>`],
	['apple-reply', `<html><head><meta http-equiv="content-type" content="text/html; charset=utf-8"></head><body style="overflow-wrap: break-word;">Yes.<br id="lineBreakAtBeginningOfMessage"><div><br><blockquote type="cite"><div>On 3 Nov 2026, at 10:00, Bo Calloway &lt;bo@calloway.test&gt; wrote:</div><br class="Apple-interchange-newline"><div><div>Ready?</div></div></blockquote></div><br></body></html>`],
	['apple-attr-outside', `<div>Yes.</div><div><br></div><div>On 3 Nov 2026, at 10:00, Bo Calloway &lt;bo@calloway.test&gt; wrote:</div><blockquote type="cite"><div>Ready?</div></blockquote>`],
	['cite-type-case', `<div>Yes.</div><div>On Tue, Bo wrote:</div><blockquote type="CITE"><div>Ready?</div></blockquote>`],
	['thunderbird', `<p>Works for me.</p><div class="moz-cite-prefix">On 03/11/2026 10:00, Bo Calloway wrote:<br></div><blockquote type="cite" cite="mid:1@calloway.test"><p>Shall we?</p></blockquote><br>`],
	['thunderbird-signature', `<p>Works.</p><div class="moz-cite-prefix">On 03/11/2026 10:00, Bo wrote:<br></div><blockquote type="cite">x</blockquote><br><div class="moz-signature">-- <br>Ada</div>`],
	['proton', `<div>Sure</div><div class="protonmail_quote">On Tuesday, 3 November 2026 at 10:00, Bo Calloway &lt;bo@calloway.test&gt; wrote:<br><blockquote class="protonmail_quote" type="cite"><div>Plans?</div></blockquote><br></div>`],
	['proton-signature', `<div>Sure</div><div class="protonmail_signature_block"><div>Sent with Proton Mail</div></div><div class="protonmail_quote">On Tue, Bo wrote:<br><blockquote class="protonmail_quote" type="cite">x</blockquote></div>`],
	['yahoo', `<div class="ydp1"><div>Yes</div></div><div id="yahoo_quoted_123" class="yahoo_quoted"><div style="font-family:Helvetica"><div>On Tuesday, 3 November 2026, 10:00:00 GMT, Bo Calloway &lt;bo@calloway.test&gt; wrote:</div><div><br></div><div>Plans?</div></div></div>`],
	['fastmail', `<div>Sure thing.</div><div><br></div><div>On Tue, 3 Nov 2026, at 10:00, Bo Calloway wrote:</div><blockquote type="cite" id="qt"><div>Plans?</div></blockquote><div><br></div>`],
	['unattributed-middle', '<p>He said</p><blockquote>something wise</blockquote><p>and I agree.</p>'],
	['unattributed-trailing', '<p>A poem I like:</p><blockquote>roses are red</blockquote>'],
	['unattributed-then-attributed', `<p>Quote:</p><blockquote>wise</blockquote><p>More.</p><div>On Tue, Bo wrote:</div><blockquote>old</blockquote>`],
	['only-quote', quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))],
	['only-blockquote', '<div>On Tue, Bo wrote:</div><blockquote>x</blockquote>'],
	['image-only-reply', `<p><img src="cid:a@b"></p>${quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))}`],
	['media-reply', `<p><video src="data:video/mp4;base64,AA"></video></p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote>`],
	['attr-wrapped', `<p>Yes.</p><div>On Mon, Sep 1, 2026 at 9:30 AM Ada Calloway\n&lt;ada@calloway.test&gt; wrote:</div><blockquote><p>${LONG}</p></blockquote>`],
	['attr-two-blocks', `<p>Yes.</p><div>On Mon, Sep 1, 2026 at 9:30 AM Ada Calloway</div><div>&lt;ada@calloway.test&gt; wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-pt', `<p>Ok.</p><div>Em seg., 1 de set. de 2026 às 09:30, Ada escreveu:</div><blockquote><p>${LONG}</p></blockquote>`],
	['attr-ru', `<p>Ok.</p><div>1 сент. 2026 г., в 9:30, Ada &lt;ada@calloway.test&gt; пишет:</div><blockquote><p>${LONG}</p></blockquote>`],
	['attr-ru-napisal', `<p>Ok.</p><div>Вт, 3 нояб. 2026 г. в 10:00, Bo &lt;bo@calloway.test&gt; написал(а):</div><blockquote><p>x</p></blockquote>`],
	['attr-ru-upper', `<p>Ok.</p><div>Bo ПИШЕТ:</div><blockquote><p>x</p></blockquote>`],
	['attr-fr', `<p>Ok.</p><div>Le mar. 3 nov. 2026 à 10:00, Bo Calloway &lt;bo@calloway.test&gt; a écrit :</div><blockquote><p>x</p></blockquote>`],
	['attr-fr-upper', `<p>Ok.</p><div>LE MAR. 3 NOV., BO A ÉCRIT :</div><blockquote><p>x</p></blockquote>`],
	['attr-de', `<p>Ok.</p><div>Am Di., 3. Nov. 2026 um 10:00 Uhr schrieb Bo Calloway &lt;bo@calloway.test&gt;:</div><blockquote><p>x</p></blockquote>`],
	['attr-de-suffix', `<p>Ok.</p><div>Am 3. Nov. 2026 schrieb Bo:</div><blockquote><p>x</p></blockquote>`],
	['attr-es', `<p>Ok.</p><div>El mar, 3 nov 2026 a las 10:00, Bo Calloway (&lt;bo@calloway.test&gt;) escribió:</div><blockquote><p>x</p></blockquote>`],
	['attr-sv', `<p>Ok.</p><div>Den tis 3 nov. 2026 kl 10:00 skrev Bo Calloway &lt;bo@calloway.test&gt;:</div><blockquote><p>x</p></blockquote>`],
	['attr-nl', `<p>Ok.</p><div>Op di 3 nov 2026 om 10:00 schreef Bo Calloway &lt;bo@calloway.test&gt;:</div><blockquote><p>x</p></blockquote>`],
	['attr-it', `<p>Ok.</p><div>Il giorno mar 3 nov 2026 alle ore 10:00 Bo Calloway &lt;bo@calloway.test&gt; ha scritto:</div><blockquote><p>x</p></blockquote>`],
	['attr-pl', `<p>Ok.</p><div>W dniu 3.11.2026 o 10:00, Bo Calloway pisze napisał(a):</div><blockquote><p>x</p></blockquote>`],
	['attr-pl-napisala', `<p>Ok.</p><div>W dniu wt., 3 lis 2026 Bo napisała:</div><blockquote><p>x</p></blockquote>`],
	['attr-de-at-end', `<p>Ok.</p><div>Am 3. Nov. 2026 um 10:00 Bo Calloway schrieb:</div><blockquote><p>x</p></blockquote>`],
	['attr-sv-upper', `<p>Ok.</p><div>DEN TIS BO SKREV:</div><blockquote><p>x</p></blockquote>`],
	['attr-long-s', `<p>Ok.</p><div>Am 3. Nov. Bo ſchrieb:</div><blockquote><p>x</p></blockquote>`],
	['attr-kelvin', `<p>Ok.</p><div>Den tis Bo sKrev:</div><blockquote><p>x</p></blockquote>`],
	['attr-word-glued', `<p>Ok.</p><div>Onward Bo wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-word-glued-suffix', `<p>Ok.</p><div>On Tue Bowrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-unicode-boundary', `<p>Ok.</p><div>On éBo éwrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-298', `<p>Ok.</p><div>On ${'x'.repeat(298)} wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-299', `<p>Ok.</p><div>On ${'x'.repeat(299)} wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-emoji-149', `<p>Ok.</p><div>On ${'😀'.repeat(149)} wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-emoji-150', `<p>Ok.</p><div>On ${'😀'.repeat(150)} wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-ru-emoji', `<p>Ok.</p><div>${'😀'.repeat(150)} пишет:</div><blockquote><p>x</p></blockquote>`],
	['attr-ru-emoji-short', `<p>Ok.</p><div>${'😀'.repeat(149)} пишет:</div><blockquote><p>x</p></blockquote>`],
	['attr-pair-400', `<p>Ok.</p><div>On ${'y '.repeat(100)}</div><div>${'z '.repeat(95)}wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-pair-401', `<p>Ok.</p><div>On ${'y '.repeat(100)}</div><div>${'z '.repeat(96)}wrote:</div><blockquote><p>x</p></blockquote>`],
	['attr-whitespace', `<p>Ok.</p><div> On Tue,　Bo﻿ wrote : </div><blockquote><p>x</p></blockquote>`],
	['attr-nel', `<p>Ok.</p><div>On Tue, Bo wrote:\u0085</div><blockquote><p>x</p></blockquote>`],
	['attr-in-last-child', `<p>Ok.</p><div><p>Some context</p><p>On Tue, Bo wrote:</p></div><blockquote><p>x</p></blockquote>`],
	['attr-text-node', `Ok.<br>On Tue, Bo wrote:<blockquote><p>x</p></blockquote>`],
	['attr-comment-between', `<p>Ok.</p><div>On Tue, Bo wrote:</div><!-- c --><blockquote><p>x</p></blockquote>`],
	['attr-empty-between', `<p>Ok.</p><div>On Tue, Bo wrote:</div><div> </div><span></span><blockquote><p>x</p></blockquote>`],
	['trailing-empty-wrappers', `<p>Ok.</p>${quote.replyQuoteHtml(src(1, `<p>${LONG}</p>`))}<div><br></div>`],
	['trailing-content', `<p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote><p>Inline answer.</p>`],
	['trailing-image', `<p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote><p><img src="cid:x"></p>`],
	['trailing-style', `<p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote><style>.late{color:red}</style>`],
	['trailing-in-parent', `<div><p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote></div><p>after parent</p>`],
	['inline-replies', `<div>On Tue, Bo wrote:</div><blockquote>Question one?</blockquote><p>Answer one.</p><blockquote>Question two?</blockquote><p>Answer two.</p>`],
	['styles-carried', `<style>.x{color:red}</style><p>Ok.</p>${quote.replyQuoteHtml(src(1, `<p class="x">${LONG}</p>`))}`],
	['styles-many', `<style>.a{}</style><p>Ok.</p><style media="print">.b{}</style>${quote.replyQuoteHtml(src(1, '<p>x</p>'))}<style>.c{}</style>`],
	['head-and-body', `<html><head><title>T</title><style>p{margin:0}</style></head><body><p>Ok.</p>${quote.replyQuoteHtml(src(1, '<p>x</p>'))}</body></html>`],
	['template-skipped', `<p>Ok.</p><template><div>On Tue, Bo wrote:</div></template><div>On Tue, Bo wrote:</div><blockquote>x</blockquote>`],
	['nested-blockquote-attr-inside', `<p>Top</p><blockquote><div>On Mon, Cy wrote:</div><blockquote>deep</blockquote></blockquote>`],
	['blockquote-in-table', `<table><tr><td><p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote></td></tr></table>`],
	['table-after-quote', `<p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote><table><tr><td> </td></tr></table>`],
	['svg-after-quote', `<p>Ok.</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote><svg></svg>`],
	['br-attribution', `<p>Ok.<br>On Tue, Bo wrote:<br></p><blockquote>x</blockquote>`],
	['attr-in-pre', `<pre>Ok.\n\nOn Tue, Bo wrote:</pre><blockquote>x</blockquote>`],
	['forward-marker-variants', `<p>FYI</p><div>-------- Message transféré --------</div><div>De : Bo</div>`],
	['forward-de', `<p>Siehe unten</p><div>-------- Weitergeleitete Nachricht --------</div><div>Von: Bo</div>`],
	['forward-ru', `<p>См.</p><div>-------- Пересылаемое сообщение --------</div>`],
	['forward-quoted-prefix', `<p>FYI</p><div>&gt; ---------- Forwarded message ---------</div>`],
	['forward-inline-dashes', `<p>a --- Forwarded message</p>`],
	['forward-first-line-of-quote', `<p>Note</p><div class="gmail_quote"><div>---------- Forwarded message ---------<br>From: Bo</div><div>body</div></div>`],
	['empty', ''],
	['whitespace', '   \n  '],
	['text-only', 'just text, no tags'],
	['no-quote', '<p>Hello</p><p>World</p>'],
	['entities', `<p>a &amp; b &lt;c&gt; &nbsp;</p><div>On Tue, &quot;Bo&quot; wrote:</div><blockquote>&lt;x&gt; &amp; y</blockquote>`],
	['attributes-kept', `<p id="top" class="lead" style="color:#333">Ok.</p><div class="gmail_quote" data-x="1"><div class="gmail_attr" dir="ltr">On Tue, Bo wrote:</div><blockquote class="gmail_quote" style="margin:0">x</blockquote></div>`],
	['rtl', `<div dir="rtl">حسنا</div><div dir="rtl">On Tue, Bo wrote:</div><blockquote dir="rtl">مرحبا</blockquote>`],
	['comments-kept', `<p>Ok.<!-- a --></p><!-- b --><div>On Tue, Bo wrote:</div><blockquote><!-- c -->x</blockquote><!-- d -->`]
];

const textCases = [
	['one-line-reply', `Thanks!\n\n${quote.replyQuoteText(src(1, undefined, LONG))}`],
	...growingText,
	['single-quoted-line', 'Sure.\n\nOn Mon, Sep 1, 2026, Ada <ada@calloway.test> wrote:\n> see you then'],
	['interleaved', ['On Mon, Sep 1, 2026, Ada <ada@calloway.test> wrote:', '> first question', '> still first', '', 'Answer one.', '', '> second question', '> still second', '', 'Answer two.'].join('\n')],
	['interleaved-trailing-quote', ['Top answer.', '', 'On Mon, Ada wrote:', '> first', '', 'Middle.', '', 'On Tue, Bo wrote:', '> second', '> more'].join('\n')],
	['signature-after-quote', ['Sure.', '', 'On Mon, Sep 1, 2026, Ada <ada@calloway.test> wrote:', '> one', '> two', '', '-- ', 'Bo'].join('\n')],
	['signature-no-space', ['Sure.', '', 'On Mon, Ada wrote:', '> one', '', '--', 'Bo'].join('\n')],
	['signature-without-quote', ['Sure.', '', '-- ', 'Bo'].join('\n')],
	['text-after-quote-no-sig', ['Sure.', '', 'On Mon, Ada wrote:', '> one', '', 'Bo'].join('\n')],
	['outlook-original', ['Sounds good.', '', '-----Original Message-----', 'From: Ada <ada@calloway.test>', 'Sent: Monday, September 1, 2026 9:30 AM', 'Subject: Plans', '', LONG].join('\n')],
	['outlook-original-de', ['Passt.', '', '-----Ursprüngliche Nachricht-----', 'Von: Ada', 'Gesendet: Montag', '', 'Alt'].join('\n')],
	['outlook-original-fr', ['Ok.', '', "----- Message d'origine -----", 'De : Ada', '', 'Vieux'].join('\n')],
	['outlook-original-ru', ['Да.', '', '-----Исходное сообщение-----', 'От: Ada', '', 'Старое'].join('\n')],
	['outlook-header-block', ['Sounds good.', '', 'From: Ada <ada@calloway.test>', 'Sent: Monday, September 1, 2026 9:30 AM', 'To: Bo <bo@calloway.test>', 'Subject: Plans', '', LONG].join('\n')],
	['outlook-header-starred', ['Ok.', '', '*From:* Ada', '*Sent:* Monday', '', 'Old'].join('\n')],
	['outlook-header-de', ['Ok.', '', 'Von: Ada', 'An: Bo', 'Datum: Montag', '', 'Alt'].join('\n')],
	['outlook-header-too-far', ['Ok.', '', 'From: Ada', 'a', 'b', 'c', 'd', 'Sent: Monday', '', 'Old'].join('\n')],
	['header-before-quote', ['Ok.', '', 'From: Ada', 'Sent: Mon', '', 'On Tue, Bo wrote:', '> x'].join('\n')],
	['forward-in-quote', `Got it.\n\n${quote.replyQuoteText(src(2, undefined, `fyi\n\n---------- Forwarded message ---------\nFrom: Ada\n\n${LONG}`))}`],
	['forward-in-main', `fyi\n\n---------- Forwarded message ---------\nFrom: Ada\n\n${LONG}`],
	['forward-builder', quote.forwardQuoteText(src(1, undefined, 'Body line\nSecond'))],
	['forward-begin', 'FYI\n\nBegin forwarded message:\n\nFrom: Bo\nSubject: x\n\nBody'],
	['forward-crlf', 'FYI\r\n\r\n---------- Forwarded message ---------\r\nFrom: Bo\r\n\r\nBody'],
	['forward-cr-only', 'FYI\r---------- Forwarded message ---------\rFrom: Bo'],
	['forward-ls', 'FYI ---------- Forwarded message ---------'],
	['forward-quoted', 'Look\n> ---------- Forwarded message ---------\n> From: Bo'],
	['forward-first-line-of-quote', ['Note', '', 'From: Bo', 'Sent: Mon', '---------- Forwarded message ---------'].join('\n')],
	['only-quote', quote.replyQuoteText(src(1, undefined, LONG))],
	['needs-attribution', 'Look at this:\n> a\n> b'],
	['attr-two-lines', ['Yes.', '', 'On Mon, Sep 1, 2026 at 9:30 AM Ada Calloway', '<ada@calloway.test> wrote:', '> x'].join('\n')],
	['attr-pl', ['Ok.', '', 'W dniu 3.11.2026 o 10:00, Bo napisał:', '> x'].join('\n')],
	['attr-ru', ['Ок.', '', '3 нояб. 2026 г., в 10:00, Bo <bo@calloway.test> написал:', '> x'].join('\n')],
	['attr-blank-before-quote', ['Ok.', '', 'On Mon, Ada wrote:', '', '', '> x'].join('\n')],
	['crlf-reply', 'Thanks!\r\n\r\nOn Mon, Ada wrote:\r\n> x\r\n> y\r\n'],
	['indented-quote', 'Ok\n\nOn Mon, Ada wrote:\n   > x\n\t> y'],
	['nested-quote', 'Ok\n\nOn Mon, Ada wrote:\n> On Sun, Bo wrote:\n> > older\n> newer'],
	['trailing-blank-lines', 'Ok\n\nOn Mon, Ada wrote:\n> x\n\n\n  \n'],
	['trailing-whitespace-main', 'Ok   \t\n\n\nOn Mon, Ada wrote:\n> x'],
	['emoji-attr', `Ok\n\nOn ${'😀'.repeat(150)} wrote:\n> x`],
	['emoji-attr-short', `Ok\n\nOn ${'😀'.repeat(149)} wrote:\n> x`],
	['empty', ''],
	['blank-lines', '\n\n\n'],
	['plain', 'Just a note.\nNothing quoted.'],
	['unicode-ws-lines', 'Ok\n　\nOn Mon, Ada wrote:\n > x'],
	['nel-line', 'Ok\n\nOn Mon, Ada wrote:\u0085\n> x']
];

const split = {
	html: htmlCases.map(([name, input]) => ({ name, input, ...splitQuotedHtml(input) })),
	text: textCases.map(([name, input]) => ({ name, input, ...splitQuotedText(input) }))
};
write('quote-split.json', split);

const blank = buildSrcDoc('', false);
const baseStyle = blank.slice(blank.indexOf('<style>') + 7, blank.indexOf('</style>'));
const lean = (doc) => (doc == null ? null : doc.replace(baseStyle, ''));

const renderCases = [];
for (const [name, html] of htmlCases) {
	const r = await renderBody({ html, stripTracking: true });
	renderCases.push({ name, html, srcDoc: lean(r.srcDoc), contentHtml: r.contentHtml ?? null, quoted: lean(r.quoted?.srcDoc), forwarded: !!r.forwarded });
}
for (const [name, text] of textCases) {
	const r = await renderBody({ text, stripTracking: true });
	renderCases.push({ name: `text-${name}`, text, srcDoc: lean(r.srcDoc), contentText: r.contentText ?? null, quoted: lean(r.quoted?.srcDoc), forwarded: !!r.forwarded });
}
write('render-split.json', renderCases, 0);

const sources = [
	{ fromDisplay: 'Ada Calloway', fromAddress: 'ada@calloway.test', toLine: 'Bo Calloway <bo@calloway.test>', epoch: Date.UTC(2026, 5, 3, 14, 5), subject: 'Re: Summer plans', html: '<p>Original message body.</p>', text: 'First original line.\nSecond original line.\nThird original line.' },
	{ fromDisplay: '', fromAddress: 'ada@calloway.test', toLine: 'bo@calloway.test', ccLine: 'cy@calloway.test, Dee <dee@calloway.test>', epoch: Date.UTC(2026, 11, 31, 23, 30), subject: 'Fwd: RE: re: Budget', text: 'Only text\r\nwith CRLF' },
	{ fromDisplay: 'Bo "Bobby" <Calloway>', fromAddress: '', toLine: '', epoch: Date.UTC(2026, 0, 1, 0, 0), subject: '', html: '', text: 'a & b < c > d "e"' },
	{ fromDisplay: '', fromAddress: '', toLine: 'x@calloway.test', ccLine: '', epoch: Date.UTC(2026, 2, 29, 1, 30), subject: 'fw: not stripped', text: '' },
	{ fromDisplay: 'Ãda Çalloway', fromAddress: 'ada@calloway.test', toLine: 'bo@calloway.test', epoch: Date.UTC(2026, 6, 4, 12, 1), subject: '  Re:   Spaced  ', text: undefined, html: undefined },
	{ fromDisplay: 'Ada', fromAddress: 'ada@calloway.test', toLine: 'bo@calloway.test', epoch: Date.UTC(2026, 8, 15, 9, 0), subject: 'RE:Tight', html: '<div>Rich <b>html</b></div>', text: undefined }
];
const builds = [];
for (const locale of ['en', 'de', 'fr', 'pt']) {
	setLocale(locale);
	for (const zone of ['UTC', 'Europe/Berlin']) {
		for (const dateFormat of ['dmy', 'mdy', 'iso']) {
			for (const timeFormat of ['24', '12']) {
				setMailLocale(dateFormat, timeFormat, zone);
				for (const [index, source] of sources.entries()) {
					builds.push({
						locale,
						zone,
						dateFormat,
						timeFormat,
						source: index,
						replyAttribution: quote.replyAttribution(source),
						replyQuoteHtml: quote.replyQuoteHtml(source),
						replyQuoteText: quote.replyQuoteText(source),
						forwardQuoteHtml: quote.forwardQuoteHtml(source),
						forwardQuoteText: quote.forwardQuoteText(source)
					});
				}
			}
		}
	}
}
setLocale('en');
setMailLocale('dmy', '24', 'UTC');

const snippetInputs = [
	'Plain body.',
	'  padded  \n',
	'Thanks!\n\nOn Wed, 3 Jun 2026 at 14:05, Ada <ada@calloway.test> wrote:\n> x',
	'Have a look\n\n---------- Forwarded message ---------\nFrom: Ada\nDate: Wed\nSubject: x\nTo: bo\n\nBody',
	'---------- Forwarded message ---------\nFrom: Ada\nDate: Wed\nSubject: x\nTo: bo\nCc: cy\n\nForwarded body\nline two',
	'---------- Forwarded message ---------\nFrom: Ada\nSubject: x\n\n',
	'---------- Forwarded message ---------\nFrom: Ada\n\nFrom: not a header now\nBody',
	'---------- Forwarded message ---------\nfrom: a\nSENT: b\nreply-to: c\nBcc: d\nX-Other: e\nBody',
	'   ---------- Forwarded message ---------   \r\nFrom: Ada\r\n\r\nCRLF body',
	'',
	'\n\n'
];
const snippets = snippetInputs.map((input) => ({ input, output: quote.snippetSource(input) }));

write('quote-build.json', { sources, builds, snippets }, 0);

const entries = (spec) =>
	[...spec].map((c, i) => ({
		id: c === '_' ? undefined : c === '0' ? '' : `m${i}`,
		unread: c === 'u' || c === 'U',
		me: c === 'M' || c === 'U'
	}));
const specs = ['', 'r', 'u', 'rr', 'rrr', 'rrrr', 'rrrrr', 'uuuuu', 'urrru', 'rrrrrr', 'uuuuuuu', 'UUrrrMu', 'ruuuuuur', '_rrrr_', 'r0rr0r', 'rrrrrrrrrrrr', 'uMuMuMuMuMuM', 'r'.repeat(30), 'u'.repeat(30)];
const folds = [];
for (const spec of specs) {
	const list = entries(spec);
	const ids = list.map((e) => e.id).filter(Boolean);
	const opens = [[], ids.slice(-1), ids.slice(0, 1), ids.filter((_, i) => i % 3 === 1), ids, ['missing']];
	const focuses = [undefined, null, 'missing', ids[1], ids.at(-1), ''];
	for (const focus of focuses) {
		const focusId = focusIdOf(list, focus);
		folds.push({ kind: 'focus', spec, preferred: focus ?? null, output: focusId ?? null });
		folds.push({ kind: 'initial', spec, focus: focusId ?? null, output: initialOpenIds(list, focusId) });
	}
	folds.push({ kind: 'initial', spec, focus: null, output: initialOpenIds(list, undefined) });
	for (const open of opens) {
		for (const revealed of [false, true]) {
			const rows = foldRows(list, new Set(open), revealed);
			folds.push({ kind: 'rows', spec, open, revealed, output: rows.map((r) => (r.kind === 'entry' ? [r.index] : [r.start, r.count])) });
		}
	}
}
write('thread-fold.json', folds, 0);

console.log(
	`wrote ${split.html.length} html and ${split.text.length} text splits, ${renderCases.length} renders, ${builds.length} builds, ${snippets.length} snippets, ${folds.length} folds`
);
