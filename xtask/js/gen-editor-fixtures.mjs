import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { core, setLocale, setMailLocale } from './core-loader.mjs';

const require = createRequire(new URL('../../web-client/packages/core/package.json', import.meta.url));
const { JSDOM } = require('jsdom');
const dom = new JSDOM('<!doctype html><html><head></head><body></body></html>', { pretendToBeVisual: true });
for (const name of ['window', 'document', 'navigator', 'Node', 'Element', 'HTMLElement', 'DOMParser', 'MutationObserver', 'getComputedStyle', 'requestAnimationFrame', 'cancelAnimationFrame', 'KeyboardEvent', 'Event', 'ClipboardEvent', 'InputEvent']) {
	globalThis[name] ??= dom.window[name];
}
globalThis.window = dom.window;
globalThis.document = dom.window.document;
Object.defineProperty(globalThis, 'navigator', { value: dom.window.navigator, configurable: true });

const esm = (name) => import(pathToFileURL(require.resolve(name).replace(/\.cjs$/, '.js')).href);
const { Editor, Node, mergeAttributes } = await esm('@tiptap/core');
const { default: StarterKit } = await esm('@tiptap/starter-kit');
const { default: Underline } = await esm('@tiptap/extension-underline');
const { default: Link } = await esm('@tiptap/extension-link');
const { default: Placeholder } = await esm('@tiptap/extension-placeholder');
const { SignatureBlock } = await import(core + 'mail/editor/signatureBlock.ts');
const { SIGNATURE_IMAGE_ATTR } = await import(core + 'mail/editor/signatureAttrs.ts');
const region = await import(core + 'mail/signatureRegion.ts');
const quote = await import(core + 'mail/quote.ts');

const SignatureImage = Node.create({
	name: 'signatureImage',
	inline: true,
	group: 'inline',
	atom: true,
	draggable: false,
	addAttributes() {
		return {
			objectKey: {
				default: null,
				parseHTML: (el) => el.getAttribute(SIGNATURE_IMAGE_ATTR),
				renderHTML: (attrs) => (attrs.objectKey ? { [SIGNATURE_IMAGE_ATTR]: attrs.objectKey } : {})
			},
			alt: {
				default: '',
				parseHTML: (el) => el.getAttribute('alt') ?? '',
				renderHTML: (attrs) => ({ alt: attrs.alt ?? '' })
			},
			width: {
				default: null,
				parseHTML: (el) => el.getAttribute('width'),
				renderHTML: (attrs) => (attrs.width ? { width: attrs.width } : {})
			}
		};
	},
	parseHTML() {
		return [{ tag: `img[${SIGNATURE_IMAGE_ATTR}]` }];
	},
	renderHTML({ HTMLAttributes }) {
		return ['img', mergeAttributes(HTMLAttributes, { src: '', class: 'sig-img' })];
	}
});

const warn = console.warn;
console.warn = (...args) => {
	if (String(args[0]).includes('Duplicate extension names')) return;
	warn(...args);
};

const make = (html) => {
	const editor = new Editor({
		element: document.createElement('div'),
		extensions: [
			StarterKit.configure({
				heading: false,
				codeBlock: false,
				horizontalRule: false,
				strike: false,
				blockquote: { HTMLAttributes: { class: 'eb-quote' } }
			}),
			Underline,
			Link.configure({
				openOnClick: false,
				autolink: true,
				HTMLAttributes: { rel: 'noopener noreferrer nofollow', target: '_blank' }
			}),
			Placeholder.configure({ placeholder: 'Write your message…' }),
			SignatureBlock,
			SignatureImage
		],
		content: ''
	});
	editor.commands.setContent(html, { emitUpdate: true });
	return editor;
};

const leaves = (editor) => {
	const out = [];
	editor.state.doc.descendants((node, pos) => {
		if (node.isTextblock) {
			out.push({ pos: pos + 1, text: node.textBetween(0, node.content.size, undefined, (leaf) => (leaf.type.name === 'hardBreak' ? '\n' : '￼')) });
			return false;
		}
		return true;
	});
	return out;
};

const toPos = (editor, [leaf, offset]) => {
	const all = leaves(editor);
	const target = all[leaf];
	return target.pos + (offset < 0 ? target.text.length : offset);
};

const fromPos = (editor, pos) => {
	const all = leaves(editor);
	for (let i = all.length - 1; i >= 0; i--) {
		if (pos >= all[i].pos) return [i, Math.min(pos - all[i].pos, all[i].text.length)];
	}
	return [0, 0];
};

