import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { deflateSync } from 'node:zlib';

const out = new URL('../../fixtures/render/corpus/', import.meta.url);
const canary = process.env.CANARY ?? 'http://127.0.0.1:8765';

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const crcTable = Array.from({ length: 256 }, (_, n) => {
	let c = n;
	for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
	return c >>> 0;
});
const crc = (buf) => {
	let c = 0xffffffff;
	for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
	return (c ^ 0xffffffff) >>> 0;
};
const chunk = (type, data) => {
	const len = Buffer.alloc(4);
	len.writeUInt32BE(data.length);
	const body = Buffer.concat([Buffer.from(type), data]);
	const sum = Buffer.alloc(4);
	sum.writeUInt32BE(crc(body));
	return Buffer.concat([len, body, sum]);
};
const png = (w, h, paint) => {
	const raw = Buffer.alloc((w * 3 + 1) * h);
	for (let y = 0; y < h; y++) {
		raw[y * (w * 3 + 1)] = 0;
		for (let x = 0; x < w; x++) {
			const [r, g, b] = paint(x, y);
			const at = y * (w * 3 + 1) + 1 + x * 3;
			raw[at] = r;
			raw[at + 1] = g;
			raw[at + 2] = b;
		}
	}
	const ihdr = Buffer.alloc(13);
	ihdr.writeUInt32BE(w, 0);
	ihdr.writeUInt32BE(h, 4);
	ihdr.set([8, 2, 0, 0, 0], 8);
	return Buffer.concat([
		Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
		chunk('IHDR', ihdr),
		chunk('IDAT', deflateSync(raw)),
		chunk('IEND', Buffer.alloc(0))
	]);
};
const gradient = (w, h, hue) =>
	png(w, h, (x, y) => {
		const band = Math.floor((y / h) * 8);
		return [30 + band * 24, hue + band * 12, 160 - band * 10];
	});

const b64 = (buf) => buf.toString('base64').replace(/.{76}/g, '$&\r\n');
const qp = (s) => Buffer.from(s, 'utf8').toString('base64').replace(/.{76}/g, '$&\r\n');

let serial = 0;
const header = (subject, from = 'Ada Calloway <ada@calloway.test>') => {
	serial += 1;
	return [
		`From: ${from}`,
		'To: Mia Lindqvist <mia@thelemail.test>',
		`Subject: =?UTF-8?B?${Buffer.from(subject).toString('base64')}?=`,
		`Date: Tue, 01 Dec 2026 ${String(8 + (serial % 10)).padStart(2, '0')}:${String(serial % 60).padStart(2, '0')}:00 +0000`,
		`Message-ID: <corpus-${serial}@calloway.test>`,
		'MIME-Version: 1.0'
	].join('\r\n');
};

const text = (name, subject, body) =>
	write(name, `${header(subject)}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n${qp(body)}\r\n`);

const html = (name, subject, body, parts = []) => {
	if (!parts.length) {
		return write(name, `${header(subject)}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n${qp(body)}\r\n`);
	}
	const boundary = `rel-${name}`;
	const inline = parts
		.map(
			({ cid, data, type = 'image/png' }) =>
				`--${boundary}\r\nContent-Type: ${type}\r\nContent-ID: <${cid}>\r\nContent-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n${b64(data)}\r\n`
		)
		.join('');
	return write(
		name,
		`${header(subject)}\r\nContent-Type: multipart/related; boundary="${boundary}"\r\n\r\n--${boundary}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n${qp(body)}\r\n${inline}--${boundary}--\r\n`
	);
};

function write(name, eml) {
	writeFileSync(new URL(`${name}.eml`, out), eml);
}

const lorem =
	'The quarterly garden plan is ready. We moved the tomatoes to the south bed, kept the herbs near the kitchen door and left room for the new apple tree.';

