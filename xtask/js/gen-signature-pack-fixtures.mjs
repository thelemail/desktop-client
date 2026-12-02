import { writeFileSync } from 'node:fs';
import { createRequire, register } from 'node:module';
import { core } from './core-loader.mjs';

const stub = `export async function resolve(specifier, context, next) {
	if (specifier === '$core/stores/signatures.svelte') {
		return { url: 'data:text/javascript,' + encodeURIComponent('export const signatures = globalThis.__signatures;'), shortCircuit: true };
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(stub));

const require = createRequire(new URL('../../web-client/packages/core/package.json', import.meta.url));
const { JSDOM } = require('jsdom');
const dom = new JSDOM('<!doctype html><html><head></head><body></body></html>');
globalThis.window = dom.window;
globalThis.document = dom.window.document;
globalThis.DOMParser = dom.window.DOMParser;

const images = {
	'obj-logo': { contentType: 'image/png', bytes: [137, 80, 78, 71, 1, 2, 3] },
	'obj-mark': { contentType: '', bytes: [71, 73, 70, 56] }
};
globalThis.__signatures = {
	async fetchImage(key) {
		const img = images[key];
		if (!img) throw new Error('missing');
		return { blob: new Blob([new Uint8Array(img.bytes)]), contentType: img.contentType };
	}
};
const STAMP_MS = 1796115907000;
Date.now = () => STAMP_MS;

const { unwrapSignatureSentinel } = await import(core + 'mail/signatureRegion.ts');
const { packBodyForSend } = await import(core + 'mail/signaturePack.ts');

const sig = (inner) => `<div data-thelemail-signature="1">${inner}</div>`;
const img = (key, extra = '') => `<img data-thelemail-sig-image="${key}"${extra}>`;

const inputs = [
	'',
	'<p>No signature here</p>',
	`<p>Hi</p><p></p>${sig('<p>Ada</p><p><b>Calloway</b></p>')}`,
	`<p>Hi</p>${sig(`<p>Ada ${img('obj-logo', ' alt="Logo" width="40"')}</p>`)}`,
	`<p>${img('obj-logo')} and again ${img('obj-logo', ' src="blob:old"')}</p>${sig(img('obj-mark'))}`,
	`<p>${img('obj-gone')}${img('')}${img('obj-logo')}</p>`,
	`${sig(`<div>${sig('<p>nested</p>')}</div>`)}<p>after &amp; "quoted" &lt;tag&gt;</p>`,
	'<p>Plain <img src="cid:keep@x"> image</p><br>',
	'<table><tr><td>cell</td></tr></table>text<p>',
	`<blockquote><p>quoted ${img('obj-mark', ' style="width:10px"')}</p></blockquote>`
];

const cases = [];
for (const input of inputs) {
	const unwrapped = unwrapSignatureSentinel(input);
	const packed = await packBodyForSend(input);
	cases.push({
		input,
		unwrapped,
		bodyHtml: packed.bodyHtml ?? null,
		related: packed.relatedParts.map((p) => ({
			contentId: p.contentId,
			contentType: p.contentType,
			bytes: Array.from(p.bytes)
		}))
	});
}

writeFileSync(
	new URL('../../fixtures/render/signature-pack.json', import.meta.url),
	JSON.stringify({ stampMs: STAMP_MS, images, cases }, null, '\t') + '\n'
);
console.log(`wrote ${cases.length} signature pack cases`);
