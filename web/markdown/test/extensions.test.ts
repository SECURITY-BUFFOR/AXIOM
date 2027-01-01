import { describe, expect, it } from 'vitest';
import { findTodoMarkers, parseAttrBlock, TODO_PATTERN } from '../src/index';
import { both, preview, render } from './helpers';

describe('1. attributes', () => {
  it('applies to headings', () => {
    for (const html of both('## Scope {#scope .numbered .in-toc data-toc-title="Short"}')) {
      expect(html).toBe('<h2 id="scope" class="numbered in-toc" data-toc-title="Short">Scope</h2>\n');
    }
  });

  it('applies to paragraphs, at the end or on the last line', () => {
    expect(render('Some text {.lead}')).toBe('<p class="lead">Some text</p>\n');
    expect(render('Some text\n{#p1 .lead}')).toBe('<p id="p1" class="lead">Some text</p>\n');
  });

  it('applies a stand-alone attribute paragraph to the block before it', () => {
    expect(render('| a |\n|---|\n| 1 |\n\n{.compact}')).toMatch(/^<table class="compact">/);
    expect(render('- a\n- b\n\n{.dense}')).toMatch(/^<ul class="dense">/);
    expect(render('```\ncode\n```\n\n{#c1}')).toMatch(/^<pre class="code-block" id="c1" v-pre>/);
  });

  it('applies to images and links', () => {
    expect(render('Look ![logo](/images/name/l.png){width=50%} here')).toContain('<img src="/images/name/l.png" alt="logo" width="50%"> here');
    expect(preview('[site](https://x.org){.ext target=_blank}')).toContain('<a href="https://x.org" class="ext" target="_blank">site</a>');
  });

  it('applies after the fence language', () => {
    expect(render('```js {.numbered #listing}\nx\n```')).toMatch(/^<pre class="code-block language-js numbered" id="listing" v-pre>/);
  });

  it('parses ids, classes, quoted and bare values', () => {
    expect(parseAttrBlock('{#a .b c=d e="f g" h=\'i\'}')).toEqual({
      attrs: [['id', 'a'], ['class', 'b'], ['c', 'd'], ['e', 'f g'], ['h', 'i']],
      end: 25,
    });
    expect(parseAttrBlock('{{ x }}')).toBeNull();
    expect(parseAttrBlock('{just words}')).toBeNull();
    expect(parseAttrBlock('{.a hidden}')?.attrs).toEqual([['class', 'a'], ['hidden', '']]);
  });

  it('leaves ordinary braces alone', () => {
    expect(render('A set {x, y} in text')).toBe('<p>A set {x, y} in text</p>\n');
    expect(render('Ends with a set {1, 2}')).toBe('<p>Ends with a set {1, 2}</p>\n');
  });
});

