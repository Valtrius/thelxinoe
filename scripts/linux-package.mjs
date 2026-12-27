// Builds, signs and indexes the desktop app's RPM. Needs rpm-build to build, and
// rpm-sign, createrepo_c and gnupg2 to sign.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export const packageFile = 'thelxinoe.x86_64.rpm';
export const repositoryFile = 'dnf-repository.tar.gz';
/** Matches apps/desktop/linux/thelxinoe.repo. */
export const dnfRepository = 'https://valtrius.github.io/thelxinoe/rpm/';
const publicKey = 'releases/RPM-GPG-KEY-thelxinoe';

const run = (command, args, options = {}) =>
  execFileSync(command, args, { stdio: 'inherit', ...options });
function temporary(work) {
  const directory = mkdtempSync(join(tmpdir(), 'thelxinoe-rpm-'));
  try {
    return work(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

/** Packages a built desktop binary as `directory`/thelxinoe.x86_64.rpm. */
export function buildPackage(version, binary, directory) {
  temporary((work) => {
    const definitions = {
      _topdir: work,
      _sourcedir: resolve('apps/desktop/linux'),
      root: resolve('.'),
      app_version: version,
      app_binary: resolve(binary),
    };
    run('rpmbuild', [
      '-bb',
      '--quiet',
      ...Object.entries(definitions).flatMap(([name, value]) => [
        '--define',
        `${name} ${value}`,
      ]),
      'apps/desktop/linux/thelxinoe.spec',
    ]);
    mkdirSync(directory, { recursive: true });
    copyFileSync(
      join(work, 'RPMS/x86_64', `thelxinoe-${version}-1.x86_64.rpm`),
      join(directory, packageFile),
    );
  });
}

/** Runs `work` with a keyring that holds only `secretKey`. */
function withKey(secretKey, work) {
  temporary((home) => {
    const env = { ...process.env, GNUPGHOME: home };
    // The tools need the imported key, never the secret itself.
    delete env.RPM_SIGNING_PRIVATE_KEY;
    try {
      run('gpg', ['--batch', '--quiet', '--import'], {
        env,
        input: secretKey,
        stdio: ['pipe', 'inherit', 'inherit'],
      });
      const [, fingerprint] = execFileSync(
        'gpg',
        ['--batch', '--with-colons', '--list-secret-keys'],
        { env, encoding: 'utf8' },
      ).match(/^fpr:+([0-9A-F]+):$/m);
      work(env, fingerprint);
    } finally {
      run('gpgconf', ['--kill', 'all'], { env });
    }
  });
}

export function signPackage(directory, secretKey) {
  withKey(secretKey, (env, fingerprint) =>
    run(
      'rpmsign',
      [
        '--resign',
        '--define',
        `_gpg_name ${fingerprint}`,
        join(directory, packageFile),
      ],
      { env },
    ),
  );
}

/** Archives the signed index of a dnf repository whose package downloads from `url`. */
export function indexPackage(directory, url, secretKey) {
  temporary((work) => {
    mkdirSync(join(work, 'packages'));
    copyFileSync(
      join(directory, packageFile),
      join(work, 'packages', packageFile),
    );
    run('createrepo_c', [
      '--quiet',
      '--baseurl',
      url,
      '--outputdir',
      work,
      join(work, 'packages'),
    ]);
    withKey(secretKey, (env, fingerprint) =>
      run(
        'gpg',
        [
          '--batch',
          '--local-user',
          fingerprint,
          '--armor',
          '--detach-sign',
          join(work, 'repodata/repomd.xml'),
        ],
        { env },
      ),
    );
    run('tar', [
      '-czf',
      join(directory, repositoryFile),
      '-C',
      work,
      'repodata',
    ]);
  });
}

/** Fails unless `trusted` signed both the package and its index. */
export function verifyPackage(directory, trusted = publicKey) {
  temporary((work) => {
    const database = ['--dbpath', join(work, 'rpmdb')];
    run('rpmkeys', [...database, '--import', trusted]);
    run('rpmkeys', [
      ...database,
      '--define',
      '_pkgverify_level all',
      '--checksig',
      join(directory, packageFile),
    ]);
    const keyring = join(work, 'trusted.gpg');
    run('gpg', ['--batch', '--yes', '--output', keyring, '--dearmor', trusted]);
    run('tar', ['-xzf', join(directory, repositoryFile), '-C', work]);
    const index = join(work, 'repodata/repomd.xml');
    run('gpgv', ['--keyring', keyring, `${index}.asc`, index]);
  });
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, directory, ...args] = process.argv.slice(2);
  if (command === 'build' && args.length === 2)
    buildPackage(args[0], args[1], directory);
  else if (command === 'sign' && args.length === 1) {
    const secretKey = process.env.RPM_SIGNING_PRIVATE_KEY;
    if (!secretKey) throw Error('Missing RPM_SIGNING_PRIVATE_KEY');
    signPackage(directory, secretKey);
    indexPackage(directory, args[0], secretKey);
    verifyPackage(directory);
  } else
    throw Error(
      'Usage: linux-package.mjs build DIR VERSION BINARY | sign DIR PACKAGE_URL',
    );
}
