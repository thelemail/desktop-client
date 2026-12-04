import { mkdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { core } from './core-loader.mjs';

const require = createRequire(new URL('../../web-client/packages/core/package.json', import.meta.url));
const { JSDOM } = require('jsdom');
const dom = new JSDOM('<!doctype html><html><head></head><body></body></html>');
globalThis.window = dom.window;
globalThis.document = dom.window.document;
globalThis.DOMParser = dom.window.DOMParser;
globalThis.Node = dom.window.Node;
globalThis.Element = dom.window.Element;

const { detectSourceKind, plainToHtml, markdownToHtml, renderSource } = await import(
	core + 'settings/signatureSource.ts'
);

const markdown = [
	'',
	'   ',
	'Ada Calloway',
	'Ada Calloway\nFounder, Calloway & Co',
	'Ada Calloway  \nFounder',
	'First paragraph\n\nSecond paragraph',
	'First\n\n\n\nSecond',
	'**Ada Calloway**\n*Founder*',
	'__Ada__ _Calloway_',
	'***both***',
	'~~gone~~ and ~single~',
	'`code` and ``co`de``',
	'# Heading one',
	'## Heading two\nfollowed by text',
	'###### Six',
	'####### Seven',
	'Setext\n===',
	'Setext two\n---',
	'[Calloway](https://calloway.thelemail.test)',
	'[Titled](https://calloway.thelemail.test "The title")',
	'<https://calloway.thelemail.test>',
	'Visit https://calloway.thelemail.test today',
	'Mail ada@thelemail.test now',
	'www.calloway.thelemail.test',
	'![Logo](https://calloway.thelemail.test/logo.png)',
	'![Logo](https://calloway.thelemail.test/logo.png "Logo title")',
	'[![Logo](https://calloway.thelemail.test/l.png)](https://calloway.thelemail.test)',
	'- one\n- two\n- three',
	'* star\n* list',
	'+ plus\n+ list',
	'1. one\n2. two',
	'3. three\n4. four',
	'1) paren\n2) list',
	'- outer\n  - inner\n  - inner two\n- outer two',
	'- loose\n\n- list',
	'- [ ] todo\n- [x] done',
	'> quoted line\n> second',
	'> outer\n>> inner',
	'```\nfenced\ncode\n```',
	'```js\nconst a = 1 < 2;\n```',
	'    indented code',
	'| Name | Role |\n| --- | :---: |\n| Ada | Founder |',
	'| a |\n|---|\n| b |\n| c |',
	'***',
	'Text\n\n---\n\nMore',
	'Line with <b>inline html</b>',
	'<div align="center">block html</div>\n\nafter',
	'<img data-thelemail-sig-image="obj-logo" src="" alt="">',
	'Ada\n<img data-thelemail-sig-image="obj-logo" src="" alt="">',
	'Escapes \\*not em\\* and \\# not heading',
	'Entities &amp; &copy; &#169; &nbsp;x',
	'Tom & Jerry < 3 > 2 "quoted"',
	'Trailing spaces   ',
	'Hard\\\nbreak',
	'Café — “smart” quotes…',
	'Ада Каллоуэй\nОснователь',
	'**bold with [link](https://x.test)**',
	'*em with `code`*',
	'snake_case_word and 2*3*4',
	'[ref link][1]\n\n[1]: https://calloway.thelemail.test',
	'Footnote[^1]\n\n[^1]: note',
	'Phone: +1 555 0100 | Fax: +1 555 0101',
	'Ada Calloway | Founder | [calloway.thelemail.test](https://calloway.thelemail.test)',
	'--\nAda',
	'-- \nAda Calloway\nFounder',
	'<script>alert(1)</script>Ada',
	'[x](javascript:alert(1))',
	'<p style="color:red">styled</p>',
	'Line one\nLine two\nLine three'
];

const html = [
	'',
	'<p>Ada Calloway</p>',
	'<p>Ada Calloway<br>Founder</p>',
	'<p>One</p><p>Two</p>',
	'<p><strong>Ada</strong> <em>Calloway</em></p>',
	'<p><b>Ada</b> <i>Calloway</i> <u>under</u></p>',
	'<p><s>gone</s> <del>del</del></p>',
	'<p><code>code</code></p>',
	'<h1>Heading</h1><h2>Two</h2><h6>Six</h6>',
	'<p><a href="https://calloway.thelemail.test">Calloway</a></p>',
	'<p><a href="https://calloway.thelemail.test" title="T">Titled</a></p>',
	'<p><a href="mailto:ada@thelemail.test">ada@thelemail.test</a></p>',
	'<p><a href="https://calloway.thelemail.test">https://calloway.thelemail.test</a></p>',
	'<p><a>no href</a></p>',
	'<p><img src="https://calloway.thelemail.test/logo.png" alt="Logo"></p>',
	'<p><img src="https://calloway.thelemail.test/logo.png" alt="Logo" title="T"></p>',
	'<p><img data-thelemail-sig-image="obj-logo" src="" alt=""></p>',
	'<p>Ada <img data-thelemail-sig-image="obj-logo" src="" alt="Logo" width="40"></p>',
	'<ul><li>one</li><li>two</li></ul>',
	'<ol><li>one</li><li>two</li></ol>',
	'<ol start="3"><li>three</li><li>four</li></ol>',
	'<ul><li>outer<ul><li>inner</li></ul></li><li>two</li></ul>',
	'<ul><li><p>para item</p></li><li><p>second</p></li></ul>',
	'<blockquote><p>quoted</p></blockquote>',
	'<blockquote><p>a</p><blockquote><p>b</p></blockquote></blockquote>',
	'<pre><code>fenced\ncode</code></pre>',
	'<pre><code class="language-js">const a = 1;</code></pre>',
	'<hr>',
	'<p>a</p><hr><p>b</p>',
	'<table><tr><td>Ada</td><td>Founder</td></tr></table>',
	'<div>Ada</div><div>Founder</div>',
	'<div><span style="color:#336699">Ada</span> Calloway</div>',
	'<p>Tom &amp; Jerry &lt; 3 &gt; 2 "quoted"</p>',
	'<p>*stars* _under_ # hash 1. one - dash + plus</p>',
	'<p>back\\slash and `tick` [brackets]</p>',
	'<p>  leading   and   inner   spaces  </p>',
	'<p>Café — “smart” quotes…&nbsp;nbsp</p>',
	'<p>Ада Каллоуэй</p>',
	'<p></p>',
	'<p><br></p>',
	'<p>line<br><br>gap</p>',
	'<p><strong>bold <a href="https://x.test">link</a></strong></p>',
	'<p><em>em <code>code</code></em></p>',
	'<p><strong> spaced </strong>word</p>',
	'Ada<br>Founder',
	'plain text only',
	'<p>Ada Calloway | Founder | <a href="https://calloway.thelemail.test">calloway.thelemail.test</a></p>',
	'<p>-- <br>Ada</p>',
	'<h3>Ada Calloway</h3><p><em>Founder</em><br><a href="tel:+15550100">+1 555 0100</a></p>',
	'<p># not heading</p>',
	'<p>1. not list</p>',
	'<p>+ plus start</p>',
	'<p>- dash start</p>',
	'<p>> not quote</p>',
	'<p>=== equals</p>',
	'<p>~~~ tildes</p>',
	'<p>a &lt;b&gt; tag &amp;amp; entity</p>',
	'<p>Wow! [x](y) a|b ~strike~ 50% $5 {braces} (parens)</p>',
	'<p>under_score_word and snake_case</p>',
	'<p>2*3*4 and **not bold**</p>',
	'<div><p>nested</p><div>deeper <b>bold</b></div></div>',
	'<p>text<br>\n  more</p>',
	'<p>tab\tchar and\nnewline</p>',
	'<span>inline only</span> <b>bold</b>',
	'<p><a href="https://x.test"><img src="https://x.test/i.png" alt="i"></a></p>',
	'<p><a href="https://x.test"><img data-thelemail-sig-image="k" src="" alt=""></a></p>',
	'<ul><li>one<br>two</li></ul>',
	'<ol><li><p>a</p><p>b</p></li></ol>',
	'<p><em>a</em><em>b</em></p>',
	'<p><strong></strong>empty</p>',
	'<p><font color="red">font</font> <small>small</small> <sup>sup</sup></p>',
	'<center>centered</center>',
	'<table><thead><tr><th>Name</th></tr></thead><tbody><tr><td>Ada</td></tr></tbody></table>'
];

const plain = [
	'',
	'Ada Calloway',
	'Ada Calloway\nFounder',
	'One\n\nTwo',
	'One\n\n\n\nTwo',
	'  padded  \n\n  second  ',
	'Tom & Jerry <tag> "q"',
	'Ada <ada@thelemail.test>'
];

const detect = [...new Set([...markdown, ...html, ...plain, 'Ada <ada@example.com>', '<em>x</em>', '1.5 hours', '- ', '>quote', '**', '| no end'])];

const cases = { markdown: [], html: [], plain: [], detect: [] };

for (const input of markdown) {
	cases.markdown.push({
		input,
		html: markdownToHtml(input),
		rendered: renderSource('markdown', input)
	});
}
for (const input of html) {
	cases.html.push({
		input,
		rendered: renderSource('html', input)
	});
}
for (const input of plain) {
	cases.plain.push({ input, html: plainToHtml(input), rendered: renderSource('rich', input) });
}
for (const input of detect) {
	cases.detect.push({ input, kind: detectSourceKind(input) });
}

const dir = new URL('../../fixtures/signature/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(new URL('source.json', dir), JSON.stringify(cases, null, '\t') + '\n');
console.log(
	`wrote ${cases.markdown.length} markdown, ${cases.html.length} html, ${cases.plain.length} plain, ${cases.detect.length} detect cases`
);
