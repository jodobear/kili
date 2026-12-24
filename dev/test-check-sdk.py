#!/usr/bin/env python3
"""Check SDK and G4 gates with strict fake Cargo/Git. No builds or product runs."""
import json
import io
import os
from pathlib import Path
import subprocess
import shutil
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
PIN = "22872545f7f987000586c97e7a74effe40296c75"
APP = "d489ae15d24b2105c2a550e0883d29b09cf47f07"
SUITES = ['process', 'live_process', 'checkpoint_process', 'publish_process', 'verify_process',
          'schedule_process', 'schedule_storage', 'schedule_run_process',
          'schedule_run_controls', 'serve_process', 'offline_process', 'relay-lib', 'unit', 'deferred_process']

FAKE_GIT = r'''#!/usr/bin/env python3
import os, sys
from pathlib import Path
args = sys.argv[1:]
sdk = os.environ['SDK']
pin = os.environ['PIN']
app = os.environ['APP']
if args == ['-C', sdk, 'rev-parse', '--show-toplevel']:
 print(sdk)
elif args == ['-C', sdk, 'cat-file', '-t', pin]:
 print('commit')
elif args == ['rev-parse', 'HEAD']:
 print(app)
elif args == ['archive', app]:
 sys.stdout.buffer.write(Path(os.environ['APP_TAR']).read_bytes())
elif args == ['-C', sdk, 'archive', pin]:
 sys.stdout.buffer.write(Path(os.environ['SDK_TAR']).read_bytes())
else:
 raise SystemExit('Unexpected Git command: '+repr(args))
'''

