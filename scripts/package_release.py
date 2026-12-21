#!/usr/bin/env python3
"""Package an already-tested native binary, with an independently usable digest."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--tag', required=True)
    p.add_argument('--target', choices=['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu'], required=True)
    p.add_argument('--binary', required=True, type=Path)
    p.add_argument('--output', default='dist', type=Path)
    a = p.parse_args()
    if not re.fullmatch(r'v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?', a.tag):
        p.error('expected a semver tag such as v0.1.0')
    root = Path(__file__).resolve().parents[1]
    version = tomllib.loads((root / 'Cargo.toml').read_text())['package']['version']
    if a.tag != f'v{version}':
        p.error('tag must exactly match Cargo.toml version')
    if subprocess.check_output([str(a.binary.resolve()), '--version'], text=True).strip() != f'weave {version}':
        p.error('binary version does not match manifest')
    package = f'weave-{a.tag}-{a.target}'
    a.output.mkdir(parents=True, exist_ok=True)
    archive = a.output / f'{package}.tar.gz'
    with tempfile.TemporaryDirectory(prefix='weave-package-') as tmp:
        stage = Path(tmp) / package
        (stage / 'bin').mkdir(parents=True)
        shutil.copy2(a.binary, stage / 'bin/weave')
        (stage / 'bin/weave').chmod(0o755)
        for name in ['README.md', 'docs/limits.md', 'docs/development.md', 'docs/releases.md', 'packaging/weave.service']:
            dest = stage / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(root / name, dest)
        with tarfile.open(archive, 'w:gz') as tar:
            tar.add(stage, arcname=package)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_suffix(archive.suffix + '.sha256').write_text(f'{digest}  {archive.name}\n')
    print(archive)


if __name__ == '__main__':
    main()
