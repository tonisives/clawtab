const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const source = fs.readFileSync(path.join(__dirname, '../shared/src/nfn/surface.js'), 'utf8');
const code = source.slice(source.indexOf('  function stripAnsi('), source.indexOf('  function field('));
const joined = lines => {
  const context = { lines };
  vm.runInNewContext(code + '\nresult = joinClaudeRows(lines);', context);
  return Array.from(context.result);
};
const rule = '─'.repeat(41);

test('Claude paragraphs and list items wrap at the width of the viewer', () => {
  assert.deepEqual(joined([
    '⏺ This answer is long enough to reach the',
    '  edge of the pane and then goes on for a',
    '  bit.',
    '',
    '  - A list item that also continues past',
    '    the edge of the pane.',
    '  - A short item',
    '  12. A numbered item that continues past',
    '      the edge.',
    rule, '❯ ', rule,
  ]), [
    '⏺ This answer is long enough to reach the edge of the pane and then goes on for a bit.',
    '',
    '  - A list item that also continues past the edge of the pane.',
    '  - A short item',
    '  12. A numbered item that continues past the edge.',
    rule, '❯ ', rule,
  ]);
});

test('short lines, code, tables and other programs keep their line breaks', () => {
  const code = ['⏺ Done', '  short line', '  another line', '  const value = compute(first, second);', '  return something;',
    '  │ a table cell that fills the pane     │', '  │ next row                             │', rule];
  assert.deepEqual(joined(code), code);
  const plain = ['  a paragraph from a different program which', '  is not Claude', rule];
  assert.deepEqual(joined(plain), plain);
  const noWidth = ['⏺ This answer is long enough to reach the', '  edge'];
  assert.deepEqual(joined(noWidth), noWidth);
});

test('joining keeps colors and links and does not add a space inside a split link', () => {
  const [line] = joined(['⏺ \x1b[1mThis answer is long enough to reach the   \x1b[0m', '\x1b[2m  edge\x1b[0m', rule]);
  assert.equal(line, '⏺ \x1b[1mThis answer is long enough to reach the\x1b[0m \x1b[2medge\x1b[0m');
  const url = 'https://example.test/' + 'a'.repeat(40);
  assert.equal(joined(['⏺ Link', '  ' + url.slice(0, 39), '  ' + url.slice(39), rule])[1], '  ' + url);
});

test('table rows stay together in one block that scrolls sideways', () => {
  const node = (tag, className, text) => ({ tag, className, text: text || '', style: {}, children: [], append(child) { this.children.push(child); } });
  const parent = { replaceChildren(fragment) { this.children = fragment.children; } };
  vm.runInNewContext(code + '\nrenderAnsi(parent, raw);', { URL, parent, el: node, externalLink: () => assert.fail(),
    raw: ['⏺ Result', '  ┌────┬────┐', '  │ \x1b[1ma\x1b[0m  │ b  │', '  └────┴────┘', '  Done'].join('\n'),
    document: { createDocumentFragment: () => node('fragment'), createTextNode: text => node('text', '', text) } });
  const text = item => item.text + item.children.map(text).join('');
  const tables = parent.children.filter(item => item.className === 'terminal-table');
  assert.deepEqual(tables.map(text), ['  ┌────┬────┐\n  │ a  │ b  │\n  └────┴────┘']);
  assert.equal(parent.children.map(text).join(''), '⏺ Result\n  ┌────┬────┐\n  │ a  │ b  │\n  └────┴────┘\n  Done');
});

test('unused rows above the input of a full-screen agent are not shown', () => {
  const render = raw => {
    const node = (tag, className, text) => ({ tag, className, text: text || '', style: {}, children: [], append(child) { this.children.push(child); } });
    const parent = { replaceChildren(fragment) { this.children = fragment.children; } };
    vm.runInNewContext(code + '\nrenderAnsi(parent, raw);', { URL, parent, raw, el: node, externalLink: () => assert.fail(),
      document: { createDocumentFragment: () => node('fragment'), createTextNode: text => node('text', '', text) } });
    return parent.children;
  };
  const text = nodes => nodes.map(item => item.text + text(item.children)).join('');
  const input = [rule, '❯ ', rule].join('\n');
  const nodes = render('⏺ Ready\n' + '   \n'.repeat(30) + '\x1b[31m\n' + '\n'.repeat(28) + input);
  assert.equal(text(nodes), '⏺ Ready\n\n\n' + input);
  assert.equal(nodes.find(item => item.text === rule).style.color, '#ff6b6b', 'colors set in a removed row still apply');
  assert.equal(text(render('one\n\n\ntwo')), 'one\n\n\ntwo');
});