FAKE_CARGO = r'''#!/usr/bin/env python3
import hashlib, json, os, stat, sys
from pathlib import Path
args = sys.argv[1:]
mode = os.environ['CASE']
root = Path.cwd()
parent = Path.home()/'.cache/tmp'
if any(os.environ.get(k) != str(parent) for k in ['TMPDIR','TMP','TEMP']):
 raise SystemExit('Temp policy lost')
if os.environ.get('REPLAY') == '1':
 if root == Path(os.environ['SOURCE']): raise SystemExit('Cargo must run in archive')
 expected = 'applecider = { path = "../sdk"' + (', features = ["nip19"]' if os.environ.get('FEATURE') == '1' else '') + ' }'
 if expected not in (root/'Cargo.toml').read_text():
  raise SystemExit('SDK path substitution missing')
if os.environ.get('CARGO_NET_OFFLINE') != 'true' or os.environ.get('RUSTUP_TOOLCHAIN') != '1.100.1':
 raise SystemExit('Offline/toolchain policy lost')
for name, digest in json.loads(os.environ['FIXTURES']).items():
 if hashlib.sha256((root/name).read_bytes()).hexdigest() != digest:
  raise SystemExit('Archive fixture mismatch: '+name)
target = Path(os.environ['CARGO_TARGET_DIR'])
base = ['test', '--locked', '--offline']
if mode == 'custom-target' and os.environ.get('CARGO_BUILD_TARGET') != 'custom-triple':
 raise SystemExit('Lost environment target')
if mode == 'custom-config' and (Path(os.environ['CARGO_HOME'])/'config.toml').read_text() != 'build.target = "custom-triple"':
 raise SystemExit('Lost configured target')
if args == ['pkgid', '--locked', '--offline', 'applecider']:
 label = 'resolution'
elif args == ['metadata', '--locked', '--offline', '--format-version', '1'] and os.environ.get('FEATURE') == '1':
 label = 'metadata'
elif args == ['tree', '--locked', '--offline', '--color', 'never', '--edges', 'normal', '--prefix', 'depth', '--depth', '1']:
 label = 'tree'
elif args == ['build', '--locked', '--offline', '--bin', 'kili', '--target-dir', str(target), '--message-format=json']:
 label = 'build'
elif args == base+['--all-targets', '--', '--test-threads=1']:
 label = 'native'
elif args == base+['--lib']:
 label = 'relay-lib'
elif args == base+['--bin', 'kili']:
 label = 'unit'
elif args == base+['--test', 'deferred_process', '--', '--test-threads=1']:
 label = 'deferred_process'
elif len(args) == 5 and args[:4] == base+['--test'] and args[4] in json.loads(os.environ['SUITES'])[:-3]:
 label = args[4]
elif args == base+['--features', 'g4-acceptance', '--test', 'g4', '--', '--list']:
 label = 'g4-list'
elif args == base+['--features', 'g4-acceptance', '--test', 'g4', '--', '--test-threads=1']:
 label = 'g4'
else:
 raise SystemExit('Unexpected Cargo command: '+repr(args))
with open(os.environ['CALLS'], 'a') as f: f.write(label+'\n')
if mode == label+'-fail': sys.exit(1)
if mode == label+'-empty' and label in ['resolution','tree']: sys.exit(0)
sdk = (root/'../sdk').resolve()
if label == 'resolution':
 if mode == 'ambiguous': raise SystemExit('specification applecider is ambiguous')
 if mode == 'wrong-resolution': sdk = Path('/wrong')
 print(f'path+{sdk.as_uri()}#applecider@0.1.0')
elif label == 'tree':
 app = f'0kili v0.1.0 ({root})'
 if mode == 'wrong-root-path': app = '0kili v0.1.0 (/wrong)'
 if mode == 'wrong-root': app = f'0other v0.1.0 ({root})'
 print(app)
 if mode == 'extra-root': print(app)
 print('1futures v0.3.34')
 if mode == 'wrong-path': sdk = Path('/wrong')
 edge = f'1applecider v0.1.0 ({sdk})'
 if mode == 'wrong-version': edge = f'1applecider v0.2.0 ({sdk})'
 if mode != 'dev-only': print(edge)
 if mode == 'duplicate-sdk': print(edge)
elif label == 'metadata':
 app_id = f'path+{root.as_uri()}#kili@0.1.0'
 sdk_id = f'path+{sdk.as_uri()}#applecider@0.1.0'
 codec = 'registry+https://github.com/rust-lang/crates.io-index#bech32@0.12.0'
 extra = 'registry+https://github.com/rust-lang/crates.io-index#sentinel@1.0.0'
 def edge(name, pkg, kind=None, target=None):
  return dict(name=name,pkg=pkg,dep_kinds=[dict(kind=kind,target=target)])
 def node(id, deps, features=[]):
  return dict(id=id,dependencies=[d['pkg'] for d in deps],deps=deps,features=features)
 resolve = dict(root=app_id,nodes=[node(app_id,[edge('applecider',sdk_id),edge('bech32',codec),edge('sentinel',extra,'dev','cfg(unix)')]),node(sdk_id,[edge('bech32',codec)],['nip19']),node(codec,[],['alloc','default','std']),node(extra,[])])
 packages=[dict(id=app_id,name='kili',manifest_path=str(root/'Cargo.toml'),source=None),dict(id=sdk_id,name='applecider',manifest_path=str(sdk/'Cargo.toml'),source=None),dict(id=codec,name='bech32',source='registry'),dict(id=extra,name='sentinel',source='registry')]
 if mode=='feature-missing': resolve['nodes'][1]['features']=[]
 if mode=='feature-extra': resolve['nodes'][1]['features']=['nip19','unexpected']
 if mode=='feature-duplicate': resolve['nodes'][1]['features']=['nip19','nip19']
 if mode=='metadata-wrong-root': resolve['root']=sdk_id
 if mode=='metadata-wrong-archive': packages[1]['manifest_path']='/wrong/Cargo.toml'
 if mode=='metadata-git-source': packages[1]['source']='git+unexpected'
 if mode=='metadata-dev-sdk': resolve['nodes'][0]['deps'][0]['dep_kinds'][0]['kind']='dev'
 if mode=='metadata-no-codec': resolve['nodes'][1]['deps']=[]
 if mode=='metadata-other-codec': resolve['nodes'][1]['deps'][0]['pkg']=extra
 if mode=='metadata-duplicate-codec': resolve['nodes'][0]['deps'].append(edge('bech32',codec))
 if mode=='metadata-target-sdk': resolve['nodes'][0]['deps'][0]['dep_kinds'][0]['target']='cfg(unix)'
 if mode=='metadata-duplicate-node': resolve['nodes'].append(resolve['nodes'][1])
 if mode=='metadata-duplicate-package': packages.append(packages[1])
 Path(os.environ['GRAPH']).write_text(json.dumps(resolve))
 print(json.dumps(dict(packages=packages,resolve=None if mode=='metadata-no-resolve' else resolve)))
elif label == 'build':
 if not target.is_relative_to(parent) or target.exists() or target == Path(os.environ['CALLER_TARGET']):
  raise SystemExit('Build target must be fresh and private')
 nested = bool(os.environ.get('CARGO_BUILD_TARGET')) or mode == 'custom-config'
 binary = target/('custom-triple/debug/kili' if nested else 'debug/kili')
 binary.parent.mkdir(parents=True)
 binary.write_text('default binary for '+str(root))
 binary.chmod(0o755)
 record = {'reason':'compiler-artifact','target':{'name':'kili','kind':['bin']},
           'profile':{'test':False},'fresh':False,'executable':str(binary)}
 if mode == 'stale-binary': record['fresh'] = True
 if mode == 'missing-binary': binary.unlink()
 if mode == 'no-executable': record['executable'] = None
 if mode == 'outside-artifact': record['executable'] = str(Path(os.environ['CALLER_TARGET'])/'debug/kili')
 if mode == 'script-output': print('invalid build JSON')
 elif mode != 'no-artifact':
  print(json.dumps(record))
  if mode == 'duplicate-artifact': print(json.dumps(record))
else:
 if label in ['native','g4-list','g4']:
  binary = Path(os.environ['CLI_UNDER_TEST'])
  jobs = Path(os.environ['SCHEDULE_TEST_ROOT'])
  if (not binary.is_relative_to(parent) or binary.is_relative_to(target)
      or binary.read_text() != 'default binary for '+str(root)):
   raise SystemExit('Expected protected default CLI copy')
  if not jobs.is_relative_to(parent) or stat.S_IMODE(jobs.stat().st_mode) != 0o700 or list(jobs.iterdir()):
   raise SystemExit('Expected empty private test root')
  # Cargo test can replace package binaries during compilation, including --list.
  for original in target.rglob('kili'):
   original.write_text('overwritten by test compilation')
  if mode == 'overwrite-copy': binary.write_text('tampered copy')
 if label.startswith('g4'):
  n = 0 if mode == label+'-empty' else 46 if mode == label+'-partial' else 47
  for i in range(n):
   name = 'case_'+str(i)
   print(name+': test' if label == 'g4-list' else 'test '+name+' ... ok')
  if label == 'g4':
   filtered = 1 if mode == 'g4-filtered' else 0
   ignored = 1 if mode == 'g4-ignored' else 0
   if mode == 'g4-summary': n = 46
   print(f'test result: ok. {n} passed; 0 failed; {ignored} ignored; 0 measured; {filtered} filtered out; finished in 0.1s')
 else:
  n = 0 if mode == label+'-empty' or (label == 'native' and mode == 'native-ignored-only') else 1
  if label == 'native':
   ignored = 3 if mode in ['native-ignored','native-ignored-only'] else 0
   print(f'test result: ok. {n} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out; finished in 0.1s')
  else:
   print(f'test result: ok. {n} passed; 0 failed;')
'''



