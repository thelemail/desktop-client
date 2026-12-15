import { spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

if (!process.execArgv.includes('--experimental-transform-types')) {
	const run = spawnSync(process.execPath, ['--experimental-transform-types', '--no-warnings', fileURLToPath(import.meta.url)], { stdio: 'inherit' });
	process.exit(run.status ?? 1);
}

const { register } = await import('node:module');
register(
	'data:text/javascript,' +
		encodeURIComponent(`export async function resolve(specifier, context, next) {
	if (specifier === 'pdfjs-dist') return next('pdfjs-dist/legacy/build/pdf.mjs', context);
	if (specifier === 'pdfjs-dist/build/pdf.worker.mjs') return next('pdfjs-dist/legacy/build/pdf.worker.mjs', context);
	return next(specifier, context);
}`)
);
const { core } = await import('./core-loader.mjs');
const { extractFile, FILE_LIMITS, setPdfAssets } = await import(core + 'search/extract/files/index.ts');
const { readdirSync, readFileSync } = await import('node:fs');
const { createRequire } = await import('node:module');
const pdfRoot = createRequire(import.meta.url.replace(/xtask\/js\/.*/, 'web-client/packages/core/package.json')).resolve('pdfjs-dist/package.json').replace(/package\.json$/, '');
const assets = new Map();
for (const dir of ['cmaps', 'standard_fonts']) for (const name of readdirSync(pdfRoot + dir)) assets.set(`${dir}/${name}`, new Uint8Array(readFileSync(`${pdfRoot}${dir}/${name}`)));
setPdfAssets(assets);
const { docxFiles, odfFiles, pdf, cjkPdf, pptxFiles, xlsxFiles, zip } = await import(core + 'search/extract/files/fixtures.ts');

const enc = (s) => new TextEncoder().encode(s);
const scan = (name) => new Uint8Array(readFileSync(new URL('search/extract/files/ocr-fixtures/' + name, core)));
const bmpHeader = (w, h) => {
	const b = new Uint8Array(26);
	b.set(enc('BM'));
	new DataView(b.buffer).setInt32(18, w, true);
	new DataView(b.buffer).setInt32(22, h, true);
	return b;
};
const pngHeader = (w, h) => {
	const b = new Uint8Array(24);
	b.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]);
	b.set(enc('IHDR'), 12);
	new DataView(b.buffer).setUint32(16, w);
	new DataView(b.buffer).setUint32(20, h);
	return b;
};
const OLE = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

const docx = (mutate) => {
	const files = docxFiles([]);
	mutate(files);
	return zip(files);
};

