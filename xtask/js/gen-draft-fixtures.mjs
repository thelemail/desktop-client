import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { core } from './core-loader.mjs';

const { autosaveAllowed, draftSaveStatus, mayClose } = await import(core + 'mail/draftSave.ts');
const attframe = await import(core + 'mail/attframe.ts');
const sha256B64 = async (bytes) => createHash('sha256').update(bytes).digest('base64');

const dir = new URL('../../fixtures/compose/', import.meta.url);
mkdirSync(dir, { recursive: true });

const loads = ['loading', 'failed', 'ready'];
const bools = [false, true];
const facts = [];
for (const load of loads)
	for (const saving of bools)
		for (const failed of bools)
			for (const dirty of bools)
				for (const persisted of bools) {
					const f = { load, saving, failed, dirty, persisted };
					facts.push({ ...f, status: draftSaveStatus(f), mayClose: mayClose(f) });
				}
const autosave = loads.flatMap((load) => bools.map((sending) => ({ load, sending, allowed: autosaveAllowed(load, sending) })));

writeFileSync(new URL('draft-save.json', dir), JSON.stringify({ facts, autosave }, null, '\t') + '\n');

const hex = (b) => Buffer.from(b).toString('hex');
const sources = [
	{ name: 'report.pdf', type: 'application/pdf', disposition: 'attachment', bytes: new Uint8Array([1, 2, 3, 4, 5]) },
	{ name: 'logo.png', type: 'image/png', disposition: 'inline', contentId: 'logo@thelemail', bytes: new Uint8Array(300).fill(7) },
	{ name: '', type: '', disposition: 'attachment', bytes: new TextEncoder().encode('été 😀') }
];
const frames = [];
const metas = [];
let offset = 0;
for (const s of sources) {
	const mime = s.type || 'application/octet-stream';
	const frame = attframe.build(
		{
			filename: s.name || 'attachment',
			contentType: mime,
			disposition: s.disposition,
			contentId: s.contentId,
			plaintextSha256: await sha256B64(s.bytes)
		},
		s.bytes
	);
	frames.push(frame);
	metas.push({ filename: s.name || 'attachment', mime, size: s.bytes.byteLength, disposition: s.disposition, ...(s.contentId ? { contentId: s.contentId } : {}), offset, length: frame.byteLength });
	offset += frame.byteLength;
}
const plaintext = Buffer.concat(frames.map((f) => Buffer.from(f)));
const restored = metas.map((meta) => {
	const { header, payload } = attframe.parse(plaintext.subarray(meta.offset, meta.offset + meta.length));
	return { filename: header.filename, contentType: header.contentType, disposition: header.disposition, contentId: header.contentId ?? null, payload: hex(payload) };
});
const bundle = {
	sources: sources.map((s) => ({ filename: s.name, contentType: s.type, disposition: s.disposition, contentId: s.contentId ?? null, bytes: hex(s.bytes) })),
	plaintext: hex(plaintext),
	metas,
	restored
};
writeFileSync(new URL('draft-bundle.json', dir), JSON.stringify(bundle, null, '\t') + '\n');
console.log('wrote draft save vectors');
