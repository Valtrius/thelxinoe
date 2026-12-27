// Updates the packaged desktop app through PackageKit, from a repository signed with a
// disposable key. It installs packages, so scripts/ci.mjs runs it as root in the
// container of Containerfile.linux.
// Usage: test-linux.mjs APP_BINARY TEST_BINARY
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import {
  buildPackage,
  indexPackage,
  packageFile,
  repositoryFile,
  signPackage,
  verifyPackage,
} from '../linux-package.mjs';

const [application, tests] = process.argv.slice(2);
if (!tests) throw Error('Usage: test-linux.mjs APP_BINARY TEST_BINARY');
// PackageKit's service does not see the caller's /tmp.
const root = mkdtempSync('/var/lib/thelxinoe-updates-');
const repositoryConfig = '/etc/yum.repos.d/thelxinoe.repo';
const run = (command, args) =>
  execFileSync(command, args, { stdio: 'inherit' });
const installed = () =>
  execFileSync('rpm', ['-q', '--queryformat', '%{VERSION}', 'thelxinoe'], {
    encoding: 'utf8',
  });
function key(name) {
  const home = join(root, name);
  mkdirSync(home, { mode: 0o700 });
  const gpg = (...args) =>
    execFileSync('gpg', ['--homedir', home, '--batch', '--quiet', ...args], {
      encoding: 'utf8',
    });
  gpg('--passphrase', '', '--quick-gen-key', name, 'rsa4096', 'sign', 'never');
  const file = join(root, `${name}.pub`);
  writeFileSync(file, gpg('--armor', '--export'));
  return { file, secret: gpg('--armor', '--export-secret-keys') };
}
/** Offers `version`, with its package and the repository index each signed by a key. */
function publish(version, packageKey, indexKey) {
  const directory = join(root, version);
  buildPackage(version, application, directory);
  signPackage(directory, packageKey.secret);
  indexPackage(directory, `file://${directory}/`, indexKey.secret);
  if (packageKey === indexKey) verifyPackage(directory, packageKey.file);
  const site = join(root, 'rpm');
  rmSync(site, { recursive: true, force: true });
  mkdirSync(site);
  run('tar', ['-xzf', join(directory, repositoryFile), '-C', site]);
}
/** Lets the desktop app's own update code install `version`. */
function update(version) {
  const { status } = spawnSync(
    tests,
    [
      '--ignored',
      '--exact',
      '--nocapture',
      'updates::platform::tests::updates_the_installed_package',
    ],
    {
      stdio: 'inherit',
      env: { ...process.env, THELXINOE_TEST_UPDATE: version },
    },
  );
  return status === 0;
}

const trusted = key('trusted');
const other = key('other');
try {
  publish('1.0.0', trusted, trusted);
  run('dnf', ['-y', 'install', join(root, '1.0.0', packageFile)]);
  assert.equal(installed(), '1.0.0');
  const shipped = readFileSync(repositoryConfig, 'utf8');
  const local = shipped
    .replace(/^baseurl=.*$/m, `baseurl=file://${root}/rpm/`)
    .replace(/^gpgkey=.*$/m, `gpgkey=file://${trusted.file}`)
    .replace(/^metadata_expire=.*$/m, 'metadata_expire=0');
  assert.notEqual(local, shipped);
  writeFileSync(repositoryConfig, local);

  publish('1.0.1', trusted, trusted);
  assert.ok(update('1.0.1'), 'a signed update installs');
  assert.equal(installed(), '1.0.1');
  assert.equal(
    readFileSync(repositoryConfig, 'utf8'),
    local,
    'an update keeps the edited repository settings',
  );

  publish('1.0.2', other, trusted);
  assert.ok(!update('1.0.2'), 'a package signed by another key is refused');
  publish('1.0.3', trusted, other);
  assert.ok(!update('1.0.3'), 'an index signed by another key is refused');
  assert.equal(installed(), '1.0.1');

  publish('1.0.4', trusted, trusted);
  assert.ok(update('1.0.4'), 'updates resume after refused ones');
  assert.equal(installed(), '1.0.4');
  console.log('Packaged desktop updates verified');
} finally {
  rmSync(root, { recursive: true, force: true });
}
