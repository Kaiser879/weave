#!/usr/bin/env python3
"""Run the local release gate and retain actual command output and versions."""
import argparse
from datetime import datetime,timezone
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile

ROOT=Path(__file__).resolve().parents[1]

def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--captures-python',help='Python environment with capture-requirements.txt installed')
    args=parser.parse_args()
    commands=[['rustc','--version'],['cargo','fmt','--check'],['cargo','clippy','--locked','--all-targets','--','-D','warnings'],['cargo','test','--locked','--','--include-ignored'],['cargo','build','--release','--locked'],[sys.executable,'scripts/verify_release.py','--binary','target/release/weave'],[sys.executable,'scripts/verify_api.py','--binary','target/release/weave'],[sys.executable,'scripts/verify_attention.py','--binary','target/release/weave'],[sys.executable,'scripts/verify_popups.py','--binary','target/release/weave'],[sys.executable,'scripts/verify_recovery.py','target/release/weave']]
    if args.captures_python:
        commands.append([args.captures_python,'scripts/verify_keybindings.py','--binary','target/release/weave'])
        commands.append([args.captures_python,'scripts/verify_history.py','--binary','target/release/weave'])
        for options in [[],['--ssh']]:commands.append([args.captures_python,'scripts/verify_terminal.py','--binary','target/release/weave',*options])
    commands.append([sys.executable,'scripts/benchmark.py'])
    output = ROOT/'target/verification'
    output.mkdir(parents=True, exist_ok=True)
    with (output/'release-verification.txt').open('w') as log:
        def record(text):
            print(text,flush=True);log.write(text+'\n');log.flush()
        record('Started '+datetime.now(timezone.utc).isoformat())
        record(platform.platform())
        for command in commands:
            record('\n$ '+' '.join(command))
            result=subprocess.run(command,cwd=ROOT,capture_output=True,text=True,timeout=120)
            record(result.stdout.rstrip())
            if result.stderr:record(result.stderr.rstrip())
            if result.returncode:
                record(f'FAIL exit={result.returncode}');return result.returncode
            record('PASS')
        with tempfile.TemporaryDirectory(prefix='weave-install-') as directory:
            record('\n$ PREFIX=<temporary-directory> scripts/install.sh')
            result=subprocess.run(['scripts/install.sh'],cwd=ROOT,env={**os.environ,'PREFIX':directory},capture_output=True,text=True,timeout=120)
            record(result.stdout.rstrip());record(result.stderr.rstrip())
            if result.returncode:return result.returncode
            version=subprocess.check_output([str(Path(directory)/'bin/weave'),'--version'],text=True)
            record(version.strip());record('PASS isolated fresh-prefix installation')
            unit=(ROOT/'packaging/weave.service').read_text().replace('%h/.local/bin/weave',str(ROOT/'target/release/weave'))
            unit_path=Path(directory)/'weave.service';unit_path.write_text(unit)
            result=subprocess.run(['systemd-analyze','--user','verify',str(unit_path)],capture_output=True,text=True,timeout=10)
            record(result.stdout.rstrip());record(result.stderr.rstrip())
            if result.returncode:return result.returncode
            record('PASS user-service unit syntax (service was not enabled)')
        record('\nVERIFIED local release gate. Does not test final logout on a separate host or change host services or login policy.')
    return 0

if __name__=='__main__':raise SystemExit(main())