const find = (editor, needle, end = true) => {
	const all = leaves(editor);
	for (const [i, leaf] of all.entries()) {
		const at = leaf.text.indexOf(needle);
		if (at >= 0) return [i, end ? at + needle.length : at];
	}
	throw new Error(`needle not found: ${needle}`);
};

const caret = (needle, end = true) => ({ op: 'caret', needle, end });
const select = (from, to) => ({ op: 'select', from, to });
const key = (name) => ({ op: 'key', name });
const type = (text) => ({ op: 'type', text });
const cmd = (name, arg) => (arg === undefined ? { op: name } : { op: name, arg });

const resolveOp = (editor, op) => {
	if (op.op === 'caret') {
		const at = op.needle === null ? [leaves(editor).length - 1, -1] : find(editor, op.needle, op.end);
		return { op: 'select', anchor: at, head: at };
	}
	if (op.op === 'select') {
		const from = Array.isArray(op.from) ? op.from : find(editor, op.from, false);
		const to = Array.isArray(op.to) ? op.to : find(editor, op.to, true);
		return { op: 'select', anchor: from, head: to };
	}
	return op;
};

const normalizeLeafPos = (editor, at) => {
	const all = leaves(editor);
	const [leaf, offset] = at;
	return [leaf, offset < 0 ? all[leaf].text.length : offset];
};

const run = (editor, op) => {
	switch (op.op) {
		case 'select':
			editor.commands.setTextSelection({ from: toPos(editor, op.anchor), to: toPos(editor, op.head) });
			return;
		case 'key': {
			const parts = op.name.split(/-(?!$)/);
			const event = new KeyboardEvent('keydown', {
				key: parts[parts.length - 1],
				ctrlKey: parts.includes('Mod'),
				shiftKey: parts.includes('Shift'),
				bubbles: true,
				cancelable: true
			});
			editor.view.someProp('handleKeyDown', (f) => f(editor.view, event));
			return;
		}
		case 'type':
			for (const ch of op.text) {
				const { from, to } = editor.state.selection;
				const handled = editor.view.someProp('handleTextInput', (f) => f(editor.view, from, to, ch, () => editor.state.tr.insertText(ch, from, to)));
				if (!handled) editor.view.dispatch(editor.state.tr.insertText(ch, from, to));
			}
			return;
		case 'toggleBold':
		case 'toggleItalic':
		case 'toggleUnderline':
		case 'toggleBulletList':
		case 'toggleOrderedList':
		case 'toggleBlockquote':
		case 'sinkListItem':
		case 'liftListItem':
			if (op.op === 'sinkListItem' || op.op === 'liftListItem') editor.commands[op.op]('listItem');
			else editor.commands[op.op]();
			return;
		case 'applyLink': {
			const url = op.arg;
			if (url === '') {
				editor.chain().extendMarkRange('link').unsetLink().run();
				return;
			}
			const href = /^[a-z]+:/i.test(url) ? url : `https://${url}`;
			editor.chain().extendMarkRange('link').setLink({ href }).run();
			return;
		}
		case 'seedSignature':
			region.applySignatureSeed(editor, op.arg);
			return;
		case 'insertSignature':
			region.insertSignature(editor, op.arg);
			return;
		case 'removeSignature':
			region.removeSignature(editor);
			return;
		default:
			throw new Error(`unknown op ${op.op}`);
	}
};

const active = (editor) => ({
	bold: editor.isActive('bold'),
	italic: editor.isActive('italic'),
	underline: editor.isActive('underline'),
	link: editor.isActive('link') ? editor.getAttributes('link').href ?? null : null,
	bulletList: editor.isActive('bulletList'),
	orderedList: editor.isActive('orderedList'),
	blockquote: editor.isActive('blockquote'),
	signature: region.hasSignature(editor)
});

const selectionOf = (editor) => {
	const { anchor, head } = editor.state.selection;
	return { anchor: fromPos(editor, anchor), head: fromPos(editor, head) };
};

const dir = new URL('../../fixtures/editor/', import.meta.url);
mkdirSync(dir, { recursive: true });
const write = (name, value) => writeFileSync(new URL(name, dir), JSON.stringify(value, null, '\t') + '\n');