def default_archive_bytes(name, data, manifest):
    sdk = ('applecider = { git = "https://github.com/jodobear/rustic-applesauce", '
           'rev = "'+PIN+'", features = ["nip19"] }').encode()
    if sdk not in manifest.splitlines():
        return data
    if name == 'Cargo.toml':
        return b'\n'.join(line.replace(b', features = ["nip19"]', b'')
                          if line == sdk else line for line in data.split(b'\n'))
    if name == 'Cargo.lock':
        sections = data.split(b'[[package]]\n')
        for i, section in enumerate(sections):
            if section.startswith(b'name = "applecider"\n'):
                sections[i] = section.replace(b' "bech32",\n', b'')
        return b'[[package]]\n'.join(sections)
    return data


class ReplayControls(unittest.TestCase):
    def test_default_normalization_preserves_other_lines(self):
        sdk = ('applecider = { git = "https://github.com/jodobear/rustic-applesauce", '
               'rev = "'+PIN+'", features = ["nip19"] }').encode()
        other = b'other = { version = "1", features = ["nip19"] }\n'
        manifest = other + sdk + b'\n# features = ["nip19"]\n'
        expected = other + sdk.replace(b', features = ["nip19"]', b'') + b'\n# features = ["nip19"]\n'
        self.assertEqual(default_archive_bytes('Cargo.toml',manifest,manifest),expected)
        lock = b'[[package]]\nname = "applecider"\ndependencies = [\n "bech32",\n]\n[[package]]\nname = "other"\ndependencies = [\n "bech32",\n]\n'
        self.assertEqual(default_archive_bytes('Cargo.lock',lock,manifest),lock.replace(b' "bech32",\n',b'',1))
        self.assertEqual(default_archive_bytes('Cargo.toml',other,other),other)
        self.assertEqual(default_archive_bytes('Cargo.lock',lock,other),lock)

    def test_each_suite_requires_nonzero_success(self):
        import hashlib
        fixtures = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest()
                    for p in (ROOT/'tests/fixtures').rglob('*') if p.is_file()}
        fixtures['acceptance/g4.rs'] = hashlib.sha256((ROOT/'acceptance/g4.rs').read_bytes()).hexdigest()
        steps = ['resolution', 'tree', *SUITES, 'build', 'g4-list', 'g4']
        cases = {'ok': steps, 'ambiguous': ['resolution']}
        diagnostics = {
            'wrong-resolution': 'Unexpected SDK resolution',
            'resolution-empty': 'Unexpected SDK resolution',
            'tree-empty': 'Unexpected CLI root',
            'wrong-root-path': 'Unexpected CLI root',
            'wrong-root': 'Unexpected CLI root',
            'extra-root': 'Unexpected CLI root',
            'dev-only': 'Unexpected direct SDK',
            'wrong-version': 'Unexpected direct SDK',
            'wrong-path': 'Unexpected direct SDK',
            'duplicate-sdk': 'Unexpected direct SDK',
        }
        for case in diagnostics:
            cases[case] = ['resolution'] if case in ['wrong-resolution','resolution-empty'] else steps[:2]
        for suite in steps:
            for mode in (['empty', 'partial', 'fail'] if suite.startswith('g4') else
                         ['fail'] if suite in ['build', 'resolution', 'tree'] else ['empty', 'fail']):
                cases[suite+'-'+mode] = steps[:steps.index(suite)+1]
        for mode in ['stale-binary','missing-binary','no-executable','outside-artifact',
                     'no-artifact','duplicate-artifact','script-output']:
            cases[mode] = steps[:steps.index('build')+1]
        cases['overwrite-copy'] = steps[:-1]
        for mode in ['filtered', 'ignored', 'summary']:
            cases['g4-'+mode] = steps
        for mode in ['custom-target', 'custom-config']:
            cases[mode] = steps
        parent = Path.home()/'.cache/tmp'
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            work = Path(tmp)
            sdk = work/'sdk'
            sdk.mkdir()
            (sdk/'Cargo.toml').write_text('[package]\nname = "applecider"\n')
            for path, source in [(work/'cargo', FAKE_CARGO), (work/'git', FAKE_GIT)]:
                path.write_text(source)
                path.chmod(0o755)
            with tarfile.open(work/'app.tar', 'w') as archive:
                for path in sorted(ROOT.iterdir()):
                    if path.name not in {'.git', 'target', '__pycache__'}:
                        if path.name in {'Cargo.toml','Cargo.lock'}:
                            data=path.read_bytes()
                            data=default_archive_bytes(path.name,data,(ROOT/'Cargo.toml').read_bytes())
                            member=archive.gettarinfo(path,arcname=path.name);member.size=len(data);archive.addfile(member,io.BytesIO(data))
                        else:
                            archive.add(path, arcname=path.name)
            with tarfile.open(work/'sdk.tar', 'w') as archive:
                archive.add(sdk/'Cargo.toml', arcname='Cargo.toml')
            caller = work/'caller-target'
            sentinel = caller/'debug/kili'
            sentinel.parent.mkdir(parents=True)
            sentinel.write_text('caller artifact, preserve')
            sentinel.chmod(0o755)
            config = work/'config'
            config.mkdir()
            (config/'config.toml').write_text('build.target = "custom-triple"')
            calls = work/'calls'
            env = dict(os.environ, PATH=str(work)+os.pathsep+os.environ['PATH'],
                       CALLS=str(calls), SDK=str(sdk), PIN=PIN, APP=APP,
                       APP_TAR=str(work/'app.tar'), SDK_TAR=str(work/'sdk.tar'),
                       SOURCE=str(ROOT), FIXTURES=json.dumps(fixtures), SUITES=json.dumps(SUITES),
                       CLI_UNDER_TEST='/stale/binary', SCHEDULE_TEST_ROOT='/stale/root',
                       CALLER_TARGET=str(caller), CARGO_TARGET_DIR=str(caller),
                       CARGO_NET_OFFLINE='true', RUSTUP_TOOLCHAIN='1.100.1')
            successes = ['ok','custom-target','custom-config','native-ignored']
            def run(case, command, expected, replay=True, clear_temp=False):
                calls.write_text('')
                current = dict(env, CASE=case, REPLAY='1' if replay else '0')
                current.pop('CARGO_BUILD_TARGET', None)
                if case == 'custom-config': current['CARGO_HOME'] = str(config)
                if case == 'custom-target': current['CARGO_BUILD_TARGET'] = 'custom-triple'
                if clear_temp:
                    for name in ['TMPDIR','TMP','TEMP']: current.pop(name, None)
                result = subprocess.run(command, env=current, capture_output=True, timeout=30)
                self.assertEqual(result.returncode == 0, case in successes, result.stdout+result.stderr)
                self.assertNotIn(b'SDK_NIP19 ',result.stdout)
                if replay and case in successes:
                    labels = [line.split()[1] for line in result.stdout.decode().splitlines()
                              if line.startswith('SDK_SUITE ')]
                    self.assertEqual(labels, SUITES + ['g4'])
                self.assertEqual(calls.read_text().splitlines(), expected)
                if case in diagnostics:
                    self.assertIn(diagnostics[case], result.stderr.decode())
                self.assertEqual(sentinel.read_text(), 'caller artifact, preserve')
            for case, expected in cases.items():
                with self.subTest(replay=case):
                    run(case, [str(ROOT/'dev/check-sdk'), str(sdk), PIN], expected)
            # Fresh CI step has no inherited temp exports or adjacent SDK checkout.
            direct = ['build','g4-list','g4']
            for case in ['ok','custom-target','stale-binary','outside-artifact','build-fail','overwrite-copy']:
                with self.subTest(direct=case):
                    expected = direct if case in successes else direct[:2] if case == 'overwrite-copy' else direct[:1]
                    run(case, [str(ROOT/'dev/check-g4-suite')], expected, replay=False, clear_temp=True)
            for case in ['ok','native-fail','overwrite-copy','native-empty','native-ignored','native-ignored-only']:
                with self.subTest(native=case):
                    expected = ['build','native','g4-list','g4'] if case in ['ok','native-ignored'] else ['build','native']
                    run(case, [str(ROOT/'dev/check-g4')], expected, replay=False, clear_temp=True)
            # Dispatch probes must reach the explicit unexpected-command rejection.
            env.update(CASE='ok', REPLAY='0', TMPDIR=str(parent), TMP=str(parent), TEMP=str(parent))
            for tool in ['cargo','git']:
                result = subprocess.run([str(work/tool), 'unexpected'], env=env, cwd=ROOT,
                                        capture_output=True, timeout=5)
                self.assertNotEqual(result.returncode, 0, result.stdout+result.stderr)
                self.assertIn('Unexpected '+{'cargo':'Cargo','git':'Git'}[tool]+' command', result.stderr.decode())
            # Precisely enabled shape, with the full raw graph retained.
            feature_tar = work/'feature-app.tar'
            with tarfile.open(work/'app.tar') as source, tarfile.open(feature_tar,'w') as archive:
                for member in source:
                    data = source.extractfile(member).read() if member.isfile() else None
                    if member.name == 'Cargo.toml':
                        data = data.replace(('rev = "'+PIN+'" }').encode(), ('rev = "'+PIN+'", features = ["nip19"] }').encode())
                        member.size = len(data)
                    if member.name == 'Cargo.lock':
                        marker = b'name = "applecider"\n'
                        start = data.index(marker)
                        deps = data.index(b'dependencies = [\n',start) + len(b'dependencies = [\n')
                        data = data[:deps] + b' "bech32",\n' + data[deps:]
                        member.size = len(data)
                    archive.addfile(member, io.BytesIO(data) if data is not None else None)
            enabled_steps = ['resolution','tree','metadata',*SUITES,'build','g4-list','g4']
            for case in ['ok','feature-missing','feature-extra','feature-duplicate','metadata-wrong-root',
                         'metadata-wrong-archive','metadata-git-source','metadata-dev-sdk','metadata-no-codec',
                         'metadata-other-codec','metadata-duplicate-codec','metadata-target-sdk',
                         'metadata-duplicate-node','metadata-duplicate-package','metadata-no-resolve','metadata-fail']:
                with self.subTest(enabled=case):
                    calls.write_text('')
                    current = dict(env, CASE=case, REPLAY='1', FEATURE='1', APP_TAR=str(feature_tar), GRAPH=str(work/'graph.json'))
                    result = subprocess.run([str(ROOT/'dev/check-sdk'),str(sdk),PIN],env=current,capture_output=True,timeout=30)
                    self.assertEqual(result.returncode==0,case=='ok',result.stdout+result.stderr)
                    self.assertEqual(calls.read_text().splitlines(),enabled_steps if case=='ok' else enabled_steps[:3])
                    receipts=[line.removeprefix('SDK_NIP19 ') for line in result.stdout.decode().splitlines() if line.startswith('SDK_NIP19 ')]
                    if case=='ok':
                        self.assertEqual(len(receipts),1)
                        self.assertEqual(json.loads(receipts[0]),json.loads((work/'graph.json').read_text()))
                        self.assertTrue(result.stdout.decode().startswith('CLI '+APP+' SDK '+PIN+'\n'))
                    else:
                        self.assertEqual(receipts,[])
            for label, transform in [
                ('extra-features',lambda raw: raw.replace(b'features = ["nip19"]',b'features = ["nip19", "other"]')),
                ('duplicate-features',lambda raw: raw.replace(b'features = ["nip19"]',b'features = ["nip19", "nip19"]')),
                ('wrong-source',lambda raw: raw.replace(b'https://github.com/jodobear/rustic-applesauce',b'https://example.invalid/sdk')),
                ('lock-mismatch',lambda raw: raw.replace(PIN.encode(),b'f'*40))]:
                with self.subTest(feature_input=label):
                    altered=work/(label+'.tar')
                    with tarfile.open(feature_tar) as source,tarfile.open(altered,'w') as archive:
                        for member in source:
                            data=source.extractfile(member).read() if member.isfile() else None
                            selected='Cargo.lock' if label=='lock-mismatch' else 'Cargo.toml'
                            if member.name==selected:
                                original=data;data=transform(data);self.assertNotEqual(data,original);member.size=len(data)
                            archive.addfile(member,io.BytesIO(data) if data is not None else None)
                    calls.write_text('')
                    current=dict(env,CASE='ok',REPLAY='1',FEATURE='1',APP_TAR=str(altered),GRAPH=str(work/'graph.json'))
                    result=subprocess.run([str(ROOT/'dev/check-sdk'),str(sdk),PIN],env=current,capture_output=True,timeout=30)
                    self.assertNotEqual(result.returncode,0,result.stdout+result.stderr)
                    self.assertEqual(calls.read_text(),'')
                    self.assertNotIn(b'SDK_NIP19 ',result.stdout)
            print('20 enabled replay cases; full graph and explicit feature/identity/edge/input refusals checked')

            print(f'{len(cases)} replay + 6 direct + 6 native scenarios; unexpected Cargo/Git rejected')


if __name__ == '__main__':
    unittest.main()