text('n01-plain-links', 'Plain text with links', `Hi Mia,\n\n${lorem}\n\nTrack it here: https://shop.calloway.test/order/7?id=7&utm_source=mail&utm_medium=email&fbclid=abc\nOr write to ben@calloway.test.\n\nAda`);
text('n02-plain-long', 'A long plain message', Array.from({ length: 220 }, (_, i) => `${i + 1}. ${lorem}`).join('\n'));
text('n03-plain-quoted', 'Re: Garden plan', `Sounds good, see you Saturday.\n\nOn Mon, 30 Nov 2026 at 09:00, Ben Calloway <ben@calloway.test> wrote:\n> ${lorem}\n> \n> Can you bring the seeds?\n`);
html('n04-gmail-reply', 'Re: Dinner', `<div dir="ltr">Thursday works for me.<div><br></div><div>Ada</div></div><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">On Wed, Ben Calloway &lt;ben@calloway.test&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex">${lorem}</blockquote></div>`);
html('n05-outlook-reply', 'RE: Invoice', `<div class="WordSection1"><p class="MsoNormal">Paid this morning.<o:p></o:p></p><p class="MsoNormal">Thanks, Ada<o:p></o:p></p><div id="divRplyFwdMsg" dir="ltr"><font face="Calibri, sans-serif" style="font-size:11pt" color="#000000"><b>From:</b> Ben Calloway &lt;ben@calloway.test&gt;<br><b>Sent:</b> Monday, 30 November 2026 09:00<br><b>Subject:</b> Invoice</font><div>&nbsp;</div></div><div><p class="MsoNormal">${lorem}</p></div></div>`);
html('n06-apple-reply', 'Re: Photos', `<div>Lovely, thank you!</div><div><br><blockquote type="cite"><div>On 30 Nov 2026, at 09:00, Ben Calloway &lt;ben@calloway.test&gt; wrote:</div><br><div>${lorem}</div></blockquote></div>`);
html('n07-forwarded', 'Fwd: Tickets', `<div>See below.</div><div><br></div><div>---------- Forwarded message ---------<br>From: Box Office &lt;tickets@calloway.test&gt;<br>Subject: Tickets<br></div><div><p>${lorem}</p></div>`);
html('n08-arabic', 'رسالة تجريبية', `<div dir="rtl"><p>مرحبا ميا، هذه رسالة لاختبار النص من اليمين إلى اليسار مع رابط <a href="https://calloway.test/ar">هنا</a>.</p><p>شكرا لك.</p></div>`);
html('n09-hebrew', 'הודעת בדיקה', `<div dir="rtl"><p>שלום מיה, זו הודעה לבדיקת כתיבה מימין לשמאל עם מספרים 2026 ומילים באנגלית Garden.</p></div>`);
html('n10-japanese', '日本語のメッセージ', `<p>ミアさん、こんにちは。庭の計画ができました。トマトは南側の花壇に移し、ハーブは台所のドアの近くに置きました。新しいリンゴの木のための場所も残しています。</p><p>よろしくお願いします。</p>`);
html('n11-chinese-korean', '中文와 한국어', `<p>米娅你好，花园计划已经准备好了。我们把西红柿移到了南边的花坛。</p><p>미아 씨 안녕하세요, 정원 계획이 준비되었습니다. 토마토를 남쪽 화단으로 옮겼습니다.</p>`);
html('n12-emoji', 'Emoji 👩‍👩‍👧‍👦', `<p>Family photo 👩‍👩‍👧‍👦 🏳️‍🌈 🧑🏽‍🚀 👍🏿 ❤️‍🔥 and flags 🇵🇹 🇩🇪</p>`);
html('n13-wide-pre', 'Wide preformatted', `<pre>${Array.from({ length: 12 }, (_, i) => `${String(i).padStart(3, '0')} | ${'column '.repeat(30)}`).join('\n')}</pre>`);
html('n14-long-word', 'Very long word', `<p>${'Supercalifragilistic'.repeat(30)}</p><p>${lorem}</p>`);
html('n15-legacy-tags', 'Legacy markup', `<center><font face="Georgia" size="5" color="#0e6240">Annual letter</font></center><p><font size="2">${lorem}</font></p>`);
html('n16-big-table', 'Big table', `<table border="1" cellpadding="4">${Array.from({ length: 500 }, (_, i) => `<tr><td>${i + 1}</td><td>Row ${i + 1}</td><td>${(i * 3.17).toFixed(2)}</td></tr>`).join('')}</table>`);
html('n17-cid-large', 'Large inline photo', `<p>Here is the photo.</p><p><img src="cid:big" alt="Garden at dusk" width="2400" height="1600"></p>`, [{ cid: 'big', data: gradient(2400, 1600, 20) }]);
html('n18-many-images', 'Sixty images', `<p>Thumbnails:</p><p>${Array.from({ length: 60 }, (_, i) => `<img src="cid:t${i}" alt="Thumb ${i}" width="64" height="64">`).join(' ')}</p>`, Array.from({ length: 60 }, (_, i) => ({ cid: `t${i}`, data: gradient(64, 64, (i * 4) % 90) })));
html('n19-links', 'Every kind of link', `<ul><li><a href="https://calloway.test/a?utm_source=x&amp;keep=1">https link</a></li><li><a href="http://calloway.test/b">http link</a></li><li><a href="mailto:ben@calloway.test?subject=Hello%20Ben&amp;cc=cy@calloway.test">mailto link</a></li><li><a href="tel:+351210000000">tel link</a></li><li><a href="#top">fragment</a></li><li><a href="/relative">relative</a></li><li><a href="ftp://calloway.test/file">ftp</a></li></ul>`);