const SIG = '<p>Ada <strong>Calloway</strong></p><p><img data-thelemail-sig-image="k1" alt="logo" width="80" src="" class="sig-img"></p>';
const SIG_TWO = '<p>Bo Calloway<br>Calloway &amp; Co</p>';
const SEEDED = `<p></p><p></p><div data-thelemail-signature="1">${SIG}</div>`;

const parseInputs = [
	['empty', ''],
	['empty paragraph', '<p></p>'],
	['plain', '<p>hello</p>'],
	['empty paragraphs kept', '<p>a</p><p></p><p></p><p>b</p>'],
	['adjacent marks', '<p><strong>a</strong><strong><em>b</em></strong>c</p>'],
	['mark order', '<p><u><em><strong>x</strong></em></u></p>'],
	['b i u tags', '<p><b>bold</b> <i>it</i> <u>un</u></p>'],
	['merged runs', '<p><strong>a</strong><strong>b</strong></p>'],
	['nested shared marks', '<p><strong>a<em>b</em>c</strong></p>'],
	['overlap', '<p><strong>ab<em>cd</em></strong><em>ef</em></p>'],
	['underline inside link', '<p><a href="https://calloway.test">a<u>b</u></a></p>'],
	['link', '<p><a href="https://calloway.test/x?a=1&amp;b=2">site</a></p>'],
	['link attrs', '<p><a target="_blank" rel="noopener noreferrer nofollow" href="https://calloway.test">site</a></p>'],
	['link bold partial', '<p><a href="https://calloway.test">li<strong>nk</strong></a> after</p>'],
	['bold around link', '<p><strong>x <a href="https://calloway.test">y</a> z</strong></p>'],
	['adjacent links', '<p><a href="https://a.test">a</a><a href="https://b.test">b</a></p>'],
	['mailto', '<p><a href="mailto:ada@calloway.test">Ada</a></p>'],
	['javascript link', '<p><a href="javascript:alert(1)">x</a></p>'],
	['hash link', '<p><a href="#top">top</a></p>'],
	['break', '<p>a<br>b</p>'],
	['trailing break', '<p>a<br><br></p>'],
	['only break', '<p><br></p>'],
	['collapsed spaces', '<p>  a   b  </p>'],
	['newline space', '<p>a\n b</p>'],
	['nbsp', '<p>&nbsp;a&nbsp;&nbsp;b&nbsp;</p>'],
	['escapes', '<p>a &amp; b &lt;c&gt; "q" \'s\'</p>'],
	['unicode', '<p>Ãda — ✓ 𝒜 😀</p>'],
	['bullet list', '<ul><li><p>a</p></li><li><p>b</p></li></ul>'],
	['bare items', '<ul><li>a</li><li>b</li></ul>'],
	['ordered start', '<ol start="3"><li><p>c</p></li></ol>'],
	['ordered start one', '<ol start="1"><li><p>a</p></li></ol>'],
	['nested list', '<ul><li><p>a</p><ul><li><p>b</p></li></ul></li><li><p>c</p></li></ul>'],
	['mixed nested', '<ol><li><p>a</p><ul><li><p>b</p><ol><li><p>c</p></li></ol></li></ul></li></ol>'],
	['item paragraphs', '<ol><li><p>a</p><p>b</p></li></ol>'],
	['item with quote', '<ul><li><p>a</p><blockquote><p>q</p></blockquote></li></ul>'],
	['empty item', '<ul><li><p></p></li></ul>'],
	['quote', '<blockquote><p>q</p></blockquote>'],
	['quote bare text', '<blockquote>bare</blockquote>'],
	['nested quote', '<blockquote><p>a</p><blockquote><p>b</p></blockquote></blockquote>'],
	['quote with list', '<blockquote><ul><li><p>a</p></li></ul></blockquote>'],
	['gmail quote', '<p>Thanks</p><div class="gmail_quote"><div class="gmail_attr">On Wed, 3 Jun 2026 at 14:05, Ada &lt;ada@calloway.test&gt; wrote:</div><blockquote class="gmail_quote" style="margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex"><p>Original</p></blockquote></div>'],
	['seeded signature', SEEDED],
	['signature after text', `<p>hello</p><div data-thelemail-signature="1">${SIG}</div><p></p>`],
	['signature image no width', '<div data-thelemail-signature="1"><p><img data-thelemail-sig-image="k2" alt="a &quot;q&quot; &amp; b" src=""></p></div>'],
	['signature break text', `<div data-thelemail-signature="1">${SIG_TWO}</div>`],
	['signature bare text', '<div data-thelemail-signature="1">Ada</div>'],
	['inline image text', '<p>Hi <img data-thelemail-sig-image="k3" alt="" src=""> there</p>'],
	['foreign image', '<p>a<img src="https://calloway.test/x.png">b</p>'],
	['heading', '<h1>Title</h1><p>x</p>'],
	['divs', '<div>a</div><div>b</div>'],
	['div text mix', '<div>a<p>b</p>c</div>'],
	['bare text', 'just text'],
	['bare inline', '<strong>bold</strong> text'],
	['table', '<table><tr><td>a</td><td>b</td></tr></table>'],
	['pre', '<pre>code\n  x</pre>'],
	['strike', '<p><s>gone</s> <del>del</del></p>'],
	['span styles', '<p><span style="font-weight:bold">b</span> <span style="font-style:italic">i</span> <span style="text-decoration:underline">u</span></p>'],
	['hr', '<p>a</p><hr><p>b</p>'],
	['ends in list', '<p>a</p><ul><li><p>b</p></li></ul>'],
	['ends in quote', '<p>a</p><blockquote><p>b</p></blockquote>']
];

