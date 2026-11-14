#!/usr/bin/env python3
"""Probe regressions with fake Cargo/libtest and real inherited descendants."""

import contextlib
import importlib.util
import inspect
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

# Upper bound for fixtures to come up and publish files. Python start-up alone can take
# many seconds on a host loaded far beyond its CPU count; a hang still fails here.
READY_TIMEOUT = 60
# Shared process/sample capture budget (seconds; the probe allows up to 7.99) for tests
# that expect their commands to finish inside it, so loaded start-up cannot expire it.
LOADED_CAPTURE_BUDGET = 6


def publish(path, text):
    """Write `path` atomically so a concurrent reader never sees a partial file.

    Self-contained and brace-free on purpose: its source is spliced verbatim (see
    PUBLISH) into fixture programs, including f-strings, that run in another interpreter.
    """
    import os
    import pathlib
    path = pathlib.Path(path)
    tmp = path.with_name('.' + path.name + '.tmp')
    tmp.write_text(text)
    os.replace(tmp, path)


# Fixture programs are source strings run by a separate interpreter; they embed the
# same function rather than a second copy of it.
PUBLISH = inspect.getsource(publish)

spec = importlib.util.spec_from_file_location("log_follow_probe", Path(__file__).with_name("log-follow-probe.py"))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