const hero = gradient(600, 240, 60);
html('d01-newsletter', 'The Calloway Gazette', `<style>@media (max-width:600px){.col{display:block!important;width:100%!important}}</style><table width="100%" bgcolor="#f2efe9" cellpadding="0" cellspacing="0"><tr><td align="center"><table width="600" bgcolor="#ffffff" cellpadding="0" cellspacing="0"><tr><td><img src="cid:hero" width="600" height="240" alt="Gazette" style="display:block"></td></tr><tr><td style="padding:24px;font-family:Georgia,serif"><h1 style="color:#0e6240">Spring issue</h1><p>${lorem}</p><table width="100%"><tr><td class="col" width="50%" valign="top" style="padding-right:12px"><h3>Garden</h3><p>${lorem}</p></td><td class="col" width="50%" valign="top"><h3>Kitchen</h3><p>${lorem}</p></td></tr></table><p style="text-align:center"><a href="https://calloway.test/read?utm_campaign=spring" style="background:#0e6240;color:#ffffff;padding:12px 20px;text-decoration:none;border-radius:4px">Read online</a></p></td></tr><tr><td bgcolor="#21201f" style="color:#d4d3d1;padding:16px;font-size:12px">You get this because you subscribed. <a href="https://calloway.test/unsub" style="color:#ffffff">Unsubscribe</a></td></tr></table></td></tr></table>`, [{ cid: 'hero', data: hero }]);
html('d02-centered', 'Your order shipped', `<div style="background-color:#eef3f0;padding:32px 0"><table align="center" width="560" style="background:#ffffff;border-radius:8px" cellpadding="24"><tr><td><h2>Order 4471 is on its way</h2><p>${lorem}</p><table width="100%" style="border-top:1px solid #ddd"><tr><td>Seeds</td><td align="right">€12.00</td></tr><tr><td>Shipping</td><td align="right">€3.50</td></tr></table></td></tr></table></div>`);
html('d03-receipt', 'Receipt', `<table width="480" bgcolor="#fffbe6" cellpadding="16" style="font-family:Menlo,monospace"><tr><td>CALLOWAY CAFÉ<br>2 × Espresso €3.00<br>1 × Pastel de nata €1.50<br><b>Total €4.50</b></td></tr></table>`);
html('d04-wide', 'Wide announcement', `<table width="1200" bgcolor="#e8f0ff" cellpadding="20"><tr><td width="400"><h2>One</h2><p>${lorem}</p></td><td width="400"><h2>Two</h2><p>${lorem}</p></td><td width="400"><h2>Three</h2><p>${lorem}</p></td></tr></table>`);
html('d05-dark-designed', 'Night mode promo', `<table width="100%" bgcolor="#0b1020" cellpadding="32"><tr><td style="color:#e6e9ff;font-family:Helvetica"><h1>Night owls</h1><p>${lorem}</p><a href="https://calloway.test/night" style="color:#9fb4ff">See more</a></td></tr></table>`);

