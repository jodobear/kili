#!/usr/bin/env python3
"""Exercise all SDK replay suite gates with a fake Cargo, without building SDK."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
PIN = "b2f71b8a948208599e9f2e0fbb74ab01863a9941"

class ReplayControls(unittest.TestCase):
    def test_each_suite_requires_nonzero_success(self):
        with tempfile.TemporaryDirectory(dir=Path.home()/".cache/tmp") as tmp:
            work = Path(tmp)
            cargo = work/"cargo"
            cargo.write_text('''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
if sys.argv[1] == 'metadata':
 print(json.dumps({'packages':[{'name':'applecider','manifest_path':str(Path('../sdk/Cargo.toml').resolve())}]}))
else:
 suite='unit' if '--bin' in sys.argv else sys.argv[sys.argv.index('--test')+1]
 with open(os.environ['CALLS'],'a') as f: f.write(suite+'\\n')
 mode=os.environ['CASE']
 if mode == suite+'-fail': sys.exit(1)
 n=0 if mode == suite+'-empty' else 1
 print(f'test result: ok. {n} passed; 0 failed;')
''')
            cargo.chmod(0o755)
            for case in ['ok','process-empty','live_process-empty','process-fail','live_process-fail','publish_process-empty','publish_process-fail','verify_process-empty','verify_process-fail','schedule_process-empty','schedule_process-fail','schedule_storage-empty','schedule_storage-fail','unit-empty','unit-fail']:
                with self.subTest(case=case):
                    calls=work/"calls"
                    calls.write_text('')
                    env=dict(os.environ,PATH=str(work)+os.pathsep+os.environ['PATH'],CASE=case,CALLS=str(calls))
                    result=subprocess.run([str(ROOT/'dev/check-sdk'),str(ROOT.parent/'rustic-applesauce'),PIN],env=env,capture_output=True,timeout=30)
                    self.assertEqual(result.returncode==0,case=='ok',result.stdout+result.stderr)
                    self.assertEqual(calls.read_text().splitlines(), ['process'] if case.startswith('process-') else ['process','live_process'] if case.startswith('live_process-') else ['process','live_process','publish_process'] if case.startswith('publish_process-') else ['process','live_process','publish_process','verify_process'] if case.startswith('verify_process-') else ['process','live_process','publish_process','verify_process','schedule_process'] if case.startswith('schedule_process-') else ['process','live_process','publish_process','verify_process','schedule_process','schedule_storage'] if case.startswith('schedule_storage-') else ['process','live_process','publish_process','verify_process','schedule_process','schedule_storage','unit'])

if __name__ == '__main__':
    unittest.main()
