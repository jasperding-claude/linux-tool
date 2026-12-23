// Prints the licences of everything that ends up in a release.
// Fails if a dependency has a licence that is not known to allow this.
//
// Usage: node packaging/licenses.mjs <cargo package> <target> [--ui]
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ALLOWED = new Set([
  '0BSD', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'CDLA-Permissive-2.0',
  'ISC', 'MIT', 'MIT-0', 'Unicode-3.0', 'Unlicense', 'Zlib',
  // Allows use in larger works if its own source stays available, which crates.io provides.
  'MPL-2.0',
]);

/** Evaluates an SPDX expression, including the old form with a slash. */
export function isAllowed(expression) {
  const tokens = expression?.replaceAll('/', ' OR ').match(/\(|\)|[^\s()]+/g) ?? [];
  let valid = true;
  const either = () => {
    let result = both();
    while (tokens[0] === 'OR') { tokens.shift(); result = both() || result; }
    return result;
  };
  const both = () => {
    let result = one();
    while (tokens[0] === 'AND') { tokens.shift(); result = one() && result; }
    return result;
  };
  const one = () => {
    const token = tokens.shift();
    if (!token) valid = false;
    if (token === '(') {
      const result = either();
      return tokens.shift() === ')' && result;
    }
    // Exceptions only give additional permissions.
    if (tokens[0] === 'WITH') tokens.splice(0, 2);
    return ALLOWED.has(token);
  };
  return either() && valid && tokens.length === 0;
}

function licenceFiles(directory) {
  return readdirSync(directory, { withFileTypes: true })
    .filter((entry) => entry.isFile() && /^(licen[cs]e|copying|notice|copyright|unlicense)/i.test(entry.name))
    .map((entry) => entry.name).sort()
    .map((name) => readFileSync(join(directory, name), 'utf8').replaceAll('\r\n', '\n').trim());
}

/** Packages linked into the program. Build scripts and procedural macros stay behind. */
export function linkedPackages({ packages, resolve, workspace_members: members }, root) {
  const byId = new Map(packages.map((item) => [item.id, item]));
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));
  const seen = new Set();
  const visit = (id) => {
    if (seen.has(id) || byId.get(id).targets.some((target) => target.kind.includes('proc-macro'))) return;
    seen.add(id);
    nodes.get(id).deps.filter((dep) => dep.dep_kinds.some(({ kind }) => kind === null)).forEach((dep) => visit(dep.pkg));
  };
  visit(packages.find((item) => item.name === root && members.includes(item.id)).id);
  return [...seen].filter((id) => !members.includes(id)).map((id) => byId.get(id));
}

export function render(items) {
  const refused = items.filter((item) => !isAllowed(item.license));
  if (refused.length) {
    throw new Error('Licence not allowed:\n' + refused.map((item) => `  ${item.name} ${item.version}: ${item.license}`).join('\n'));
  }
  const texts = new Map();
  const lines = items.map((item) => {
    const numbers = item.texts.map((text) => {
      if (!texts.has(text)) texts.set(text, texts.size + 1);
      return `[${texts.get(text)}]`;
    });
    const by = item.authors?.length ? `, by ${item.authors.join(', ')}` : '';
    return `${item.name} ${item.version} (${item.license})${by}\n    ${item.url ?? ''} ${numbers.join(' ') || '(no licence file in the package)'}`.trimEnd();
  });
  return [
    'This software contains the following components. The numbers refer to the texts below.',
    '', ...lines,
    ...[...texts].flatMap(([text, number]) => ['', '='.repeat(80), `[${number}]`, '', text]), '',
  ].join('\n');
}

function main([root, target, option]) {
  if (!root || !target || (option && option !== '--ui')) throw new Error('Usage: licenses.mjs <package> <target> [--ui]');
  const top = join(dirname(fileURLToPath(import.meta.url)), '..');
  const metadata = JSON.parse(execFileSync(
    'cargo', ['metadata', '--locked', '--format-version', '1', '--filter-platform', target],
    { cwd: top, maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] },
  ));
  const items = linkedPackages(metadata, root).map((item) => ({
    name: item.name, version: item.version, license: item.license, authors: item.authors,
    url: item.repository ?? `https://crates.io/crates/${item.name}`, texts: licenceFiles(dirname(item.manifest_path)),
  }));
  if (option) {
    const lock = JSON.parse(readFileSync(join(top, 'ui/package-lock.json'), 'utf8'));
    for (const [path, item] of Object.entries(lock.packages)) {
      if (!path || item.dev || item.optional) continue;
      const name = path.split('node_modules/').pop();
      items.push({
        name, version: item.version, license: item.license, url: `https://www.npmjs.com/package/${name}`,
        texts: licenceFiles(join(top, 'ui', path)),
      });
    }
  }
  const runtime = JSON.parse(readFileSync(join(top, 'packaging/runtime-licenses.json'), 'utf8'));
  items.push(...runtime.filter((item) => !item.target || target.includes(item.target)));
  items.sort((a, b) => a.name.localeCompare(b.name, 'en') || a.version.localeCompare(b.version, 'en'));
  process.stdout.write(render(items));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