const parse = parseInputs.map(([name, input]) => {
	const editor = make(input);
	const out = { name, input, html: editor.getHTML(), text: editor.getText() };
	editor.destroy();
	return out;
});

const commandCases = [
	['bold selection', '<p>one two three</p>', [select('two', 'two'), cmd('toggleBold')]],
	['bold shortcut', '<p>one two three</p>', [select('two', 'two'), key('Mod-b')]],
	['italic shortcut', '<p>one two three</p>', [select('one', 'two'), key('Mod-i')]],
	['underline shortcut', '<p>one two three</p>', [select('two', 'three'), key('Mod-u')]],
	['unbold fully bold', '<p>a <strong>bold</strong> b</p>', [select('bold', 'bold'), cmd('toggleBold')]],
	['bold with stored marks across break', '<p>a<br>b</p>', [select('a', 'b'), cmd('toggleBold')]],
	['bold partly bold', '<p>a <strong>bo</strong>ld b</p>', [select('bo', 'ld'), cmd('toggleBold')]],
	['bold across paragraphs', '<p>first</p><p>second</p>', [select('rst', 'sec'), cmd('toggleBold')]],
	['caret bold then type', '<p>ab</p>', [caret('a'), cmd('toggleBold'), type('X')]],
	['caret toggle twice then type', '<p>ab</p>', [caret('a'), cmd('toggleBold'), cmd('toggleBold'), type('X')]],
	['caret unbold inside bold', '<p><strong>ab</strong></p>', [caret('a'), cmd('toggleBold'), type('X')]],
	['type continues bold', '<p><strong>ab</strong>c</p>', [caret('ab'), type('X')]],
	['type after link extends link', '<p><a href="https://calloway.test">site</a></p>', [caret('site'), type('X')]],
	['type before link at start', '<p><a href="https://calloway.test">site</a></p>', [caret('site', false), type('X')]],
	['bullet list on paragraph', '<p>a</p>', [caret('a'), cmd('toggleBulletList')]],
	['bullet list shortcut', '<p>a</p>', [caret('a'), key('Mod-Shift-8')]],
	['ordered list shortcut', '<p>a</p>', [caret('a'), key('Mod-Shift-7')]],
	['bullet list over two paragraphs', '<p>a</p><p>b</p><p>c</p>', [select('a', 'b'), cmd('toggleBulletList')]],
	['bullet list off', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('b'), cmd('toggleBulletList')]],
	['bullet list off middle', '<ul><li><p>a</p></li><li><p>b</p></li><li><p>c</p></li></ul>', [caret('b'), cmd('toggleBulletList')]],
	['bullet to ordered', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('a'), cmd('toggleOrderedList')]],
	['ordered to bullet nested', '<ol><li><p>a</p><ol><li><p>b</p></li></ol></li></ol>', [caret('b'), cmd('toggleBulletList')]],
	['list in quote', '<blockquote><p>a</p></blockquote>', [caret('a'), cmd('toggleBulletList')]],
	['list over list and paragraph', '<ul><li><p>a</p></li></ul><p>b</p>', [select('a', 'b'), cmd('toggleBulletList')]],
	['enter splits item', '<ul><li><p>abc</p></li></ul>', [caret('a'), key('Enter')]],
	['enter at item end', '<ul><li><p>abc</p></li></ul>', [caret('abc'), key('Enter'), type('d')]],
	['enter twice exits list', '<ul><li><p>a</p></li></ul>', [caret('a'), key('Enter'), key('Enter'), type('b')]],
	['enter on empty middle item', '<ul><li><p>a</p></li><li><p></p></li><li><p>c</p></li></ul>', [select([1, 0], [1, 0]), key('Enter')]],
	['enter on empty nested item', '<ul><li><p>a</p><ul><li><p>b</p></li><li><p></p></li></ul></li></ul>', [select([2, 0], [2, 0]), key('Enter'), type('x')]],
	['enter in second item paragraph', '<ul><li><p>a</p><p>bc</p></li></ul>', [caret('b'), key('Enter')]],
	['enter empty ordered item exits', '<ol><li><p>a</p></li><li><p></p></li></ol>', [select([1, 0], [1, 0]), key('Enter')]],
	['tab nests item', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('b'), key('Tab')]],
	['tab nests into existing sublist', '<ul><li><p>a</p><ul><li><p>b</p></li></ul></li><li><p>c</p></li></ul>', [caret('c'), key('Tab')]],
	['tab nests item with children', '<ul><li><p>a</p></li><li><p>b</p><ul><li><p>c</p></li></ul></li></ul>', [caret('b'), key('Tab')]],
	['tab on first item', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('a'), key('Tab')]],
	['tab outside list', '<p>a</p>', [caret('a'), key('Tab')]],
	['tab twice', '<ol><li><p>a</p></li><li><p>b</p></li><li><p>c</p></li></ol>', [caret('c'), key('Tab'), key('Tab')]],
	['shift tab lifts nested', '<ul><li><p>a</p><ul><li><p>b</p></li><li><p>c</p></li></ul></li></ul>', [caret('b'), key('Shift-Tab')]],
	['shift tab lifts last nested', '<ul><li><p>a</p><ul><li><p>b</p></li></ul></li></ul>', [caret('b'), key('Shift-Tab')]],
	['shift tab top level', '<ul><li><p>a</p></li><li><p>b</p></li><li><p>c</p></li></ul>', [caret('b'), key('Shift-Tab')]],
	['shift tab top level first', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('a'), key('Shift-Tab')]],
	['sink selection of items', '<ul><li><p>a</p></li><li><p>b</p></li><li><p>c</p></li></ul>', [select('b', 'c'), key('Tab')]],
	['backspace at item start', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('b', false), key('Backspace')]],
	['backspace at first item start', '<ul><li><p>a</p></li></ul>', [caret('a', false), key('Backspace')]],
	['backspace at paragraph after list', '<ul><li><p>a</p></li></ul><p>b</p>', [caret('b', false), key('Backspace')]],
	['backspace nested item start', '<ul><li><p>a</p><ul><li><p>b</p></li></ul></li></ul>', [caret('b', false), key('Backspace')]],
	['backspace item after sublist', '<ul><li><p>a</p><ul><li><p>b</p></li></ul></li><li><p>c</p></li></ul>', [caret('c', false), key('Backspace')]],
	['backspace second item paragraph', '<ul><li><p>a</p><p>b</p></li></ul>', [caret('b', false), key('Backspace')]],
	['backspace empty item', '<ul><li><p>a</p></li><li><p></p></li></ul>', [select([1, 0], [1, 0]), key('Backspace')]],
	['backspace paragraph after quote', '<blockquote><p>a</p></blockquote><p>b</p>', [caret('b', false), key('Backspace')]],
	['backspace second quote paragraph', '<blockquote><p>a</p><p>b</p></blockquote>', [caret('b', false), key('Backspace')]],
	['backspace into signature', '<p>a</p><div data-thelemail-signature="1"><p>b</p></div>', [caret('b', false), key('Backspace')]],
	['delete at item end', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [caret('a'), key('Delete')]],
	['delete at paragraph end before list', '<p>a</p><ul><li><p>b</p></li></ul>', [caret('a'), key('Delete')]],
	['backspace item with sublist', '<ul><li><p>a</p></li><li><p>b</p><ul><li><p>c</p></li></ul></li></ul>', [caret('b', false), key('Backspace')]],
	['backspace joins adjacent quotes', '<blockquote><p>a</p></blockquote><blockquote><p>b</p></blockquote>', [caret('b', false), key('Backspace')]],
	['backspace paragraph after signature', '<div data-thelemail-signature="1"><p>a</p></div><p>b</p>', [caret('b', false), key('Backspace')]],
	['backspace merges previous empty paragraph', '<p>a</p><p></p><p>b</p>', [caret('b', false), key('Backspace')]],
	['enter on empty middle quote paragraph', '<blockquote><p>a</p><p></p><p>c</p></blockquote>', [select([1, 0], [1, 0]), key('Enter')]],
	['enter splits bold keeps bold', '<p><strong>abcd</strong></p>', [caret('ab'), key('Enter'), type('X')]],
	['enter at start keeps marks of text', '<p><strong>ab</strong></p>', [caret('ab', false), key('Enter'), type('X')]],
	['enter at link end drops link', '<p><a href="https://a.test">site</a></p>', [caret('site'), key('Enter'), type('X')]],
	['enter across paragraphs', '<p>abc</p><p>def</p>', [select('b', 'd'), key('Enter')]],
	['enter across items', '<ul><li><p>abc</p></li><li><p>def</p></li></ul>', [select('b', 'd'), key('Enter')]],
	['ordered list keeps start when converting', '<ol start="4"><li><p>a</p></li></ol>', [caret('a'), cmd('toggleBulletList'), cmd('toggleOrderedList')]],
	['list joins previous list', '<ul><li><p>a</p></li></ul><p>b</p>', [caret('b'), cmd('toggleBulletList')]],
	['list joins next list', '<p>a</p><ul><li><p>b</p></li></ul>', [caret('a'), cmd('toggleBulletList')]],
	['list does not join other type', '<ol><li><p>a</p></li></ol><p>b</p>', [caret('b'), cmd('toggleBulletList')]],
	['list over paragraph and quote', '<p>a</p><blockquote><p>b</p></blockquote>', [select('a', 'b'), cmd('toggleBulletList')]],
	['tab in ordered nests with start one', '<ol start="3"><li><p>a</p></li><li><p>b</p></li></ol>', [caret('b'), key('Tab')]],
	['quote shortcut', '<p>a</p>', [caret('a'), key('Mod-Shift-b')]],
	['quote toggle', '<p>a</p><p>b</p>', [select('a', 'b'), cmd('toggleBlockquote')]],
	['quote off', '<blockquote><p>a</p><p>b</p></blockquote>', [caret('a'), cmd('toggleBlockquote')]],
	['quote off last', '<blockquote><p>a</p><p>b</p></blockquote>', [caret('b'), cmd('toggleBlockquote')]],
	['quote around list', '<ul><li><p>a</p></li></ul>', [caret('a'), cmd('toggleBlockquote')]],
	['quote in item', '<ul><li><p>a</p></li><li><p>b</p></li></ul>', [select('a', 'b'), cmd('toggleBlockquote')]],
	['backspace lifts quote', '<blockquote><p>a</p></blockquote>', [caret('a', false), key('Backspace')]],
	['enter in quote', '<blockquote><p>ab</p></blockquote>', [caret('a'), key('Enter')]],
	['enter on empty quote paragraph', '<blockquote><p>a</p><p></p></blockquote>', [select([1, 0], [1, 0]), key('Enter')]],
	['link selection', '<p>see calloway.test now</p>', [select('calloway.test', 'calloway.test'), cmd('applyLink', 'calloway.test')]],
	['link with scheme', '<p>mail Ada</p>', [select('Ada', 'Ada'), cmd('applyLink', 'mailto:ada@calloway.test')]],
	['link replace at caret', '<p>x <a href="https://a.test">site</a> y</p>', [caret('si'), cmd('applyLink', 'b.test')]],
	['link remove at caret', '<p>x <a href="https://a.test">site</a> y</p>', [caret('si'), cmd('applyLink', '')]],
	['link remove partial selection', '<p>x <a href="https://a.test">site</a> y</p>', [select('it', 'it'), cmd('applyLink', '')]],
	['link over bold', '<p>a <strong>b</strong> c</p>', [select('a', 'c'), cmd('applyLink', 'calloway.test')]],
	['link javascript refused', '<p>abc</p>', [select('abc', 'abc'), cmd('applyLink', 'javascript:alert(1)')]],
	['link at caret outside link', '<p>abc</p>', [caret('b'), cmd('applyLink', 'calloway.test'), type('X')]],
	['autolink domain', '<p></p>', [caret(null), type('Visit example.com ')]],
	['autolink https', '<p></p>', [caret(null), type('https://thelemail.com/a?b=1 ok')]],
	['autolink email', '<p></p>', [caret(null), type('ada@example.com ')]],
	['autolink enter', '<p></p>', [caret(null), type('example.com'), key('Enter'), type('x')]],
	['autolink file name', '<p></p>', [caret(null), type('notes.txt ')]],
	['autolink ip', '<p></p>', [caret(null), type('192.168.0.1 ')]],
	['autolink trailing dot', '<p></p>', [caret(null), type('example.com. ')]],
	['autolink parens', '<p></p>', [caret(null), type('(example.com) ')]],
	['autolink inside bold', '<p><strong>x</strong></p>', [caret('x'), type(' example.com ')]],
	['autolink after existing word', '<p>example.com</p>', [caret('example.com'), type(' ')]],
	['autolink mid text', '<p>a  b</p>', [caret('a '), type('example.com')]],
	['seed signature', '<p></p>', [cmd('seedSignature', SIG)]],
	['seed signature then type', '<p></p>', [cmd('seedSignature', SIG), type('Hi')]],
	['seed on content does nothing', '<p>hi</p>', [caret('h'), cmd('seedSignature', SIG)]],
	['insert signature', '<p>hello</p>', [caret('he'), cmd('insertSignature', SIG_TWO)]],
	['insert signature replaces', `<p>hello</p><div data-thelemail-signature="1">${SIG}</div><p></p>`, [caret('he'), cmd('insertSignature', SIG_TWO)]],
	['insert signature into trailing paragraph doc', '<p>hello</p><p></p>', [caret('he'), cmd('insertSignature', SIG_TWO)]],
	['insert signature caret at end', '<p>hello</p><p></p>', [caret(null), cmd('insertSignature', SIG_TWO)]],
	['insert signature in empty doc', '<p></p>', [cmd('insertSignature', SIG_TWO)]],
	['remove signature', `<p>hello</p><div data-thelemail-signature="1">${SIG}</div><p></p>`, [caret('hello'), cmd('removeSignature')]],
	['remove signature caret inside', `<p>hello</p><div data-thelemail-signature="1">${SIG_TWO}</div>`, [caret('Co'), cmd('removeSignature')]],
	['remove seeded signature', SEEDED, [caret(null), cmd('removeSignature')]],
	['enter in signature', `<div data-thelemail-signature="1">${SIG_TWO}</div>`, [caret('Bo'), key('Enter')]],
	['list in signature', `<p>a</p><div data-thelemail-signature="1"><p>b</p></div>`, [caret('b'), cmd('toggleBulletList')]],
	['shift enter break', '<p>ab</p>', [caret('a'), key('Shift-Enter'), type('x')]]
];