const cases = [
	['csv', enc('name,amount\nCalloway invoice,=SUM(A1:A9)\n'), 'ledger.csv', 'text/csv'],
	['json', enc('{"ref":"QX-4471"}'), 'data.json', 'application/json'],
	['utf16 bom', new Uint8Array([0xff, 0xfe, ...Array.from('Grüße', (c) => [c.charCodeAt(0), 0]).flat()]), 'a.txt', 'text/plain'],
	['utf8 bom', new Uint8Array([0xef, 0xbb, 0xbf, ...enc('Tide tables')]), 'a.txt', 'text/plain'],
	['declared koi8', new Uint8Array([0xf0, 0xd2, 0xc9, 0xd7, 0xc5, 0xd4]), 'b.txt', 'text/plain; charset=koi8-r'],
	['latin fallback', new Uint8Array([0x63, 0x61, 0x66, 0xe9]), 'c.txt', 'text/plain'],
	['unknown declared charset', enc('plain words'), 'd.txt', 'text/plain; charset=x-nonsense'],
	['xml declaration charset', new Uint8Array([...enc('<?xml version="1.0" encoding="windows-1251"?><a>'), 0xcf, 0xf0, 0xe8, ...enc('</a>')]), 'e.xml', 'application/octet-stream'],
	['binary txt', new Uint8Array([0, 1, 2, 3, 0, 0]), 'x.txt', 'text/plain'],
	['gif', enc('GIF89a'), 'photo.gif', 'image/gif'],
	['ole doc', new Uint8Array(OLE), 'old.doc', 'application/msword'],
	['ole named xlsx', new Uint8Array(OLE), 'secret.xlsx', 'application/octet-stream'],
	['html attachment', enc('<p>Board minutes</p><script>fetch("https://x.test")</script><img src="https://tracker.test/p.gif">'), 'm.html', 'text/html'],
	['html by extension', enc('<h1>Agenda</h1><p>Harbour <b>survey</b></p><p>Second</p>'), 'agenda.htm', 'application/octet-stream'],
	['text limit', enc('alpha beta gamma\n'.repeat(100)), 'big.txt', 'text/plain', { maxText: 64, maxPart: 32 }],
	['many lines', enc(Array.from({ length: 30 }, (_, i) => `line ${i} of the log`).join('\n')), 'run.log', 'text/plain', { maxPart: 120 }],
	['long line', enc('x'.repeat(300 * 1024)), 'wide.txt', 'text/plain'],
	['whitespace runs', enc('  spaced\t\tout  \n\n\n  words  \r\nend'), 'w.txt', 'text/plain'],
	['replacement char', enc('broken � glyph'), 'r.txt', 'text/plain'],
	['input limit', enc('tiny'), 'limit.txt', 'text/plain', { maxInput: 2 }],
	['docx full', await zip(docxFiles(['Quarterly ledger for Calloway', 'Second paragraph'], { header: 'Confidential header', footnote: 'Footnote text', comment: 'Reviewer comment', external: true })), 'report.docx', 'application/octet-stream'],
	['docx field codes', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:instrText>HYPERLINK "https://x.test"</w:instrText></w:r><w:r><w:t>kept</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del></w:p></w:body></w:document>')), 'f.docx', 'application/octet-stream'],
	['docx tabs and breaks', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>left</w:t><w:tab/><w:t>right</w:t><w:br/><w:t>below</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">  next  </w:t></w:r></w:p></w:body></w:document>')), 't.docx', 'application/octet-stream'],
	['docx entities', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Fish &amp; chips &lt;3 &#x263A; &#233;</w:t></w:r></w:p></w:body></w:document>')), 'ent.docx', 'application/octet-stream'],
	['docx cdata', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t><![CDATA[raw <text>]]></w:t></w:r></w:p></w:body></w:document>')), 'cd.docx', 'application/octet-stream'],
	['docx doctype', await docx((f) => (f['word/document.xml'] = '<?xml version="1.0"?><!DOCTYPE d [<!ENTITY x SYSTEM "https://x.test/e">]><w:document xmlns:w="w"><w:body><w:p><w:r><w:t>&x;</w:t></w:r></w:p></w:body></w:document>')), 'e.docx', 'application/octet-stream'],
	['docx unknown entity', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>&nbsp;</w:t></w:r></w:p></w:body></w:document>')), 'ue.docx', 'application/octet-stream'],
	['docx unclosed', await docx((f) => (f['word/document.xml'] = '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>open')), 'u.docx', 'application/octet-stream'],
	['docx depth', await docx((f) => (f['word/document.xml'] = `<w:document xmlns:w="w">${'<w:b>'.repeat(200)}${'</w:b>'.repeat(200)}</w:document>`)), 'deep.docx', 'application/octet-stream'],
	['docx node limit', await docx((f) => (f['word/document.xml'] = `<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>${'n'.repeat(200)}</w:t></w:r></w:p></w:body></w:document>`)), 'node.docx', 'application/octet-stream', { maxNode: 100 }],
	['docx missing document', await zip({ '_rels/.rels': '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/other.xml"/></Relationships>', 'word/document.xml': '<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>fallback</w:t></w:r></w:p></w:body></w:document>' }), 'fb.docx', 'application/octet-stream'],
	['docx utf16', await docx((f) => (f['word/document.xml'] = new Uint8Array([0xff, 0xfe, ...Array.from('<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>wide</w:t></w:r></w:p></w:body></w:document>', (c) => [c.charCodeAt(0), 0]).flat()]))), 'w16.docx', 'application/octet-stream'],
	['docx chunked', await zip(docxFiles(Array.from({ length: 12 }, (_, i) => `Paragraph number ${i} about the harbour`))), 'chunks.docx', 'application/octet-stream', { maxPart: 100 }],
	['xlsx', await zip(xlsxFiles([{ name: 'Budget', xml: '<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><v>1250</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Inline note</t></is></c><c r="B2"><f>SUM(B1:B1)</f><v>1250</v></c><c r="C2"><f>NOW()</f></c></row>' }], ['Harbour lease'])), 'budget.xlsx', 'application/octet-stream'],
	['xlsx two sheets no refs', await zip(xlsxFiles([{ name: 'One', xml: '<row><c t="s"><v>0</v></c><c t="b"><v>1</v></c><c t="str"><v>formula text</v></c></row><row><c><v>3.5</v></c></row>' }, { name: 'Two', xml: '<row r="4"><c r="C4" t="e"><v>#DIV/0!</v></c><c r="D4" t="d"><v>2026-09-01</v></c></row>' }], ['first'])), 'two.xlsx', 'application/octet-stream'],
	['xlsx cells', await zip(xlsxFiles([{ name: 'S', xml: Array.from({ length: 20 }, (_, i) => `<row r="${i + 1}"><c r="A${i + 1}"><v>${i}</v></c></row>`).join('') }], [])), 'cells.xlsx', 'application/octet-stream', { maxCells: 10 }],
	['pptx', await zip(pptxFiles([{ text: 'Roadmap' }, { text: 'Pricing', notes: 'Mention the discount' }])), 'deck.pptx', 'application/octet-stream'],
	['odt', await zip(odfFiles('text', '<text:h>Title</text:h><text:p>Body<text:s text:c="2"/>text</text:p><text:tracked-changes><text:p>removed</text:p></text:tracked-changes><text:p>a<text:tab/>b<text:line-break/>c</text:p>')), 'a.odt', 'application/octet-stream'],
	['ods', await zip(odfFiles('spreadsheet', '<table:table table:name="Q1"><table:table-row><table:table-cell><text:p>North</text:p></table:table-cell><table:table-cell table:number-columns-repeated="2"><text:p>7</text:p></table:table-cell></table:table-row><table:table-row table:number-rows-repeated="3"><table:table-cell table:number-columns-repeated="5"/></table:table-row><table:table-row><table:covered-table-cell/><table:table-cell><text:p>South</text:p></table:table-cell></table:table-row></table:table>')), 'b.ods', 'application/octet-stream'],
	['odp', await zip(odfFiles('presentation', '<draw:page><draw:frame><text:p>Intro</text:p></draw:frame><presentation:notes><text:p>Say hello</text:p></presentation:notes></draw:page><draw:page><draw:frame><text:p>Close</text:p></draw:frame></draw:page>')), 'c.odp', 'application/octet-stream'],
	['odf encrypted', await zip(odfFiles('text', '', '<manifest:file-entry><manifest:encryption-data/></manifest:file-entry>')), 'locked.odt', 'application/octet-stream'],
	['odf unknown mimetype', await zip({ mimetype: 'application/x-other', 'content.xml': '<x/>' }), 'o.odt', 'application/octet-stream'],
	['zip ratio', await docx((f) => (f['word/document.xml'] = `<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>${'A'.repeat(4 * 1024 * 1024)}</w:t></w:r></w:p></w:body></w:document>`)), 'bomb.docx', 'application/octet-stream'],
	['zip expanded', await zip(docxFiles(['some text'])), 'small.docx', 'application/octet-stream', { maxExpanded: 100 }],
	['zip entries', await zip({ ...docxFiles(['x']), ...Object.fromEntries(Array.from({ length: 30 }, (_, i) => [`word/media/${i}.bin`, new Uint8Array([i])])) }), 'many.docx', 'application/octet-stream', { maxEntries: 20 }],
	['zip traversal', await zip({ ...docxFiles(['x']), '../../evil.xml': '<x/>' }), 'trav.docx', 'application/octet-stream'],
	['zip duplicate case', await zip({ ...docxFiles(['x']), 'WORD/DOCUMENT.XML': '<x/>' }), 'dup.docx', 'application/octet-stream'],
	['zip encrypted', await zip(docxFiles(['secret']), { password: 'calloway', encryptionStrength: 3 }), 'enc.docx', 'application/octet-stream'],
	['zip unknown', await zip({ 'a.txt': 'hello' }), 'bundle.zip', 'application/zip'],
	['zip stored', await zip(docxFiles(['stored entry text']), { level: 0 }), 'stored.docx', 'application/octet-stream'],
	['pdf pages', pdf(['Invoice QX-4471', 'Payment terms']), 'invoice.pdf', 'application/pdf'],
	['pdf page limit', pdf(['one', 'two', 'three']), 'long.pdf', 'application/pdf', { maxPages: 2 }],
	['pdf broken', enc('%PDF-1.4\ngarbage'), 'broken.pdf', 'application/pdf'],
	['pdf empty page', pdf(['', 'second']), 'blank.pdf', 'application/pdf'],
	['pdf after junk', new Uint8Array([...enc('junk\n'), ...pdf(['shifted header'])]), 'junk.pdf', 'application/octet-stream'],
	['png image', scan('eng.png'), 'scan.png', 'image/png'],
	['jpeg by name', scan('por.jpg'), 'photo.JPG', 'application/octet-stream'],
	['webp image', scan('rus.webp'), 'note.webp', 'image/webp'],
	['gif image', scan('deu.gif'), 'n.gif', 'image/gif'],
	['bmp header', bmpHeader(3, -2), 'tiny.bmp', 'image/bmp'],
	['png over the pixel cap', pngHeader(100_000, 7), 'wide.png', 'image/png'],
	['heic not read', enc('....ftypheic'), 'a.heic', 'image/heic'],
	['scanned pdf', scan('scan.pdf'), 'scan.pdf', 'application/pdf']
];

let cjk = null;
try {
	cjk = cjkPdf(['港口']);
} catch {}
if (cjk) cases.push(['pdf cjk', cjk, 'cjk.pdf', 'application/pdf']);

const out = [];
for (const [name, bytes, filename, mime, limits = {}] of cases) {
	const encoded = Buffer.from(bytes).toString('base64');
	const result = await extractFile({ bytes: bytes.slice(), filename, mime }, () => undefined, { ...FILE_LIMITS, ...limits });
	out.push({ name, filename, mime, limits, bytes: encoded, expected: result });
}

const dir = fileURLToPath(new URL('../../fixtures/search/', import.meta.url));
mkdirSync(dir, { recursive: true });
writeFileSync(dir + 'files.json', JSON.stringify({ limits: FILE_LIMITS, cases: out }, null, '\t') + '\n');
console.log(`wrote ${out.length} file cases`);
for (const c of out) console.log(c.name.padEnd(28), c.expected.state, JSON.stringify(c.expected.parts).slice(0, 110));
