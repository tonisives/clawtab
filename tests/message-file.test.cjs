const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const ts = require('../desktop/node_modules/typescript');
const { markdownDocument } = require('../remote/scripts/message-surface.cjs');

const source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/lib/messageFile.ts'), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
}).outputText;
const loaded = {};
vm.runInNewContext(source, { exports: loaded, Uint8Array, require: name => ({
  buffer: { Buffer }, './messageMarkdownDocument.generated': { __esModule: true, default: markdownDocument() },
})[name] });
const { downloadMessageFile, messageFileDocument } = loaded;
const file = { id: 'host::1', index: 2, name: 'preview.html' };
const host = (bytes, mime, calls = []) => async command => {
  calls.push(command);
  return { mime, size: bytes.length, offset: command.offset, data: bytes.subarray(command.offset, command.offset + command.length).toString('base64') };
};

test('a file arrives in pieces and keeps its text', async () => {
  const bytes = Buffer.from('é'.repeat(200 * 1024)), calls = [], progress = [];
  const page = await downloadMessageFile(host(bytes, 'text/html', calls), file, value => progress.push(value), () => false);
  assert.deepEqual(calls.map(call => [call.op, call.id, call.index, call.offset, call.length]), [
    ['file', 'host::1', 2, 0, 0], ['file', 'host::1', 2, 0, 262144], ['file', 'host::1', 2, 262144, 147456],
  ]);
  assert.equal(progress.at(-1), 1);
  assert.equal(messageFileDocument(page), bytes.toString());
});

test('closing the viewer stops the download and a changed file is refused', async () => {
  const calls = [];
  assert.equal(await downloadMessageFile(host(Buffer.from('text'), 'text/plain', calls), file, () => {}, () => true), null);
  assert.equal(calls.length, 1);
  let size = 4;
  await assert.rejects(downloadMessageFile(async command => ({ mime: 'text/plain', size: size++, offset: command.offset, data: 'dGV4dA==' }), file, () => {}, () => false), /changed/);
});

test('each format gets a page that cannot be broken by its content', () => {
  const show = (mime, text) => messageFileDocument({ name: 'x', mime, bytes: new Uint8Array(Buffer.from(text)) });
  const markdown = show('text/markdown', '# $& </script><script>alert(1)</script>');
  assert.ok(markdown.includes('"# $& \\u003c/script>'));
  assert.ok(show('text/csv', '<b>,1').includes('&lt;b&gt;,1'));
  assert.ok(show('image/png', 'png').includes('src="data:image/png;base64,cG5n"'));
  assert.equal(show('application/pdf', '%PDF'), null);
});