describe('2. footnotes', () => {
  const text = 'Claim[^src] and more.\n\n[^src]: The *source*.';

  it('render mode: <footnote> at the call site, definition removed', () => {
    expect(render(text)).toBe('<p>Claim<footnote>The <em>source</em>.</footnote> and more.</p>\n');
  });

  it('render mode: inline footnotes', () => {
    expect(render('Text^[an *inline* note] end')).toBe('<p>Text<footnote>an <em>inline</em> note</footnote> end</p>\n');
  });

  it('render mode: adjacent calls get a separator', () => {
    expect(render('X[^a][^b]\n\n[^a]: A\n[^b]: B')).toBe(
      '<p>X<footnote>A</footnote><span class="footnote-call-separator"></span><footnote>B</footnote></p>\n',
    );
  });

  it('keeps multi-block definitions', () => {
    const html = render('X[^a]\n\n[^a]: First.\n\n    Second.\n\nAfter');
    expect(html).toBe('<p>X<footnote><p>First.</p><p>Second.</p></footnote></p>\n<p>After</p>\n');
  });

  it('keeps the lines of code in a footnote', () => {
    const json = ['{"a": "b",', '"c": "d"}', '', '"e"'].join('\n');
    const code = (text: string) => /<pre[\s\S]*<\/pre>/.exec(text)?.[0];
    const block = '```json\n' + json + '\n```';
    const src = 'A[^a]\n\n[^a]: See\n\n' + block.replace(/^(?=.)/gm, '    ');
    expect(code(render(src))).toBe(code(render(block)));
    expect(code(preview(src))).toBe(code(preview(block)));
  });

  it('emits soft line breaks inside footnote text as spaces', () => {
    const src = 'A[^a] b^[one\ntwo]\nnext line\n\n[^a]: first\n    second';
    expect(render(src)).toBe('<p>A<footnote>first second</footnote> b<footnote>one two</footnote>\nnext line</p>\n');
    expect(preview(src)).toContain('<ol class="footnotes-list"><li>first second</li><li>one two</li></ol>');
    expect(preview(src)).toContain('</sup>\nnext line</p>');
  });

  it('preview mode: numbered calls and a list at the end', () => {
    expect(preview(`${text}\n\nAgain[^src] and ^[inline]`)).toBe(
      '<p>Claim<sup class="footnote-ref">1</sup> and more.</p>\n' +
        '<p>Again<sup class="footnote-ref">1</sup> and <sup class="footnote-ref">2</sup></p>\n' +
        '<section class="footnotes"><ol class="footnotes-list"><li>The <em>source</em>.</li><li>inline</li></ol></section>\n',
    );
  });

  it('leaves calls without a definition as text', () => {
    expect(render('A[^none] b')).toBe('<p>A[^none] b</p>\n');
  });

  it('survives a footnote that cites itself', () => {
    expect(render('A[^x]\n\n[^x]: again[^x]')).toBe('<p>A<footnote>again<footnote></footnote></footnote></p>\n');
  });
});

describe('links to pictures and files of a project', () => {
  it('names may have blanks, brackets and quotes, written as they are or encoded', () => {
    const src = (text: string) => /(?:src|href)="([^"]*)"/.exec(render(text))?.[1];
    for (const [name, encoded] of [
      ['My shot.png', 'My%20shot.png'],
      ['scan (1) final.png', 'scan%20(1)%20final.png'],
      ["client's logo 100%.png", "client's%20logo%20100%25.png"],
      ['zażółć 2.png', 'za%C5%BC%C3%B3%C5%82%C4%87%202.png'],
    ]) {
      expect(src(`![x](/images/name/${name})`)).toBe(`/images/name/${encoded}`);
      expect(src(`[x](/files/name/${name})`)).toBe(`/files/name/${encoded}`);
      expect(src(`![x](/images/name/${encoded})`)).toBe(`/images/name/${encoded}`);
    }
    expect(render('A ![x](/images/name/My shot.png "Title") and ![y](/images/name/b.png) end')).toBe(
      '<p>A <img src="/images/name/My%20shot.png" alt="x" title="Title"> and <img src="/images/name/b.png" alt="y"> end</p>\n',
    );
  });

  it('other addresses still end at the first blank', () => {
    expect(render('[x](/other/my shot.png)')).toBe('<p>[x](/other/my shot.png)</p>\n');
    expect(render('[a](/files/name/README "b.txt") and [c](/files/name/READ ME) and [d](/files/name/e.txt)')).toBe(
      '<p><a href="/files/name/README" title="b.txt">a</a> and [c](/files/name/READ ME) and <a href="/files/name/e.txt">d</a></p>\n',
    );
  });
});

describe('3. task lists', () => {
  it('marks items and adds disabled checkboxes', () => {
    for (const html of both('- [ ] open\n- [x] done\n- [X] also done\n- plain')) {
      expect(html).toBe(
        '<ul class="contains-task-list">\n' +
          '<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled> open</li>\n' +
          '<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled checked> done</li>\n' +
          '<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled checked> also done</li>\n' +
          '<li>plain</li>\n</ul>\n',
      );
    }
  });

  it('works in ordered and loose lists', () => {
    expect(render('1. [x] one\n\n2. [ ] two')).toContain('<li class="task-list-item">\n<p><input type="checkbox" class="task-list-item-checkbox" disabled checked> one</p>');
  });

  it('ignores brackets that are not a marker', () => {
    expect(render('- [y] no')).toBe('<ul>\n<li>[y] no</li>\n</ul>\n');
  });
});