const commands = commandCases.map(([name, input, ops]) => {
	const editor = make(input);
	const resolved = [];
	for (const op of ops) {
		const r = resolveOp(editor, op);
		if (r.op === 'select') {
			r.anchor = normalizeLeafPos(editor, r.anchor);
			r.head = normalizeLeafPos(editor, r.head);
		}
		resolved.push(r);
		run(editor, r);
	}
	const out = { name, input, ops: resolved, html: editor.getHTML(), text: editor.getText(), selection: selectionOf(editor), active: active(editor) };
	editor.destroy();
	return out;
});

const words = [
	'example.com', 'www.example.com', 'calloway.test', 'thelemail.com', 'sub.domain.co.uk', 'example.com/path', 'example.com/a?b=1&c=2#frag',
	'http://example.com', 'https://example.com/', 'https://example.com/a_(b)', 'HTTPS://CALLOWAY.TEST', 'ftp://files.example.com',
	'mailto:ada@example.com', 'tel:+15550100', 'ada@example.com', 'ada.lovelace+tag@mail.calloway.com', 'example.com:8080', 'example.com:8080/x',
	'localhost', 'localhost:3000', 'http://localhost:3000', '192.168.0.1', 'http://192.168.0.1', '10.0.0.1:80',
	'notes.txt', 'file.pdf', 'image.png', 'script.js', 'index.html', 'a.b', 'example.c', 'example.co', 'example.museum', 'example.xn--p1ai',
	'example.com.', 'example.com,', 'example.com!', 'example.com?', 'example.com:', 'example.com;', '"example.com"', "'example.com'",
	'(example.com)', '[example.com]', '{example.com}', '<example.com>', '(example.com', 'example.com)', 'example.com/x)', 'https://example.com/x).',
	'example.com1', 'calloway.com1', 'x.calloway.com/über', 'bücher.de', 'пример.рф', 'example.com/…', 'e.g.', 'i.e.', 'U.S.A.', 'v1.2.3', '3.14', '1.5x',
	'Mr.Calloway', 'end.Next', 'foo..com', '.com', 'com.', '-calloway.com', 'calloway-.com', 'cal_loway.com', 'calloway.com/a b',
	'javascript:alert(1)', 'data:text/html,x', 'about:blank', 'custom:thing', 'skype:calloway', 'ada@calloway', '@calloway.com', 'ada@', 'ada@@calloway.com',
	'https://', 'http://x', 'www.', 'www.calloway', 'calloway.COM', 'CALLOWAY.TEST', 'example.com#', 'example.com/#/a', 'example.com?q', 'example.com/a.b.c'
];

