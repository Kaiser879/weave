#!/usr/bin/env python3
"""Exercise the real binary archive offline; no fabricated network responses."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--archive', type=Path, required=True)
    p.add_argument('--tag', required=True)
    a = p.parse_args()
    archive = a.archive.resolve()
    script = Path(__file__).resolve().parents[1] / 'install.sh'
    count = 0
    with tempfile.TemporaryDirectory(prefix='weave-installer-test-') as tmp:
        root = Path(tmp)
        prefix = root / 'prefix with spaces'
        env = {**os.environ, 'PREFIX': str(prefix)}
        env.pop('WEAVE_VERSION', None)

        def run(*args, ok=True):
            result = subprocess.run(['sh', str(script), *args], env=env, capture_output=True, text=True, timeout=30)
            assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
            return result

        def check(value, label):
            nonlocal count
            assert value, label
            count += 1
            print('PASS', label, flush=True)

        run('--help')
        check(not prefix.exists(), 'help has no installation side effects')
        run('--prefix', ok=False)
        check(not prefix.exists(), 'missing argument rejected')
        run('--prefix', 'relative', ok=False)
        check(not prefix.exists(), 'relative prefix rejected')
        run('--version', '../bad', '--archive', str(archive), ok=False)
        check(not prefix.exists(), 'unsafe version rejected')
        run('--archive', str(archive), ok=False)
        check(not prefix.exists(), 'offline archive requires explicit version')

        options = ['--version', a.tag, '--archive', str(archive)]
        run(*options)
        binary = prefix / 'bin/weave'
        expected = f'weave {a.tag.removeprefix("v")}'
        check(subprocess.check_output([str(binary), '--version'], text=True).strip() == expected,
              'real binary installs and runs with PREFIX containing spaces')
        check(all((prefix / f'share/doc/weave/{name}').is_file() for name in
                  ['README.md', 'docs/limits.md', 'docs/development.md', 'docs/releases.md']), 'all documentation is installed')
        check((prefix / 'share/weave/weave.service').is_file(), 'optional service is provided, not enabled')
        check(not list((prefix / 'bin').glob('.weave.*')), 'successful install removes staging files')
        first_inode = binary.stat().st_ino
        run(*options)
        check(binary.stat().st_ino != first_inode, 'reinstall atomically replaces the binary')
        before = hashlib.sha256(binary.read_bytes()).hexdigest()

        corrupt = root / archive.name
        shutil.copy2(archive, corrupt)
        shutil.copy2(str(archive) + '.sha256', str(corrupt) + '.sha256')
        with corrupt.open('ab') as f:
            f.write(b'corrupt-test-payload')
        result = run('--version', a.tag, '--archive', str(corrupt), ok=False)
        check('checksum mismatch' in result.stderr and hashlib.sha256(binary.read_bytes()).hexdigest() == before,
              'checksum mismatch leaves existing installation unchanged')
        Path(str(corrupt) + '.sha256').write_text('not-a-digest\n')
        run('--version', a.tag, '--archive', str(corrupt), ok=False)
        check(hashlib.sha256(binary.read_bytes()).hexdigest() == before, 'malformed checksum is rejected')
        Path(str(corrupt) + '.sha256').unlink()
        run('--version', a.tag, '--archive', str(corrupt), ok=False)
        check(hashlib.sha256(binary.read_bytes()).hexdigest() == before, 'missing checksum is rejected')

        # Real tar fixture deliberately omits docs: a digest alone is not enough.
        package = archive.name.removesuffix('.tar.gz')
        with tarfile.open(archive) as source, tarfile.open(corrupt, 'w:gz') as dest:
            member = source.getmember(f'{package}/bin/weave')
            dest.addfile(member, source.extractfile(member))
        digest = hashlib.sha256(corrupt.read_bytes()).hexdigest()
        Path(str(corrupt) + '.sha256').write_text(f'{digest}  {corrupt.name}\n')
        run('--version', a.tag, '--archive', str(corrupt), ok=False)
        check(hashlib.sha256(binary.read_bytes()).hexdigest() == before, 'incomplete archive is rejected before installation')

        directory_prefix = root / 'directory-destination'
        destination = directory_prefix / 'bin/weave'
        destination.mkdir(parents=True)
        run(*options, '--prefix', str(directory_prefix), ok=False)
        check(destination.is_dir() and not list(destination.iterdir()) and
              not list(destination.parent.glob('.weave.*')),
              'directory destination is rejected and staging files are cleaned')

        symlink_prefix = root / 'symlink-destination'
        (symlink_prefix / 'bin').mkdir(parents=True)
        link_target = root / 'do-not-overwrite'
        link_target.write_text('preserve this file')
        link = symlink_prefix / 'bin/weave'
        link.symlink_to(link_target)
        run(*options, '--prefix', str(symlink_prefix))
        check(not link.is_symlink() and link_target.read_text() == 'preserve this file' and
              subprocess.check_output([str(link), '--version'], text=True).strip() == expected,
              'symlink is replaced without modifying its target')

        alternate = root / 'explicit-prefix'
        run(*options, '--prefix', str(alternate))
        check(subprocess.check_output([str(alternate / 'bin/weave'), '--version'], text=True).strip() == expected,
              '--prefix overrides PREFIX')
    print(f'VERIFIED {count} installer checks')


if __name__ == '__main__':
    main()