describe('4. figures', () => {
  it('turns an image-only paragraph into a figure with caption', () => {
    for (const html of both('![The *login* page](/images/name/login.png)')) {
      expect(html).toMatch(/^<figure><img src="[^"]*\/images\/name\/login.png" alt="The login page"><figcaption>The <em>login<\/em> page<\/figcaption>\n<\/figure>\n$/);
    }
  });

  it('omits the caption when the alt text is empty and keeps image attributes on the image', () => {
    expect(render('![](/images/name/a.png){width=40% .shot}')).toBe('<figure><img src="/images/name/a.png" alt="" width="40%" class="shot"></figure>\n');
  });

  it('does not make a figure when the paragraph has other content', () => {
    expect(render('Before ![a](/x.png)')).toBe('<p>Before <img src="/x.png" alt="a"></p>\n');
  });
});

describe('5. table captions', () => {
  const table = '| a |\n|---|\n| 1 |\n\n';

  it('uses a following "Table:" paragraph as caption', () => {
    expect(render(`${table}Table: Open *ports*`)).toMatch(/^<table>\n<caption>Open <em>ports<\/em><\/caption>\n<thead>/);
  });

  it('accepts the ": " prefix', () => {
    expect(preview(`${table}: Hosts`)).toMatch(/^<table>\n<caption>Hosts<\/caption>/);
  });

  it('moves trailing attributes to the table', () => {
    expect(render(`${table}Table: Hosts {#hosts .wide}`)).toMatch(/^<table id="hosts" class="wide">\n<caption>Hosts<\/caption>/);
  });

  it('leaves other paragraphs after tables alone', () => {
    expect(render(`${table}Tables: not a caption`)).toContain('</table>\n<p>Tables: not a caption</p>');
  });
});

describe('6. math', () => {
  it('renders inline math with KaTeX', () => {
    const html = render('Area $\\pi r^2$ here');
    expect(html).toMatch(/^<p>Area <span class="math-inline" v-pre><span class="katex">/);
    expect(html).not.toContain('katex-mathml');
  });

  it('follows the dollar rules', () => {
    expect(render('costs $20 and $30')).toBe('<p>costs $20 and $30</p>\n');
    expect(render('a $ b$ c')).toBe('<p>a $ b$ c</p>\n');
    expect(render('a $b $ c')).toBe('<p>a $b $ c</p>\n');
    expect(render('a $x$1 b')).toBe('<p>a $x$1 b</p>\n');
    expect(render('escaped \\$x$')).toBe('<p>escaped $x$</p>\n');
  });

  it('does not end a formula in a code span', () => {
    expect(render('call $(id) and `$x`')).toBe('<p>call $(id) and <code v-pre>$x</code></p>\n');
    expect(render('pid $$ and ``$$ ` $$`` end')).toBe('<p>pid $$ and <code v-pre>$$ ` $$</code> end</p>\n');
    expect(render('$a ` b$')).toMatch(/^<p><span class="math-inline"/);
    expect(render('$a$ and `b$`')).toMatch(/^<p><span class="math-inline".*and <code v-pre>b\$<\/code><\/p>/);
  });

  it('renders $$ blocks and ```math fences as display math', () => {
    for (const src of ['$$\nx^2\n$$', '```math\nx^2\n```']) {
      expect(render(src)).toMatch(/^<div class="math-display" v-pre><span class="katex-display">/);
      expect(preview(src)).toMatch(/^<div class="math-display"><span class="katex-display">/);
    }
  });

  it('a lone $$ without a closing line stays text', () => {
    expect(render('$$\nx')).toBe('<p>$$\nx</p>\n');
  });

  it('renders KaTeX error output with the message as tooltip, without throwing', () => {
    const html = render('$\\frac{1}$');
    expect(html).toContain('katex-error');
    expect(html).toMatch(/title="[^"]*KaTeX parse error/);
  });
});