const autolink = words.map((word) => {
	const editor = make('<p></p>');
	run(editor, { op: 'type', text: word + ' ' });
	const out = { word, html: editor.getHTML() };
	editor.destroy();
	return out;
});

setLocale('en');
setMailLocale('dmy', '24', 'UTC');
const source = { fromDisplay: 'Ada Calloway', fromAddress: 'ada@calloway.test', toLine: 'Bo Calloway <bo@calloway.test>', epoch: Date.UTC(2026, 5, 3, 14, 5), subject: 'Re: Plans', html: '<p>Original <b>body</b>.</p>', text: 'Original body.' };
const quotes = {
	none: null,
	reply: { html: quote.replyQuoteHtml(source), text: quote.replyQuoteText(source) },
	forward: { html: quote.forwardQuoteHtml(source), text: quote.forwardQuoteText(source) }
};
const composeBodies = [
	['empty', '<p></p>'],
	['whitespace', '<p>   </p><p></p>'],
	['text', '<p>Thanks, see below.</p>'],
	['padded text', '<p></p><p>  Thanks  </p><p></p>'],
	['signature only', SEEDED],
	['text and signature', `<p>Hi</p><div data-thelemail-signature="1">${SIG}</div>`],
	['image only', '<div data-thelemail-signature="1"><p><img data-thelemail-sig-image="k1" alt="" src=""></p></div>'],
	['list', '<ul><li><p>a</p></li></ul>'],
	['nbsp only', '<p>&nbsp;</p>']
];
const compose = [];
for (const [name, html] of composeBodies) {
	for (const [kind, q] of Object.entries(quotes)) {
		const editor = make(html);
		const editorHtml = editor.getHTML();
		const editorText = editor.getText();
		editor.destroy();
		const bodyStr = editorText.trim();
		const body = q ? (bodyStr ? `${bodyStr}\n\n${q.text}` : q.text) : bodyStr;
		const bodyHtml = (q ? `${bodyStr || region.hasRenderableHtml(editorHtml) ? editorHtml : ''}${q.html}` : editorHtml) || null;
		compose.push({ name: `${name} ${kind}`, input: html, quoteHtml: q?.html ?? null, quoteText: q?.text ?? null, html: editorHtml, text: editorText, body, bodyHtml, sendable: !!bodyStr || !!q });
	}
}

const linkifySource = readFileSync(createRequire(require.resolve('@tiptap/extension-link')).resolve('linkifyjs').replace(/\.cjs$/, '.mjs'), 'utf8');
const decodeTlds = (encoded) => {
	const words = [];
	const stack = [];
	let i = 0;
	while (i < encoded.length) {
		let digits = 0;
		while (/[0-9]/.test(encoded[i + digits] ?? '')) digits++;
		if (digits > 0) {
			words.push(stack.join(''));
			for (let pop = parseInt(encoded.substring(i, i + digits), 10); pop > 0; pop--) stack.pop();
			i += digits;
		} else {
			stack.push(encoded[i]);
			i++;
		}
	}
	return words;
};
const encoded = (name) => linkifySource.match(new RegExp(`const ${name} = '([^']*)'`))[1];
const tlds = [...decodeTlds(encoded('encodedTlds')), ...decodeTlds(encoded('encodedUtlds'))];
writeFileSync(new URL('../../crates/thelemail-editor/src/tlds.txt', import.meta.url), tlds.join('\n') + '\n');

write('parse.json', parse);
write('commands.json', commands);
write('autolink.json', autolink);
write('compose.json', compose);
process.exit(0);