@unittest.skipUnless(sys.platform in ("darwin", "linux"), "POSIX sessions required")
class ProbeTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.probe = runner.Probe(self.root, 60)
        self.addCleanup(self.probe.cleanup)

    def wait_for(self, ready, what, timeout=READY_TIMEOUT):
        """Poll `ready()` until it returns something truthy; fail, naming `what`, on timeout."""
        deadline = time.monotonic() + timeout
        while True:
            value = ready()
            if value:
                return value
            if time.monotonic() >= deadline:
                self.fail(f'timed out after {timeout}s waiting for {what}')
            time.sleep(0.01)

    def wait_for_pid(self, pidfile):
        """Wait for a pidfile that exists *and* holds a complete pid, and return the pid."""
        def pid():
            try:
                return int(pidfile.read_text())
            except (FileNotFoundError, ValueError):
                return None
        return self.wait_for(pid, f'{pidfile.name} to hold a pid')

    def binary(self, name, code):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"#!{sys.executable}\n" + code)
        path.chmod(0o755)
        return path

    def fake_test(self, name="test", status=0, passed=1, diagnostics=True):
        events = '\n'.join(f'{phase} at 1ms: Ok((1ms, Ok("record")))' for phase in runner.PHASES)
        return self.binary(name, f"""import sys
if '--list' in sys.argv:
    print({(runner.TEST + ': test')!r})
else:
    print({(events + chr(10) + events if diagnostics else '')!r}, file=sys.stderr)
    print('test result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')
    sys.exit({status})
""")

    def test_build_selects_separate_feature_artifacts(self):
        for feature in ('default', 'mcp'):
            test = self.fake_test(f'build/{feature}/cli_test')
            cli = self.binary(f'build/{feature}/gwi', 'pass\n')
            artifacts = [
                {'reason': 'compiler-artifact', 'target': {'name': name, 'kind': [kind]},
                 'profile': {'test': kind == 'test'}, 'executable': str(binary)}
                for name, kind, binary in [('cli_test', 'test', test), ('gwi', 'bin', cli)]
            ]
            cargo = self.binary('cargo', f"print({chr(10).join(map(json.dumps, artifacts))!r})\n")
            with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
                binaries = runner.build(self.probe, feature, 10)
            self.assertEqual(binaries, {'cli_test': test, 'gwi': cli})
            command = self.probe.runs[-2].record['command']
            self.assertIn(str(self.root / 'build' / feature), command)
            self.assertEqual('--features' in command, feature == 'mcp')
            self.assertTrue(cargo.exists())

    def test_missing_exact_listing_fails(self):
        test = self.fake_test('build/default/cli_test')
        test.write_text(test.read_text().replace(runner.TEST + ': test', 'other: test'))
        cli = self.binary('build/default/gwi', 'pass\n')
        artifacts = [
            {'reason': 'compiler-artifact', 'target': {'name': name, 'kind': [kind]},
             'profile': {'test': kind == 'test'}, 'executable': str(binary)}
            for name, kind, binary in [('cli_test', 'test', test), ('gwi', 'bin', cli)]
        ]
        self.binary('cargo', f"print({chr(10).join(map(json.dumps, artifacts))!r})\n")
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with self.assertRaisesRegex(RuntimeError, 'Missing exact test'):
                runner.build(self.probe, 'default', 10)

    def test_full_harness_command_and_timeout_retention(self):
        test = self.fake_test()
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1',
                                 '--workload', 'harness', '--concurrency', '1'])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test}, args,
                                           {'repetitions': []}))
        workloads = [r for r in self.probe.runs if r.record['role'] == 'harness']
        self.assertTrue(workloads)
        self.assertIn('--skip', workloads[0].record['command'])
        self.assertIn(runner.TEST, workloads[0].record['command'])
        test = self.binary('hung-test', 'import time\ntime.sleep(60)\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--run-timeout', '0.1'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(runner.measure(self.probe, 'mcp', {'cli_test': test}, args, summary))
        self.assertEqual(summary['repetitions'][0]['outcome'], 'timeout')
        self.assertTrue((self.root / 'mcp-run-1/command.json').exists())

    def test_missing_artifacts_and_wrong_directory_fail(self):
        for index, artifacts in enumerate(([], [{
            'reason': 'compiler-artifact', 'target': {'name': 'cli_test', 'kind': ['test']},
            'profile': {'test': True}, 'executable': str(self.fake_test())
        }])):
            self.binary('cargo', f"print({chr(10).join(map(json.dumps, artifacts))!r})\n")
            with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
                with self.assertRaisesRegex(RuntimeError, 'Missing|Invalid'):
                    runner.build(self.probe, f'case{index}', 10)

    def test_failure_is_retained_and_never_masked_by_later_pass(self):
        test = self.fake_test(status=7)
        args = runner.arguments(['--output', str(self.root), '--repetitions', '2'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(runner.measure(self.probe, 'default', {'cli_test': test}, args, summary))
        self.assertEqual([e['returncode'] for e in summary['repetitions']], [7, 7])
        self.assertEqual([e['invocation'] for e in summary['repetitions']], ['first-focused', 'subsequent-focused'])
        self.assertEqual(len(summary['repetitions'][0]['phases']), 6)
        self.assertIn('record', (self.root / 'default-run-1/stderr.log').read_text())
        # A later passing feature cannot erase the earlier failed feature result.
        test = self.fake_test('passing')
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'mcp', {'cli_test': test}, args, summary))
        self.assertEqual(summary['repetitions'][0]['returncode'], 7)

    def test_zero_selection_and_missing_diagnostics_fail(self):
        for index, kwargs in enumerate(({'passed': 0}, {'passed': 2}, {'diagnostics': False})):
            test = self.fake_test(f'test{index}', **kwargs)
            args = runner.arguments(['--output', str(self.root), '--repetitions', '1'])
            summary = {'repetitions': []}
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertFalse(runner.measure(self.probe, f'case{index}', {'cli_test': test}, args, summary))
            self.assertEqual(summary['repetitions'][0]['outcome'], 'invalid-output')

    def test_startup_and_cpu_workload_commands_are_recorded_and_reaped(self):
        test = self.fake_test()
        cli = self.binary('gwi', 'import time\ntime.sleep(0.05)\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '2', '--cpu-workers', '1',
                                 '--workload', 'startup', '--concurrency', '2'])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args,
                                           {'repetitions': []}))
        self.assertTrue(any(r.record['command'] == [str(cli), '--help'] for r in self.probe.runs))
        self.assertTrue(any(r.record['role'] == 'cpu' for r in self.probe.runs))
        for run in self.probe.runs:
            self.assertTrue(run.done)
            self.assertIsNotNone(run.child.returncode)

    def artifacts(self, feature, entries):
        lines = [json.dumps({'reason': 'compiler-artifact', 'target': {'name': name, 'kind': [kind]},
                             'profile': {'test': is_test}, 'executable': str(binary)})
                 for name, kind, is_test, binary in entries]
        self.binary('cargo', f"print({chr(10).join(lines)!r})\n")

    def test_lib_build_selects_library_test_executable_only_when_requested(self):
        test = self.fake_test('build/default/cli_test')
        cli = self.binary('build/default/gwi', 'pass\n')
        lib = self.binary('build/default/lib_test', 'pass\n')
        self.artifacts('default', [('cli_test', 'test', True, test), ('gwi', 'bin', False, cli),
                                   ('gwi', 'lib', True, lib)])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            binaries = runner.build(self.probe, 'default', 10, lib=True)
            self.assertEqual(binaries, {'cli_test': test, 'gwi': cli, 'lib_test': lib})
            self.assertIn('--lib', self.probe.runs[-2].record['command'])

    def test_build_without_lib_request_omits_library_target(self):
        test = self.fake_test('build/default/cli_test')
        cli = self.binary('build/default/gwi', 'pass\n')
        lib = self.binary('build/default/lib_test', 'pass\n')
        self.artifacts('default', [('cli_test', 'test', True, test), ('gwi', 'bin', False, cli),
                                   ('gwi', 'lib', True, lib)])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            plain = runner.build(self.probe, 'default', 10)
        self.assertEqual(set(plain), {'cli_test', 'gwi'})
        self.assertNotIn('--lib', self.probe.runs[-2].record['command'])

    def test_ambiguous_library_executables_fail(self):
        test = self.fake_test('build/default/cli_test')
        cli = self.binary('build/default/gwi', 'pass\n')
        first = self.binary('build/default/lib_a', 'pass\n')
        second = self.binary('build/default/lib_b', 'pass\n')
        self.artifacts('default', [('cli_test', 'test', True, test), ('gwi', 'bin', False, cli),
                                   ('gwi', 'lib', True, first), ('gwi', 'lib', True, second)])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with self.assertRaisesRegex(RuntimeError, 'Ambiguous default library test'):
                runner.build(self.probe, 'default', 10, lib=True)

    def test_build_load_uses_the_build_timeout_not_the_workload_timeout(self):
        self.binary('cargo', 'import time\ntime.sleep(60)\n')
        test = self.fake_test()
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(0.5)\n")
        test.write_text(content)
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--build-slots', '1',
                                 '--workload-timeout', '0.05', '--build-timeout', '60'])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test}, args,
                                               {'repetitions': []}))
        slot = [r for r in self.probe.runs if r.record['role'] == 'build-load']
        self.assertEqual(len(slot), 1)
        self.assertEqual(slot[0].record['timeout_seconds'], 60)

    def test_lib_build_without_library_executable_fails(self):
        test = self.fake_test('build/default/cli_test')
        cli = self.binary('build/default/gwi', 'pass\n')
        self.artifacts('default', [('cli_test', 'test', True, test), ('gwi', 'bin', False, cli)])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with self.assertRaisesRegex(RuntimeError, 'Missing default Cargo executables'):
                runner.build(self.probe, 'default', 10, lib=True)

    def test_lib_workload_records_overlap_and_restarts_with_summary_check(self):
        test = self.fake_test()
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(0.3)\n")
        test.write_text(content)
        lib = self.binary('lib_test', "print('test result: ok. 5 passed; 0 failed; 0 ignored')\n")
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--workload', 'lib',
                                 '--concurrency', '2', '--lib-threads', '3'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'lib_test': lib}, args,
                                           summary))
        loads = [r for r in self.probe.runs if r.record['role'] == 'lib']
        self.assertGreater(len(loads), 2)  # restarted after exit
        self.assertEqual(loads[0].record['command'], [str(lib), '--test-threads', '3', '--color', 'never'])
        overlap = summary['repetitions'][0]['overlap']
        self.assertEqual(len(overlap['live_at_start']), 2)
        self.assertTrue(overlap['commands'])
        self.assertTrue(all(c['role'] == 'lib' and c['overlap_seconds'] > 0 for c in overlap['commands']))
        self.assertEqual(len(overlap['loadavg_start']), 3)
        self.assertEqual(len(overlap['loadavg_end']), 3)
        self.assertTrue(all(r.record.get('ended_utc') for r in self.probe.runs))

    def test_lib_workload_without_passing_summary_fails(self):
        test = self.fake_test()
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(1.5)\n")
        test.write_text(content)
        lib = self.binary('lib_test', "print('test result: ok. 0 passed; 0 failed')\n")
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--workload', 'lib',
                                 '--concurrency', '1'])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(runner.measure(self.probe, 'default', {'cli_test': test, 'lib_test': lib}, args,
                                            {'repetitions': []}))

    def test_overlap_excludes_loads_that_ended_before_the_focused_run(self):
        class Load:
            def __init__(self, name, started, ended):
                self.directory, self.started, self.ended = Path(name), started, ended
                self.record = {'role': 'lib', 'started_utc': 'u', 'ended_utc': None if ended is None else 'e'}
        focused = type('F', (), {'started': 10.0, 'ended': 20.0})()
        loads = [Load('before', 1, 9), Load('spans', 1, None), Load('inside', 12, 15), Load('after', 21, None)]
        record = runner.overlap_record(loads, focused, [0, 0, 0], [1, 1, 1])
        self.assertEqual([c['directory'] for c in record['commands']], ['spans', 'inside'])
        self.assertEqual(record['live_at_start'], ['spans'])
        self.assertEqual(record['live_at_end'], ['spans'])
        self.assertEqual(record['commands'][1]['overlap_seconds'], 3)

    def test_build_load_slots_are_owned_warmed_and_reaped_with_descendants(self):
        for feature in ('default', 'mcp'):
            self.binary('cargo', "import sys\nprint(' '.join(sys.argv[1:]))\n")
            args = runner.arguments(['--output', str(self.root), '--build-slots', '2', '--build-jobs', '3'])
            with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
                runner.warm_build_load(self.probe, feature, args)
            warm = [r for r in self.probe.runs if r.record['role'] == 'build-warm'][-2:]
            self.assertEqual([r.record['outcome'] for r in warm], ['passed', 'passed'])
            commands = [r.record['command'] for r in warm]
            self.assertEqual(len({c[c.index('--target-dir') + 1] for c in commands}), 2)
            self.assertTrue(all(c[:5] == ['cargo', 'build', '--locked', '--jobs', '3'] for c in commands))
            self.assertEqual(all('--features' in c for c in commands), feature == 'mcp')
        # A TERM-ignoring cargo descendant must die with its slot's session.
        pidfile = self.root / 'build-load.pid'
        self.binary('cargo', f"""import os, pathlib, signal, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
{PUBLISH}
publish({str(pidfile)!r}, str(os.getpid()))
time.sleep(60)
""")
        test = self.fake_test()
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(0.5)\n")
        test.write_text(content)
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--build-slots', '1'])
        summary = {'repetitions': []}
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertTrue(runner.measure(self.probe, 'mcp', {'cli_test': test}, args, summary))
        slot = [r for r in self.probe.runs if r.record['role'] == 'build-load'][0]
        self.assertTrue(slot.done)
        self.assertEqual(slot.record['outcome'], 'stopped')
        self.assertIn('mcp', slot.record['command'])
        self.assertIn(str(self.root / 'overlap-build' / 'mcp-0'), slot.record['command'])
        self.assert_not_running(self.wait_for_pid(pidfile))
        self.assertEqual([c['role'] for c in summary['repetitions'][0]['overlap']['commands']], ['build-load'])

    def test_failed_build_load_fails_probe(self):
        self.binary('cargo', 'import sys\nsys.exit(7)\n')
        test = self.fake_test()
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(1.5)\n")
        test.write_text(content)
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--build-slots', '1'])
        with patch.dict(os.environ, {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}):
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertFalse(runner.measure(self.probe, 'default', {'cli_test': test}, args,
                                                {'repetitions': []}))

    def test_workload_failure_fails_probe(self):
        test = self.fake_test()
        # Give the workload time to exit before the focused fake test.
        content = test.read_text().replace("else:\n", "else:\n    import time; time.sleep(0.1)\n")
        test.write_text(content)
        cli = self.binary('gwi', 'import sys\nsys.exit(9)\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1',
                                 '--workload', 'startup', '--concurrency', '1'])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args,
                                            {'repetitions': []}))
        self.assertTrue(any(r.record.get('returncode') == 9 for r in self.probe.runs))

    def descendant(self, immediate_exit=False):
        pidfile = self.root / 'descendant.pid'
        pidfile.unlink(missing_ok=True)
        child_code = (
            "import os,pathlib,signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
            + PUBLISH + f"publish({str(pidfile)!r}, str(os.getpid())); time.sleep(60)"
        )
        parent = self.binary('parent', f"""import pathlib, subprocess, sys, time
child = subprocess.Popen([sys.executable, '-c', {child_code!r}])
time.sleep({0.1 if immediate_exit else 60})
""")
        return parent, pidfile

    def assert_not_running(self, pid):
        # Orphan zombies can await the host's init reaper; they cannot execute or
        # retain handles. ps handles this on both supported platforms.
        result = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True)
        self.assertTrue(not result.stdout.strip() or result.stdout.lstrip().startswith('Z'), result.stdout)

    def test_timeout_and_success_clean_descendants_ignoring_term(self):
        for immediate in (False, True):
            parent, pidfile = self.descendant(immediate)
            run = self.probe.start(f'parent-{immediate}', [str(parent)], 'focused', 10)
            self.wait_for_pid(pidfile)
            if not immediate:
                run.timeout = time.monotonic() - run.started + 0.4
            result = self.probe.wait(run)
            self.assertEqual(result['outcome'], 'passed' if immediate else 'timeout')
            self.assertLess(result['elapsed_seconds'], 7)
            self.assert_not_running(int(pidfile.read_text()))
            self.assertIsNotNone(run.child.returncode)

    def test_interruption_and_total_deadline_cleanup(self):
        for cause in (KeyboardInterrupt, RuntimeError):
            parent, pidfile = self.descendant()
            run = self.probe.start(f'interrupt-{cause.__name__}', [str(parent)], 'focused', 60)
            self.wait_for_pid(pidfile)
            with patch.object(self.probe, 'check_deadline', side_effect=cause('stop')):
                with self.assertRaises(cause):
                    try:
                        self.probe.wait(run)
                    finally:
                        self.probe.cleanup()
            self.assert_not_running(int(pidfile.read_text()))
            pidfile.unlink()

    def cleanup_runner(self, child, output, pidfile):
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=READY_TIMEOUT)
            except subprocess.TimeoutExpired:
                pass
        groups = set()
        for path in output.glob('*/command.json'):
            record = json.loads(path.read_text())
            if 'outcome' not in record and 'pid' in record:
                groups.add(record['pid'])
        if pidfile.exists():
            try:
                groups.add(os.getpgid(int(pidfile.read_text())))
            except ProcessLookupError:
                pass
        try:
            for group in groups:
                try:
                    os.killpg(group, signal.SIGKILL)
                except (ProcessLookupError, PermissionError):
                    # Confirm exit below; a denied signal cannot hide a live group.
                    pass
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=READY_TIMEOUT)
        deadline = time.monotonic() + READY_TIMEOUT
        while groups:
            snapshot = subprocess.run(['ps', '-axo', 'pgid=,stat='], capture_output=True,
                                      text=True, check=True, timeout=READY_TIMEOUT)
            live = {int(group) for group, state in (line.split() for line in snapshot.stdout.splitlines())
                    if not state.startswith('Z')}
            groups &= live
            if time.monotonic() >= deadline:
                self.assertFalse(groups, 'signal fixture left live workload groups')
            if groups:
                time.sleep(0.01)
        pidfile.unlink(missing_ok=True)

    def test_signal_fixture_cleanup_handles_a_crashed_probe(self):
        parent, pidfile = self.descendant()
        output = self.root / 'crashed'
        command_dir = output / 'build'
        command_dir.mkdir(parents=True)
        broken = self.binary('broken-probe', f"""import json,pathlib,subprocess,time
child = subprocess.Popen([{str(parent)!r}], start_new_session=True)
{PUBLISH}
publish({str(command_dir / 'command.json')!r}, json.dumps({{'pid': child.pid}}))
time.sleep(60)
""")
        child = subprocess.Popen([str(broken)])
        try:
            descendant = self.wait_for_pid(pidfile)
            child.kill()
            child.wait(timeout=READY_TIMEOUT)
            self.cleanup_runner(child, output, pidfile)
            self.assert_not_running(descendant)
        finally:
            self.cleanup_runner(child, output, pidfile)

    def test_real_signals_cleanup_and_preserve_summary(self):
        # Exercise main's installed signal handlers while a real build descendant
        # is running, rather than only injecting an exception into wait().
        for sig in (signal.SIGINT, signal.SIGTERM):
            parent, pidfile = self.descendant()
            self.binary('cargo', parent.read_text().split('\n', 1)[1])
            output = self.root / f'signal-{sig}'
            env = {**os.environ, 'PATH': str(self.root) + os.pathsep + os.environ['PATH']}
            child = subprocess.Popen([sys.executable, str(Path(runner.__file__)), '--output', str(output)],
                                     env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                pid = self.wait_for_pid(pidfile)
                child.send_signal(sig)
                self.assertEqual(child.wait(timeout=10), 130)
                self.assert_not_running(pid)
                summary = json.loads((output / 'summary.json').read_text())
                self.assertEqual(summary['status'], 130)
                self.assertEqual(summary['commands'][-1]['outcome'], 'stopped')
            finally:
                self.cleanup_runner(child, output, pidfile)

    def test_metadata_write_failure_keeps_child_owned_for_cleanup(self):
        with patch.object(runner, 'write_json', side_effect=OSError('disk full')):
            with self.assertRaisesRegex(OSError, 'disk full'):
                self.probe.start('write-failure', [sys.executable, '-c', 'import time; time.sleep(60)'],
                                 'focused', 60)
        self.probe.cleanup()
        self.assertEqual(len(self.probe.runs), 1)
        self.assertTrue(self.probe.runs[0].done)
        self.assertIsNotNone(self.probe.runs[0].child.returncode)

    def test_permission_denial_is_suppressed_only_for_absent_live_group(self):
        run = self.probe.start('exited', [sys.executable, '-c', 'pass'], 'focused', 10)
        run.child.wait(timeout=READY_TIMEOUT)
        with patch.object(runner.os, 'killpg', side_effect=PermissionError('denied')):
            self.assertEqual(run.finish('passed')['outcome'], 'passed')
        self.assertTrue(run.record['cleanup_notes'])
        live = self.probe.start('live', [sys.executable, '-c', 'import time; time.sleep(60)'], 'cpu', 60)
        with patch.object(runner.os, 'killpg', side_effect=PermissionError('denied')):
            with self.assertRaises(PermissionError):
                live.finish('stopped')
        self.probe.cleanup()
        self.assertTrue(live.done)

    def test_cleanup_continues_after_one_group_error(self):
        first = self.probe.start('first', [sys.executable, '-c', 'import time; time.sleep(60)'], 'cpu', 60)
        second = self.probe.start('second', [sys.executable, '-c', 'import time; time.sleep(60)'], 'cpu', 60)
        with patch.object(first, 'finish', side_effect=PermissionError('denied')):
            with self.assertRaisesRegex(RuntimeError, 'Cleanup failed: first'):
                self.probe.cleanup()
        self.assertTrue(second.done)
        self.probe.cleanup()
        self.assertTrue(first.done)

    def test_failed_spawn_retains_command_status_and_output_files(self):
        with self.assertRaises(OSError):
            self.probe.start('missing', [str(self.root / 'absent')], 'focused', 10)
        record = json.loads((self.root / 'missing/command.json').read_text())
        self.assertEqual(record['outcome'], 'launch-failed')
        self.assertIsNone(record['returncode'])
        self.assertTrue((self.root / 'missing/stderr.log').exists())

    def test_probe_configuration_is_scoped_to_focused_capture(self):
        test = self.fake_test('env-test')
        code = test.read_text().replace('import sys\n', "import sys, os\nif '--list' not in sys.argv:\n    focused = '--exact' in sys.argv\n    assert ('GWI_FOLLOW_PROBE_DIR' in os.environ) == focused\n    if focused:\n        assert os.environ['GWI_FOLLOW_PROBE_DELAY'] == '0'\n    else:\n        assert 'GWI_FOLLOW_PROBE_DELAY' not in os.environ\n")
        test.write_text(code)
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--capture-live',
                                 '--workload', 'harness', '--concurrency', '1'])
        marker = self.root / 'workload-env-checked'
        readiness = f"""    import pathlib, time
    marker = pathlib.Path({str(marker)!r})
    if focused:
        deadline = time.monotonic() + {READY_TIMEOUT}
        while not marker.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert marker.exists()
    else:
        marker.write_text('checked')
"""
        test.write_text(test.read_text().replace("if '--list' in sys.argv:", readiness + "if '--list' in sys.argv:"))
        summary = {'repetitions': []}
        with patch.dict(os.environ, {'GWI_FOLLOW_PROBE_DIR': '/absent', 'GWI_FOLLOW_PROBE_DELAY': '99'}), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test}, args, summary))
        self.assertEqual(summary['repetitions'][0]['capture_evidence'], 'missing-fixture-state')
        self.assertEqual(marker.read_text(), 'checked')

    def live_fixture(self, name='live-fixture', capture_timeout=2):
        directory = self.root / name
        fixture = self.binary(name + '-binary', f"""import json, os, pathlib, subprocess, sys, time
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
state = {{'pid': child.pid, 'harness_pid': os.getpid(), 'phase': {runner.PHASES[0]!r},
         'status': 'waiting', 'receive_started_unix_seconds': time.time(),
         'receive_timeout_seconds': 10}}
{PUBLISH}
publish(pathlib.Path({str(directory)!r}, 'follower-' + str(child.pid) + '.json'), json.dumps(state))
time.sleep(60)
""")
        run = self.probe.start(name, [str(fixture)], 'focused', 60)
        paths = self.wait_for(lambda: list(directory.glob('follower-*.json')), f'{name} to publish its follower state')
        self.assertEqual(len(paths), 1)
        state = json.loads(paths[0].read_text())
        args = runner.arguments(['--output', str(self.root), '--capture-live',
                                 '--capture-after', '0.01', '--capture-timeout', str(capture_timeout)])
        return run, paths[0], state, runner.LiveCapture(self.probe, run, args)

    def drain_capture(self, capture):
        deadline = time.monotonic() + READY_TIMEOUT
        while time.monotonic() < deadline:
            capture.tick()
            if capture.records and not capture.active:
                return
            time.sleep(0.01)
        self.fail('capture did not finish within test bound')

    def test_capture_targets_live_follower_and_retains_raw_results(self):
        # The budget only has to outlast starting two trivial commands on a loaded host.
        run, path, state, capture = self.live_fixture(capture_timeout=LOADED_CAPTURE_BUDGET)
        tool = self.binary('capture-tool', '')
        tool.write_text('#!/bin/sh\nprintf "target %s\\n" "$1"\n')
        with patch.object(capture, 'command', side_effect=lambda pid, stage: [str(tool), str(pid)]), \
                patch.object(runner.sys, 'platform', 'darwin'):
            time.sleep(0.02)
            self.drain_capture(capture)
        record = capture.records[state['pid']]
        self.assertEqual(record['outcome'], 'passed')
        self.assertEqual(len(record['results']), 2)
        self.assertEqual(record['fixture_at_capture']['harness_pid'], run.child.pid)
        self.assertNotEqual(state['pid'], run.child.pid)
        self.assertIsNone(run.child.poll())
        for command in record['commands']:
            self.assertIn(str(state['pid']), (self.root / command / 'stdout.log').read_text())
        capture.finish()
        self.probe.cleanup()
        self.assert_not_running(state['pid'])

    def test_capture_failures_unavailable_and_hung_are_bounded(self):
        for name, code, outcome in (
                ('failed', 'import sys; sys.exit(7)\n', 'failed'),
                ('missing', None, 'unavailable'),
                ('hung', 'import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(60)\n', 'timeout')):
            # 'hung' must expire the budget, so it keeps the short one; the others only
            # need their command to finish inside it.
            run, path, state, capture = self.live_fixture(
                name, capture_timeout=2 if name == 'hung' else LOADED_CAPTURE_BUDGET)
            tool = self.root / 'absent' if code is None else self.binary('tool-' + name, code)
            if name == 'failed':
                tool.write_text('#!/bin/sh\nexit 7\n')
            started = time.monotonic()
            with patch.object(capture, 'command', return_value=[str(tool)]):
                time.sleep(0.02)
                self.drain_capture(capture)
            record = capture.records[state['pid']]
            self.assertEqual(record['outcome'], outcome)
            self.assertLess(time.monotonic() - started, 4)
            self.assertIsNone(run.child.poll(), 'capture must not kill the follower')
            if name == 'failed':
                self.assertEqual(record['results'][0]['returncode'], 7)
            if name == 'missing':
                self.assertEqual(json.loads((self.root / record['commands'][0] / 'command.json').read_text())['outcome'],
                                 'launch-failed')
            capture.finish()
            self.probe.cleanup()
            self.assert_not_running(state['pid'])

    def test_sample_shares_process_budget_and_revalidates_phase(self):
        for changed in (False, True):
            budget = LOADED_CAPTURE_BUDGET
            run, path, state, capture = self.live_fixture('shared-' + str(changed), capture_timeout=budget)
            process = self.binary('slow-process-' + str(changed), '')
            process.write_text('#!/bin/sh\nsleep 0.15\n')
            sample = self.binary('hung-sample-' + str(changed), 'import time; time.sleep(60)\n')
            started = time.monotonic()
            with patch.object(runner.sys, 'platform', 'darwin'), \
                    patch.object(capture, 'command', side_effect=lambda pid, stage:
                                 [str(process if stage == 'process' else sample)]):
                time.sleep(0.02)
                capture.tick()
                if changed:
                    state['status'] = 'received'
                    publish(path, json.dumps(state))
                self.drain_capture(capture)
            record = capture.records[state['pid']]
            self.assertEqual(record['outcome'], 'late-or-exited' if changed else 'timeout')
            self.assertLess(time.monotonic() - started, budget + 2)
            self.assertEqual(len(record['commands']), 1 if changed else 2)
            if not changed:
                # The sample stage gets only what the 0.15 s process stage left of the budget.
                self.assertLess(record['results'][1]['timeout_seconds'], budget - 0.1)
            capture.finish()
        self.probe.cleanup()

    def test_capture_watchdog_expires_without_supervisor_polling(self):
        # A slow workload cleanup must not extend a running capture command.
        run = self.probe.start('unpolled-capture', ['/bin/sh', '-c', 'exec sleep 60'], 'capture', 0.2)
        time.sleep(0.5)
        self.assert_not_running(run.child.pid)
        self.assertEqual(run.poll()['outcome'], 'timeout')
        self.assertIsNone(run.capture_timer)
        live = self.probe.start('cancelled-capture', ['/bin/sh', '-c', 'exec sleep 60'], 'capture', 30)
        timer = live.capture_timer
        self.probe.cleanup()
        self.assertFalse(timer.is_alive())
        self.assert_not_running(live.child.pid)

    def test_watchdog_start_failure_still_reaps_owned_capture(self):
        with patch.object(runner.threading.Timer, 'start', side_effect=RuntimeError('no threads')):
            with self.assertRaisesRegex(RuntimeError, 'no threads'):
                self.probe.start('thread-failure', ['/bin/sh', '-c', 'exec sleep 60'], 'capture', 2)
        self.probe.cleanup()
        self.assertTrue(self.probe.runs[0].done)
        self.assert_not_running(self.probe.runs[0].child.pid)

    def test_finalization_preserves_already_expired_capture(self):
        run, path, state, capture = self.live_fixture('expired-finalization')
        capture.args.capture_timeout = 0.1
        with patch.object(capture, 'command', return_value=['/bin/sh', '-c', 'exec sleep 60']):
            time.sleep(0.02)
            capture.tick()
        time.sleep(0.3)
        capture.finish()
        record = capture.records[state['pid']]
        self.assertEqual(record['outcome'], 'timeout')
        self.assertTrue(record['results'][0]['capture_watchdog_expired'])
        self.probe.cleanup()
        self.assert_not_running(state['pid'])

    def test_capture_gates_phase_identity_and_remaining_budget(self):
        for index, changes, expected in (
                (0, {'status': 'received'}, 'not-delayed-or-missed'),
                (1, {'phase': runner.PHASES[1]}, 'not-delayed-or-missed'),
                (2, {'receive_started_unix_seconds': time.time() - 20}, 'budget-exhausted'),
                (3, {'pid': os.getpid()}, 'late-or-exited')):
            run, path, state, capture = self.live_fixture('gate-' + str(index))
            state.update(changes)
            target = path.with_name('follower-' + str(state['pid']) + '.json')
            path.unlink()
            publish(target, json.dumps(state))
            with patch.object(capture, 'command') as command:
                time.sleep(0.02)
                capture.tick()
                command.assert_not_called()
            self.assertEqual(capture.records[state['pid']]['outcome'], expected)
        self.probe.cleanup()

    def test_interruption_during_capture_reaps_command_and_follower(self):
        # Exercise the actual runner signal handlers and main finally block while
        # a capture tool owns a TERM-ignoring descendant.
        for sig in (signal.SIGINT, signal.SIGTERM):
            output = self.root / f'capture-signal-{sig}'
            pidfile = self.root / f'capture-worker-{sig}.pid'
            fixture = self.binary(f'signal-test-{sig}', """import json,os,pathlib,subprocess,sys,time
""" + PUBLISH + """
if '--list' in sys.argv:
    print(""" + repr(runner.TEST + ': test') + """ )
else:
    child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
    directory = pathlib.Path(os.environ['GWI_FOLLOW_PROBE_DIR'])
    state = {'pid': child.pid, 'harness_pid': os.getpid(), 'phase': 'initial backlog stdout',
             'status': 'waiting', 'receive_started_unix_seconds': time.time(), 'receive_timeout_seconds': 10}
    publish(directory / ('follower-' + str(child.pid) + '.json'), json.dumps(state))
    time.sleep(60)
""")
            tool = self.binary(f'signal-tool-{sig}', f"""import os,pathlib,signal,subprocess,sys,time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
child = subprocess.Popen([sys.executable, '-c', 'import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(60)'])
{PUBLISH}
publish({str(pidfile)!r}, str(child.pid))
time.sleep(60)
""")
            driver = self.binary(f'driver-{sig}', f"""import importlib.util,pathlib,shutil,sys
spec=importlib.util.spec_from_file_location('runner', {runner.__file__!r})
r=importlib.util.module_from_spec(spec); spec.loader.exec_module(r)
def build(probe, feature, timeout, lib=False):
    return {{'cli_test': pathlib.Path({str(fixture)!r}), 'gwi': pathlib.Path({str(fixture)!r})}}
r.build=build
r.LiveCapture.command=lambda self,pid,stage: [{str(tool)!r}]
sys.exit(r.main(['--output', {str(output)!r}, '--features', 'default', '--repetitions', '1',
                 '--capture-live', '--capture-after', '0.01', '--capture-timeout', '4']))
""")
            child = subprocess.Popen([str(driver)], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            try:
                pid = self.wait_for_pid(pidfile)
                child.send_signal(sig)
                _, stderr = child.communicate(timeout=10)
                self.assertEqual(child.returncode, 130, stderr.decode())
                self.assert_not_running(pid)
                summary = json.loads((output / 'summary.json').read_text())
                self.assertEqual(summary['status'], 130)
                captures = json.loads((output / 'default-run-1/captures.json').read_text())
                self.assertEqual(captures[0]['outcome'], 'stopped')
                self.assert_not_running(captures[0]['pid'])
                for command in summary['commands']:
                    self.assert_not_running(command['pid'])
            finally:
                self.cleanup_runner(child, output, pidfile)

    def follower_writing_test(self, name, delayed_main=None):
        """A fake focused test that publishes two final follower snapshots, like the fixture."""
        events = '\n'.join(f'{phase} at 1ms: Ok((1ms, Ok("record")))' for phase in runner.PHASES)
        return self.binary(name, f"""import json, os, pathlib, sys, time
if '--list' in sys.argv:
    print({(runner.TEST + ': test')!r})
else:
    directory = pathlib.Path(os.environ['GWI_FOLLOW_PROBE_DIR'])
    assert 'GWI_STARTUP_MILESTONE_FILE' not in os.environ
    now = time.time()
    for index, split in enumerate((False, True)):
        state = {{'pid': 9000 + index, 'harness_pid': os.getpid(), 'split_append': split,
                 'spawn_requested_unix_seconds': now, 'spawned_unix_seconds': now + 0.5,
                 'phase': 'malformed-line stderr', 'status': 'reaped',
                 'receive_ended_by_phase': {{{runner.PHASES[0]!r}: now + (3.0 if not split else 0.1)}}}}
        if {delayed_main!r} is not None and not split:
            state['main_milestone'] = {{'pid': 9000, 'main_unix_seconds': now + {delayed_main or 0}}}
        elif split:
            state['main_milestone'] = {{'pid': 9001, 'main_unix_seconds': now + 0.05}}
        (directory / ('follower-' + str(state['pid']) + '.json')).write_text(json.dumps(state))
    print({events!r}, file=sys.stderr)
    print({events!r}, file=sys.stderr)
    print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')
""")

    def test_follower_startup_separates_spawn_main_and_receive(self):
        test = self.follower_writing_test('timed-test', delayed_main=2.5)
        cli = self.binary('gwi', 'pass\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--capture-live'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args, summary))
        first, second = summary['repetitions'][0]['followers']
        self.assertFalse(first['split_append'])
        self.assertAlmostEqual(first['spawn_call_seconds'], 0.5, places=3)
        self.assertAlmostEqual(first['spawn_to_main_seconds'], 2.5, places=3)
        self.assertAlmostEqual(first['main_to_initial_receive_seconds'], 0.5, places=3)
        self.assertAlmostEqual(first['spawn_to_initial_receive_seconds'], 3.0, places=3)
        self.assertAlmostEqual(first['before_main_share'], 2.5 / 3.0, places=3)
        self.assertEqual(first['milestone'], 'present')
        self.assertTrue(first['delayed'])
        self.assertEqual(first['main_milestone']['pid'], 9000)
        self.assertFalse(second['delayed'])
        self.assertTrue(second['split_append'])

    def test_missing_or_malformed_milestone_is_reported_not_inferred(self):
        directory = self.root / 'snapshots'
        directory.mkdir()
        base = {'pid': 1, 'spawn_requested_unix_seconds': 10.0, 'spawned_unix_seconds': 10.1,
                'receive_ended_by_phase': {runner.PHASES[0]: 15.0}}
        (directory / 'follower-1.json').write_text(json.dumps(base))
        (directory / 'follower-2.json').write_text(json.dumps({**base, 'pid': 2, 'main_milestone': {'unparseable': 'x'}}))
        (directory / 'follower-3.json').write_text('{not json')
        (directory / 'follower-4.json').write_text(json.dumps({**base, 'pid': 4, 'receive_ended_by_phase': {}}))
        followers = {f['file']: f for f in runner.follower_startup(directory, 2)}
        for name in ('follower-1.json', 'follower-2.json'):
            self.assertEqual(followers[name]['milestone'], 'missing')
            self.assertIsNone(followers[name]['spawn_to_main_seconds'])
            self.assertIsNone(followers[name]['before_main_share'])
            self.assertTrue(followers[name]['delayed'])
        self.assertEqual(followers['follower-1.json']['main_milestone'], 'missing')
        self.assertIn('error', followers['follower-3.json'])
        self.assertIsNone(followers['follower-3.json']['delayed'])
        # No initial receive timestamp: not delayed, because nothing is known.
        self.assertFalse(followers['follower-4.json']['delayed'])
        self.assertIsNone(followers['follower-4.json']['spawn_to_initial_receive_seconds'])

    def test_warm_binary_runs_gwi_help_before_the_first_repetition(self):
        order = self.root / 'order'
        test = self.fake_test()
        test.write_text(test.read_text().replace('import sys\n', f"import sys\nif '--exact' in sys.argv: open({str(order)!r}, 'a').write('focused\\n')\n", 1))
        cli = self.binary('gwi', f"import sys\nopen({str(order)!r}, 'a').write(' '.join(sys.argv[1:]) + '\\n')\n")
        args = runner.arguments(['--output', str(self.root), '--repetitions', '2', '--warm-binary'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args, summary))
        self.assertEqual(order.read_text().split('\n')[:3], ['--help', 'focused', 'focused'])
        self.assertEqual(summary['warmups'][0]['feature'], 'default')
        self.assertEqual(summary['warmups'][0]['outcome'], 'passed')
        history = [e['executable_history'] for e in summary['repetitions']]
        self.assertEqual([h['gwi_launches_before_run'] for h in history], [1, 1])
        self.assertEqual([h['first_execution'] for h in history], [False, False])
        self.assertTrue(all(h['warm_binary'] for h in history))

    def test_without_warm_binary_the_first_run_is_the_first_execution(self):
        test = self.follower_writing_test('history-test')
        cli = self.binary('gwi', 'pass\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '2', '--capture-live'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args, summary))
        history = [e['executable_history'] for e in summary['repetitions']]
        # Each run's two follower snapshots count as launches of the executable.
        self.assertEqual([h['gwi_launches_before_run'] for h in history], [0, 2])
        self.assertEqual([h['first_execution'] for h in history], [True, False])
        self.assertNotIn('warmups', summary)

    def test_startup_load_launches_count_toward_executable_history(self):
        test = self.fake_test()
        cli = self.binary('gwi', 'import time\ntime.sleep(0.05)\n')
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1',
                                 '--workload', 'startup', '--concurrency', '2'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args, summary))
        history = summary['repetitions'][0]['executable_history']
        self.assertEqual(history['gwi_launches_before_run'], 2)
        self.assertFalse(history['first_execution'])

    def test_failed_or_missing_warm_binary_fails_before_measurement(self):
        test = self.fake_test()
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--warm-binary'])
        summary = {'repetitions': []}
        with self.assertRaisesRegex(RuntimeError, 'Missing default gwi executable'):
            runner.measure(self.probe, 'default', {'cli_test': test}, args, summary)
        broken = self.binary('broken-gwi', 'import sys\nsys.exit(3)\n')
        with self.assertRaisesRegex(RuntimeError, 'warm-binary: failed'):
            runner.measure(self.probe, 'mcp', {'cli_test': test, 'gwi': broken}, args, summary)
        self.assertEqual(summary['warmups'][0]['returncode'], 3)
        self.assertEqual(summary['repetitions'], [])
        self.assertFalse(any(r.record['role'] == 'focused' for r in self.probe.runs))

    def test_startup_milestone_variable_is_scrubbed_from_inherited_environment(self):
        test = self.fake_test('milestone-env-test')
        test.write_text(test.read_text().replace('import sys\n', "import sys, os\nassert 'GWI_STARTUP_MILESTONE_FILE' not in os.environ\n", 1))
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1'])
        with patch.dict(os.environ, {'GWI_STARTUP_MILESTONE_FILE': '/absent'}), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test}, args, {'repetitions': []}))

    def test_capture_reads_the_milestone_file_not_the_stale_snapshot(self):
        for index, written in enumerate((False, True)):
            name = f'milestone-capture-{index}'
            directory = self.root / name
            fixture = self.binary(name + '-binary', f"""import json, os, pathlib, subprocess, sys, time
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
directory = pathlib.Path({str(directory)!r})
if {written!r}:
    (directory / 'main-immediate.json').write_text(json.dumps({{'pid': child.pid, 'main_unix_seconds': 5.5}}))
state = {{'pid': child.pid, 'harness_pid': os.getpid(), 'phase': {runner.PHASES[0]!r},
         'status': 'waiting', 'receive_started_unix_seconds': time.time(),
         'receive_timeout_seconds': 10, 'split_append': False}}
(directory / ('follower-' + str(child.pid) + '.json')).write_text(json.dumps(state))
time.sleep(60)
""")
            run = self.probe.start(name, [str(fixture)], 'focused', 60)
            deadline = time.monotonic() + 5
            while not list(directory.glob('follower-*.json')) and time.monotonic() < deadline:
                time.sleep(0.01)
            args = runner.arguments(['--output', str(self.root), '--capture-live',
                                     '--capture-after', '0.01', '--capture-timeout', '2'])
            capture = runner.LiveCapture(self.probe, run, args)
            tool = self.binary(f'milestone-tool-{index}', '')
            tool.write_text('#!/bin/sh\ntrue\n')
            with patch.object(capture, 'command', side_effect=lambda pid, stage: [str(tool)]), \
                    patch.object(runner.sys, 'platform', 'linux'):
                time.sleep(0.02)
                self.drain_capture(capture)
            record = next(iter(capture.records.values()))
            # The snapshot never contains the milestone; the file is the evidence either way.
            self.assertNotIn('main_milestone', record['fixture_at_capture'])
            if written:
                self.assertEqual(record['main_milestone_at_capture']['main_unix_seconds'], 5.5)
            else:
                self.assertEqual(record['main_milestone_at_capture'], 'absent')
            capture.finish()
            self.probe.cleanup()

    def test_harness_workload_makes_first_execution_unknown(self):
        test = self.fake_test()
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1',
                                 '--workload', 'harness', '--concurrency', '1'])
        summary = {'repetitions': []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test}, args, summary))
        history = summary['repetitions'][0]['executable_history']
        self.assertIsNone(history['first_execution'])
        self.assertTrue(history['launches_uncounted'])

    def test_warm_binary_runs_without_inherited_probe_variables(self):
        test = self.fake_test()
        cli = self.binary('gwi', "import os, sys\nsys.exit(any(n.startswith('GWI_FOLLOW_PROBE') or n == 'GWI_STARTUP_MILESTONE_FILE' for n in os.environ))\n")
        args = runner.arguments(['--output', str(self.root), '--repetitions', '1', '--warm-binary'])
        with patch.dict(os.environ, {'GWI_STARTUP_MILESTONE_FILE': '/absent', 'GWI_FOLLOW_PROBE_DIR': '/absent'}), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(runner.measure(self.probe, 'default', {'cli_test': test, 'gwi': cli}, args, {'repetitions': []}))

    def milestone_gwi(self, name='gwi', delay=0.0, fail_when=None):
        """A fake `gwi`: sleeps `delay`, then writes the milestone as the real one does at `main`."""
        return self.binary(name, f"""import json, os, sys, time
time.sleep({delay})
path = os.environ.get('GWI_STARTUP_MILESTONE_FILE')
if path:
    open(path, 'w').write(json.dumps({{'pid': os.getpid(), 'main_unix_seconds': time.time()}}))
sys.exit({3 if fail_when else 0})
""")

    def first_spawn_args(self, *extra):
        return runner.arguments(['--output', str(self.root), '--first-spawns', '3', *extra])

    def test_first_spawns_start_together_and_record_spawn_to_main(self):
        cli = self.milestone_gwi(delay=0.2)
        summary = {}
        args = self.first_spawn_args()
        self.assertTrue(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli}, args, summary))
        batch, = summary['first_spawns']
        self.assertEqual((batch['batch'], batch['count'], batch['passed']), ('built', 3, True))
        self.assertEqual(len(batch['processes']), 3)
        for process in batch['processes']:
            self.assertEqual(process['milestone'], 'present')
            self.assertGreaterEqual(process['spawn_to_main_seconds'], 0.15)
            self.assertFalse(process['reached_deadline'])
            self.assertIsNotNone(process['main_after_batch_start_seconds'])
        # Three owned commands, each with its own milestone sink and `--help` argument.
        starts = [r for r in self.probe.runs if r.record['role'] == 'first-spawn']
        self.assertEqual(len(starts), 3)
        self.assertTrue(all(r.record['command'][1:] == ['--help'] for r in starts))
        self.assertEqual(len({r.directory for r in starts}), 3)
        self.assertEqual(batch['summary']['with_milestone'], 3)
        self.assertEqual(batch['summary']['at_or_over_deadline'], 0)
        # All launched in one window much shorter than the 3 x 0.2 s that sequential waits would take.
        self.assertLess(batch['summary']['spawn_window_seconds'], 2.0)

    def test_first_spawn_summary_separates_shared_from_staggered_delays(self):
        def process(requested, main):
            return {'spawn_requested_unix_seconds': requested, 'main_unix_seconds': main,
                    'spawn_to_main_seconds': None if main is None else main - requested}
        shared = runner.first_spawn_summary([process(0, 4.0), process(0.01, 4.01), process(0.02, 4.02)], 10)
        self.assertAlmostEqual(shared['main_spread_seconds'], 0.02)
        self.assertAlmostEqual(shared['max_spawn_to_main_seconds'], 4.0)
        staggered = runner.first_spawn_summary([process(0, 4.0), process(0, 8.0), process(0, 12.0)], 10)
        self.assertAlmostEqual(staggered['main_spread_seconds'], 8.0)
        self.assertEqual(staggered['at_or_over_deadline'], 1)
        self.assertEqual(staggered['over_half_deadline'], 2)
        self.assertAlmostEqual(staggered['sum_spawn_to_main_seconds'], 24.0)
        self.assertAlmostEqual(staggered['median_spawn_to_main_seconds'], 8.0)

    def test_non_finite_milestone_is_missing_not_a_delay(self):
        cli = self.binary('nan-gwi', "import os\nopen(os.environ['GWI_STARTUP_MILESTONE_FILE'], 'w').write('{\"main_unix_seconds\": NaN}')\n")
        summary = {}
        self.assertFalse(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli},
                                                        self.first_spawn_args(), summary))
        self.assertEqual({p['milestone'] for p in summary['first_spawns'][0]['processes']}, {'missing'})

    def test_follow_receive_deadline_matches_the_fixture(self):
        source = (runner.ROOT / 'tests' / 'cli_test.rs').read_text()
        self.assertEqual(runner.FOLLOW_RECEIVE_DEADLINE, 10.0)
        self.assertIn('std::time::Duration::from_secs(10)', source)

    def test_first_spawn_missing_milestone_is_reported_not_inferred(self):
        cli = self.binary('quiet-gwi', 'pass\n')
        summary = {}
        self.assertFalse(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli},
                                                        self.first_spawn_args(), summary))
        batch, = summary['first_spawns']
        self.assertFalse(batch['passed'])
        self.assertTrue(all(p['milestone'] == 'missing' and p['spawn_to_main_seconds'] is None
                            and p['reached_deadline'] is None for p in batch['processes']))
        self.assertEqual(batch['summary']['missing_milestone'], 3)
        self.assertNotIn('max_spawn_to_main_seconds', batch['summary'])

    def test_first_spawn_failed_command_fails_the_batch(self):
        cli = self.milestone_gwi(fail_when=True)
        summary = {}
        self.assertFalse(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli},
                                                        self.first_spawn_args(), summary))
        self.assertEqual({p['returncode'] for p in summary['first_spawns'][0]['processes']}, {3})

    def test_first_spawn_timeout_is_retained(self):
        cli = self.binary('hung-gwi', 'import time\ntime.sleep(60)\n')
        summary = {}
        args = self.first_spawn_args('--run-timeout', '0.3')
        self.assertFalse(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli}, args, summary))
        self.assertEqual({p['outcome'] for p in summary['first_spawns'][0]['processes']}, {'timeout'})

    def test_first_spawn_copies_run_new_executables_at_new_paths(self):
        cli = self.milestone_gwi()
        summary = {}
        args = self.first_spawn_args('--first-spawn-copies', '2')
        self.assertTrue(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli}, args, summary))
        batches = summary['first_spawns']
        self.assertEqual([b['batch'] for b in batches], ['built', 'copy1', 'copy2'])
        self.assertEqual(batches[0]['executable'], str(cli))
        self.assertEqual(len({b['executable'] for b in batches}), 3)
        for batch in batches[1:]:
            self.assertTrue(Path(batch['executable']).is_file())
            self.assertTrue(os.access(batch['executable'], os.X_OK))
        self.assertEqual(json.loads((self.root / 'summary.json').read_text())['first_spawns'][2]['batch'], 'copy2')

    def test_first_spawn_warm_binary_runs_first_and_marks_the_control(self):
        order = self.root / 'order'
        cli = self.binary('ordered-gwi', f"""import json, os, sys, time
open({str(order)!r}, 'a').write(os.environ.get('GWI_STARTUP_MILESTONE_FILE') and 'spawn\\n' or 'warm\\n')
if os.environ.get('GWI_STARTUP_MILESTONE_FILE'):
    open(os.environ['GWI_STARTUP_MILESTONE_FILE'], 'w').write(json.dumps({{'pid': 1, 'main_unix_seconds': time.time()}}))
""")
        summary = {}
        args = self.first_spawn_args('--warm-binary')
        self.assertTrue(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli}, args, summary))
        self.assertEqual(order.read_text().split(), ['warm', 'spawn', 'spawn', 'spawn'])
        self.assertTrue(summary['first_spawns'][0]['warm_binary'])
        copies = self.first_spawn_args('--warm-binary', '--first-spawn-copies', '1')
        again = {}
        self.assertTrue(runner.concurrent_first_spawns(self.probe, 'mcp', {'gwi': cli}, copies, again))
        self.assertEqual([b['warm_binary'] for b in again['first_spawns']], [True, False])
        self.assertEqual(summary['warmups'][0]['outcome'], 'passed')

    def test_first_spawn_without_executable_or_with_inherited_milestone(self):
        with self.assertRaisesRegex(RuntimeError, 'Missing default gwi executable'):
            runner.concurrent_first_spawns(self.probe, 'default', {}, self.first_spawn_args(), {})
        cli = self.binary('scrub-gwi', """import json, os, sys, time
if os.environ.get('GWI_FOLLOW_PROBE_DIR'):
    sys.exit(9)
path = os.environ['GWI_STARTUP_MILESTONE_FILE']
assert path.endswith('main.json') and 'first-spawn' in path
open(path, 'w').write(json.dumps({'pid': 1, 'main_unix_seconds': time.time()}))
""")
        with patch.dict(os.environ, {'GWI_STARTUP_MILESTONE_FILE': '/absent', 'GWI_FOLLOW_PROBE_DIR': '/absent'}):
            self.assertTrue(runner.concurrent_first_spawns(self.probe, 'default', {'gwi': cli},
                                                           self.first_spawn_args(), {}))

    def test_first_spawn_launch_failure_is_not_masked_by_the_barrier(self):
        missing = self.root / 'no-such-gwi'
        with self.assertRaises(FileNotFoundError):
            runner.concurrent_first_spawns(self.probe, 'default', {'gwi': missing}, self.first_spawn_args(), {})

    def test_first_spawn_arguments_are_bounded_and_exclusive(self):
        self.assertEqual(self.first_spawn_args().first_spawns, 3)
        for options in (['--first-spawn-copies', '1'],
                        ['--first-spawns', '2', '--workload', 'startup', '--concurrency', '1'],
                        ['--first-spawns', '2', '--cpu-workers', '1'],
                        ['--first-spawns', '2', '--build-slots', '1'],
                        ['--first-spawns', '2', '--capture-live'],
                        ['--first-spawns', '-1'], ['--first-spawns', '257'],
                        ['--first-spawns', '1', '--first-spawn-copies', '11']):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                runner.arguments(['--output', str(self.root), *options])

    def test_main_runs_first_spawns_instead_of_the_follow_test(self):
        test = self.fake_test('main-test')
        cli = self.milestone_gwi('main-gwi')
        # build() requires binaries under its own target directory; stand in for it.
        with patch.object(runner, 'build', return_value={'cli_test': test, 'gwi': cli}), \
                contextlib.redirect_stdout(io.StringIO()):
            output = self.root / 'main-out'
            status = runner.main(['--output', str(output), '--features', 'default', '--first-spawns', '2'])
        self.assertEqual(status, 0)
        summary = json.loads((output / 'summary.json').read_text())
        self.assertEqual(len(summary['first_spawns']), 1)
        self.assertEqual(summary['repetitions'], [])
        self.assertFalse(any(r['role'] == 'focused' for r in summary['commands']))

    def test_argument_bounds(self):
        for options in (['--run-timeout', 'nan'], ['--max-seconds', 'inf'], ['--repetitions', '0'],
                        ['--cpu-workers', '-1'], ['--workload', 'startup'], ['--concurrency', '1'],
                        ['--synthetic-delay', '1'], ['--capture-live', '--synthetic-delay', 'nan'],
                        ['--capture-after', '7'], ['--capture-timeout', '7'],
                        ['--lib-threads', '0'], ['--build-jobs', '0'], ['--build-slots', '-1'],
                        ['--workload', 'lib']):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                runner.arguments(['--output', str(self.root), *options])


if __name__ == '__main__':
    unittest.main()
