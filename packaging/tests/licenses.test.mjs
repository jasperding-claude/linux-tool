import assert from 'node:assert/strict';
import test from 'node:test';
import { isAllowed, linkedPackages, render } from '../licenses.mjs';

test('understands licence expressions', () => {
  for (const text of ['MIT', 'MIT/Apache-2.0', 'GPL-3.0-only OR MIT', 'Apache-2.0 WITH LLVM-exception',
    '(MIT OR GPL-3.0-only) AND Unicode-3.0', 'MIT AND (ISC AND BSD-3-Clause)', 'GPL-2.0-only WITH x OR MIT']) {
    assert.equal(isAllowed(text), true, text);
  }
  for (const text of [undefined, null, '', 'GPL-3.0-only', 'MIT AND GPL-3.0-only', 'MIT OR', 'MIT ISC', '(MIT',
    'GPL-3.0-only AND (MIT OR ISC)', 'MIT)', 'GPL-3.0-only WITH LLVM-exception', 'LicenseRef-MIT']) {
    assert.equal(isAllowed(text), false, String(text));
  }
});

test('refuses the whole release because of one package', () => {
  const item = { version: '1', texts: [] };
  assert.throws(
    () => render([{ ...item, name: 'good', license: 'MIT' }, { ...item, name: 'bad', license: 'GPL-3.0-only' }]),
    /bad 1: GPL-3.0-only$/,
  );
});

test('prints equal texts once', () => {
  const text = render(['a', 'b'].map((name) => ({ name, version: '1', license: 'MIT', url: 'u', texts: ['same'] })));
  assert.match(text, /a 1 \(MIT\)\n {4}u \[1\]\nb 1 \(MIT\)\n {4}u \[1\]/);
  assert.equal(text.split('same').length, 2);
});

test('follows only what is linked into the program', () => {
  const item = (name, kind = 'lib') => ({ id: name, name, targets: [{ kind: [kind] }] });
  const dep = (pkg, kind = null) => ({ pkg, dep_kinds: [{ kind }] });
  const metadata = {
    workspace_members: ['app', 'own'],
    packages: [item('app'), item('own'), item('lib'), item('deep'), item('macro', 'proc-macro'), item('syn'),
      item('build'), item('dev'), item('unused')],
    resolve: { nodes: [
      { id: 'app', deps: [dep('own'), dep('macro'), dep('build', 'build'), dep('dev', 'dev')] },
      { id: 'own', deps: [dep('lib')] }, { id: 'lib', deps: [dep('deep')] }, { id: 'deep', deps: [] },
      { id: 'macro', deps: [dep('syn')] }, { id: 'syn', deps: [] }, { id: 'build', deps: [] },
      { id: 'dev', deps: [] }, { id: 'unused', deps: [] },
    ] },
  };
  assert.deepEqual(linkedPackages(metadata, 'app').map((found) => found.name), ['lib', 'deep']);
});