describe('7. mermaid', () => {
  const src = '```mermaid\ngraph TD\n  A-->B\n```';

  it('render mode: <mermaid-diagram> holding the source as a string literal', () => {
    expect(render(src)).toBe('<mermaid-diagram :text="&quot;graph TD\\n  A--&gt;B&quot;"></mermaid-diagram>\n');
  });

  it('preview mode: plain source block', () => {
    expect(preview(src)).toBe('<pre class="mermaid-src">graph TD\n  A--&gt;B</pre>\n');
  });

  it('never exposes template syntax from the source', () => {
    expect(render('```mermaid\ngraph TD\n  A["{{7*7}}"]\n```')).not.toMatch(/>[^<]*\{\{/);
  });
});

describe('8. code', () => {
  it('highlights known languages', () => {
    expect(render('```python\nprint("x")\n```')).toBe(
      '<pre class="code-block language-python" v-pre><code class="hljs language-python"><span class="hljs-built_in">print</span>(<span class="hljs-string">&quot;x&quot;</span>)</code></pre>\n',
    );
  });

  it('escapes unknown languages and plain blocks', () => {
    expect(preview('```nosuchlang\n<a>\n```')).toBe('<pre class="code-block language-nosuchlang"><code class="hljs language-nosuchlang">&lt;a&gt;</code></pre>\n');
    expect(preview('    <b>')).toBe('<pre class="code-block"><code class="hljs">&lt;b&gt;</code></pre>\n');
  });
});

describe('9. template expressions', () => {
  it('pass through untouched in render mode', () => {
    expect(render('Hi {{ report.customer_name }} and {{ a_b * c_d }} [x]({{ y }})')).toBe(
      '<p>Hi {{ report.customer_name }} and {{ a_b * c_d }} [x]({{ y }})</p>\n',
    );
    expect(render('{{ a < b && c > "d" }}')).toBe('<p>{{ a < b && c > "d" }}</p>\n');
    expect(render('{{ {a: 1}.a }}')).toBe('<p>{{ {a: 1}.a }}</p>\n');
  });

  it('are shown as template variables in preview mode', () => {
    expect(preview('Hi {{ a < b }}')).toBe('<p>Hi <span class="template-variable">{{ a &lt; b }}</span></p>\n');
  });

  it('are not touched by to-do or footnote rules', () => {
    expect(render('{{ TODO_list }}')).toBe('<p>{{ TODO_list }}</p>\n');
  });
});

describe('10. to-do markers', () => {
  it('marks every spelling in text', () => {
    for (const html of both('TODO ToDo TO-DO To-Do TODo')) {
      expect(html).toBe(
        '<p><span class="todo">TODO</span> <span class="todo">ToDo</span> <span class="todo">TO-DO</span> <span class="todo">To-Do</span> <span class="todo">TODo</span></p>\n',
      );
    }
  });

  it('marks text in headings, emphasis and links but not code', () => {
    expect(render('# A TODO\n\n*TODO* [TODO](https://x.org) `TODO`\n\n```\nTODO\n```')).toBe(
      '<h1>A <span class="todo">TODO</span></h1>\n' +
        '<p><em><span class="todo">TODO</span></em> <a href="https://x.org"><span class="todo">TODO</span></a> <code v-pre>TODO</code></p>\n' +
        '<pre class="code-block" v-pre><code class="hljs">TODO</code></pre>\n',
    );
  });

  it('does not match lowercase "todo" or "today"', () => {
    expect(render('todo Todo today')).toBe('<p>todo Todo today</p>\n');
  });

  it('does not match inside of words', () => {
    const words = 'AUTODOWNLOAD AUTO-DOMAIN MASTODON TODOS TODO_list zażółćTODO TODO1';
    expect(render(words)).toBe(`<p>${words}</p>\n`);
    expect(render('(TODO) TODO: TO-DO.')).toBe(
      '<p>(<span class="todo">TODO</span>) <span class="todo">TODO</span>: <span class="todo">TO-DO</span>.</p>\n',
    );
  });

  it('exports the pattern for editor highlighting', () => {
    expect('x TODO y To-Do'.match(TODO_PATTERN)).toEqual(['TODO', 'To-Do']);
    expect(findTodoMarkers('a ToDo')).toEqual([{ from: 2, to: 6 }]);
  });
});

describe('11. links to #id', () => {
  it('render mode: <ref> elements, empty text shows the target title', () => {
    expect(render('See [](#scope) and [this table](#t1){.x}')).toBe('<p>See <ref to="scope"></ref> and <ref to="t1" class="x">this table</ref></p>\n');
  });

  it('preview mode: links with class ref', () => {
    expect(preview('See [](#scope) and [text](#t1)')).toBe('<p>See <a href="#scope" class="ref">#scope</a> and <a href="#t1" class="ref">text</a></p>\n');
  });

  it('leaves other links alone', () => {
    expect(render('[a](https://x.org) [b](#)')).toBe('<p><a href="https://x.org">a</a> <a href="#">b</a></p>\n');
  });
});

describe('render-mode safety', () => {
  it('protects inline code, code blocks, math and mermaid from evaluation', () => {
    expect(render('`{{7*7}}`')).toBe('<p><code v-pre>{{7*7}}</code></p>\n');
    expect(render('```\n{{7*7}}\n```')).toBe('<pre class="code-block" v-pre><code class="hljs">{{7*7}}</code></pre>\n');
    expect(render('$x$')).toContain('<span class="math-inline" v-pre>');
  });

  it('never reads an escaped brace as the start of an attribute block', () => {
    expect(render('text \\{v-html="1+1"}')).toBe('<p>text {v-html=&quot;1+1&quot;}</p>\n');
    expect(render('[x](https://e.test)\\{title="t"}')).toBe('<p><a href="https://e.test">x</a>{title=&quot;t&quot;}</p>\n');
    expect(render('- item \\{.cls}')).toBe('<ul>\n<li>item {.cls}</li>\n</ul>\n');
    expect(render('para\n\n\\{.cls}')).toBe('<p>para</p>\n<p>{.cls}</p>\n');
    expect(render('text &#123;.cls}')).toBe('<p>text {.cls}</p>\n');
  });

  it('keeps entities and escaped braces inside attribute values', () => {
    expect(render('text {title="a &amp; \\{b"}')).toBe('<p title="a &amp; {b">text</p>\n');
  });

  it('does not accept template directives as attributes', () => {
    expect(parseAttrBlock('{v-html="1+1"}')).toBeNull();
    expect(parseAttrBlock('{.a v-if=x}')).toBeNull();
    expect(render('text {v-html="1+1"}')).toBe('<p>text {v-html=&quot;1+1&quot;}</p>\n');
  });

  it('protects escaped braces that look like an expression', () => {
    expect(render('\\{\\{7*7}}')).toBe('<p><span v-pre>{{7*7}}</span></p>\n');
  });

  it('preview mode has no v-pre', () => {
    expect(preview('`x` $y$\n\n```\nz\n```')).not.toContain('v-pre');
  });
});

describe('long texts', () => {
  const texts: [string, string][] = [
    ['opened expressions', '{{a '],
    ['opened expressions and a closed one', '{{a {b} '],
    ['dollar signs', '$a '],
    ['doubled dollar signs', '$$a '],
    ['dollar signs in front of digits', '$a$1 '],
    ['opened footnotes', '[^'],
    ['opened inline footnotes', '^[a '],
    ['blanks', '          '],
    ['blanks and braces', '{a   '],
    ['attribute blocks with an open quote', '{a="b '],
    ['links to files without an end', '[x](/files/name/a b'],
    ['backticks', '`$a '],
    ['runs of backticks', '$a$ `` $b ``` '],
  ];
  it.each(texts)('with many %s are converted quickly', (_name, part) => {
    const text = `x ${part.repeat(300_000 / part.length)} x}}$`;
    const started = performance.now();
    render(text);
    expect(performance.now() - started).toBeLessThan(3000);
  }, 120_000);
});
