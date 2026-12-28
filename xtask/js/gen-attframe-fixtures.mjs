import { writeFileSync } from 'node:fs';
import { core } from './web-client.mjs';

const { build } = await import(core + 'mail/attframe.ts');

const dir = new URL('../../fixtures/attframe/', import.meta.url);
const cases = [
	{
		name: 'minimal',
		header: { filename: 'report.pdf', contentType: 'application/pdf', disposition: 'attachment' },
		payload: new Uint8Array([1, 2, 3, 4, 5])
	},
	{
		name: 'inline-cid',
		header: {
			filename: 'logo.png',
			contentType: 'image/png',
			disposition: 'inline',
			contentId: 'logo@thelemail'
		},
		payload: new Uint8Array(1024).fill(7)
	},
	{
		name: 'unicode-name',
		header: {
			filename: 'rapport été 😀.txt',
			contentType: 'text/plain; charset=utf-8',
			disposition: 'attachment'
		},
		payload: new TextEncoder().encode('contenu')
	},
	{
		name: 'upload-digest',
		header: {
			filename: 'scan.jpg',
			contentType: 'image/jpeg',
			disposition: 'inline',
			contentId: 'scan-1@thelemail.local',
			plaintextSha256: 'q7xv0Wc2bHkwqQ9FTBj1yJ1M3sDZp0F6cY2k8bqzI4Q='
		},
		payload: new Uint8Array([255, 216, 255, 224, 0, 16])
	},
	{
		name: 'escaped-name',
		header: {
			filename: 'quote "x"\\back\tslash.txt',
			contentType: 'text/plain',
			disposition: 'attachment'
		},
		payload: new Uint8Array(0)
	}
];

const meta = [];
for (const c of cases) {
	const frame = build(c.header, c.payload);
	writeFileSync(new URL(`${c.name}.bin`, dir), Buffer.from(frame));
	meta.push({
		...c,
		payloadLen: c.payload.byteLength,
		payload: undefined,
		payloadB64: Buffer.from(c.payload).toString('base64')
	});
}
writeFileSync(new URL('meta.json', dir), JSON.stringify(meta, null, '\t') + '\n');
console.log(`wrote ${cases.length} frames`);