const c = canary;
html('h01-script', 'Hostile: script', `<p>script</p><script>fetch('${c}/h01-script')</script><img src="x" onerror="fetch('${c}/h01-onerror')"><body onload="fetch('${c}/h01-onload')"><svg onload="fetch('${c}/h01-svg')"></svg>`);
html('h02-meta', 'Hostile: meta refresh', `<meta http-equiv="refresh" content="0;url=${c}/h02-refresh"><p>meta refresh</p>`);
html('h03-css', 'Hostile: css', `<style>@import url(${c}/h03-import.css);@font-face{font-family:x;src:url(${c}/h03-font.woff)}body{background:url(${c}/h03-bg.png)}</style><p style="background-image:url('${c}/h03-inline.png');font-family:x">css</p>`);
html('h04-form', 'Hostile: form', `<form action="${c}/h04-form" method="post"><input name="q" value="x"><button formaction="${c}/h04-formaction">Go</button></form>`);
html('h05-svg', 'Hostile: svg', `<svg width="100" height="100"><image href="${c}/h05-image.png" width="100" height="100"/><script>fetch('${c}/h05-script')</script></svg><img src="data:image/svg+xml;base64,${Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="${c}/h05-nested.png" width="10" height="10"/></svg>`).toString('base64')}">`);
html('h06-links', 'Hostile: links', `<a href="javascript:fetch('${c}/h06-js')">js</a> <a href="vbscript:msgbox(1)">vb</a> <a href="data:text/html,<script>fetch('${c}/h06-data')</script>">data</a> <a href="JaVaScRiPt:fetch('${c}/h06-mixed')">mixed</a>`);
html('h07-images', 'Hostile: remote images', `<img src="${c}/h07-img.png"><img srcset="${c}/h07-srcset.png 2x"><picture><source srcset="${c}/h07-picture.png"><img src="${c}/h07-picture-img.png"></picture><video poster="${c}/h07-poster.png" src="${c}/h07-video.mp4"></video><input type="image" src="${c}/h07-input.png">`);
html('h08-link-tags', 'Hostile: link tags', `<link rel="stylesheet" href="${c}/h08-style.css"><link rel="prefetch" href="${c}/h08-prefetch"><link rel="preload" as="image" href="${c}/h08-preload.png"><p>links</p>`);
html('h09-frames', 'Hostile: frames', `<iframe src="${c}/h09-iframe"></iframe><object data="${c}/h09-object"></object><embed src="${c}/h09-embed"><audio src="${c}/h09-audio.mp3" autoplay></audio>`);
html('h10-file', 'Hostile: file', `<img src="file:///etc/hosts"><a href="file:///etc/passwd">file</a><link rel="stylesheet" href="file:///etc/hosts">`);
html('h11-base', 'Hostile: base and ping', `<base href="${c}/h11-base/"><img src="relative.png"><a href="https://calloway.test/" ping="${c}/h11-ping">ping</a>`);
html('h12-background', 'Hostile: backgrounds', `<table background="${c}/h12-table.png"><tr><td background="${c}/h12-td.png" style="background:url(${c}/h12-style.png)">bg</td></tr></table><div style="list-style-image:url(${c}/h12-list.png);cursor:url(${c}/h12-cursor.cur),auto;border-image:url(${c}/h12-border.png) 30">more</div>`);
html('h13-designed', 'Hostile: designed', `<table width="100%" bgcolor="#f4efe6" cellpadding="24"><tr><td><h2>Designed and hostile</h2><p onmouseover="fetch('${c}/h13-hover')">${lorem}</p><img src="${c}/h13-img.png"><img srcset="${c}/h13-srcset.png 2x"><video poster="${c}/h13-poster.png"></video><input type="image" src="${c}/h13-input.png"><div style="background:url(${c}/h13-bg.png)">bg</div><style>@import url(${c}/h13-import.css);</style><link rel="stylesheet" href="${c}/h13-link.css"><iframe src="${c}/h13-frame"></iframe><form action="${c}/h13-form"><button>Go</button></form><script>fetch('${c}/h13-script')</script><a href="javascript:fetch('${c}/h13-js')">js</a> <a href="https://calloway.test/landing?utm_source=x&amp;q=1">landing</a> <a href="mailto:ben@calloway.test?subject=From%20designed">mail Ben</a></td></tr></table>`);
