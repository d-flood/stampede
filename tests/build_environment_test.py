from contextlib import contextmanager
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import fcntl

from scripts.build_environment import build_environment, prune_build, prune_temporary


@contextmanager
def active_child(**markers):
    # Linux can expose an empty /proc/<pid>/environ until the child finishes exec.
    with subprocess.Popen(
        [sys.executable, '-c', 'import sys; print("ready", flush=True); sys.stdin.read()'],
        env=os.environ | markers, start_new_session=True,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as child:
        if child.stdout.readline() != 'ready\n':
            raise RuntimeError('child exited before startup')
        yield child


class TemporaryStorage(unittest.TestCase):
    def test_stale_runs_are_removed_while_active_runs_and_sources_survive(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            (target / 'tmp').mkdir()
            stale = target / 'tmp/stampede-e2e-abandoned'
            source = target / 'tmp/source'
            stale.mkdir()
            source.mkdir()
            os.utime(stale, (1, 1))
            os.utime(source, (1, 1))
            prune_temporary(target)
            with build_environment(target, 'stampede-rebuild-') as environment:
                active = Path(environment['TMPDIR'])
                os.utime(active, (1, 1))
                prune_temporary(target)
                self.assertFalse(stale.exists())
                self.assertTrue(active.exists())
                self.assertTrue(source.exists())
            self.assertFalse(active.exists())

    def test_an_active_child_keeps_its_scratch_after_its_parent_loses_the_lease(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            scratch = target / 'tmp/stampede-e2e-live-child'
            scratch.mkdir(parents=True)
            os.utime(scratch, (1, 1))
            with active_child(STAMPEDE_BUILD_SCRATCH=str(scratch)) as child:
                prune_temporary(target)
                self.assertIsNone(child.poll())
                self.assertTrue(scratch.exists())
            os.utime(scratch, (1, 1))
            prune_temporary(target)
            self.assertFalse(scratch.exists())

    def test_cleanup_stops_detached_children_without_touching_other_runs(self):
        cleanup = Path(__file__).resolve().parents[1] / 'scripts/check_cleanup.py'
        with tempfile.TemporaryDirectory() as marker, active_child(STAMPEDE_E2E_ROOT=marker) as detached, active_child() as unrelated:
            subprocess.run([sys.executable, cleanup, marker], check=True, timeout=5)
            self.assertLess(detached.wait(timeout=3), 0)
            self.assertIsNone(unrelated.poll())

    def test_symlinks_never_make_external_directories_disposable(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / 'target'
            (target / 'tmp').mkdir(parents=True)
            source = Path(directory) / 'source'
            source.mkdir()
            (source / 'keep').touch()
            (target / 'tmp/stampede-e2e-link').symlink_to(source, target_is_directory=True)
            os.utime(source, (1, 1))
            prune_temporary(target)
            self.assertTrue((source / 'keep').exists())


def make(path, old=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.touch()
    if old:
        os.utime(path, (1, 1))
    return path


class BuildStorage(unittest.TestCase):
    def test_builds_leave_cache_pruning_to_explicit_maintenance(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            artifact = make(target / 'debug/deps/libold-aaaaaaaaaaaaaaaa.rlib', old=True)
            (target / 'debug/.fingerprint').mkdir()
            stale = target / 'tmp/stampede-e2e-abandoned'
            stale.mkdir(parents=True)
            os.utime(stale, (1, 1))
            with build_environment(target, 'stampede-e2e-'):
                self.assertTrue(artifact.exists())
                self.assertTrue(stale.exists())
            prune_temporary(target)
            prune_build(target)
            self.assertFalse(artifact.exists())
            self.assertFalse(stale.exists())

    def test_units_unused_for_a_week_are_removed_whole_while_used_ones_survive(self):
        with tempfile.TemporaryDirectory() as directory:
            profile = Path(directory) / 'debug'
            stale = [
                make(profile / 'deps/libold-aaaaaaaaaaaaaaaa.rlib', old=True),
                make(profile / '.fingerprint/old-aaaaaaaaaaaaaaaa/lib-old', old=True),
                make(profile / 'build/old-aaaaaaaaaaaaaaaa/output', old=True),
                make(profile / 'incremental/old-1cm7ce2qlkj48/s-old', old=True),
                make(profile / 'oikonomos', old=True),
                make(profile / 'deps/new-bbbbbbbbbbbbbbbb.tmp1a2b', old=True),
            ]
            kept = [
                make(profile / 'deps/libnew-bbbbbbbbbbbbbbbb.rlib'),
                make(profile / '.fingerprint/new-bbbbbbbbbbbbbbbb/lib-new', old=True),
                make(profile / 'incremental/new-25eedo906ch0z/s-new'),
                make(profile / 'stampede'),
            ]
            for path in [profile / '.fingerprint/old-aaaaaaaaaaaaaaaa', profile / 'build/old-aaaaaaaaaaaaaaaa', profile / 'incremental/old-1cm7ce2qlkj48']:
                os.utime(path, (1, 1))
            prune_build(Path(directory))
            self.assertEqual([path for path in stale if path.exists()], [])
            self.assertFalse((profile / '.fingerprint/old-aaaaaaaaaaaaaaaa').exists())
            self.assertEqual([path for path in kept if not path.exists()], [])

    def test_a_profile_cargo_is_building_is_left_alone(self):
        with tempfile.TemporaryDirectory() as directory:
            profile = Path(directory) / 'release'
            stale = make(profile / 'deps/libold-aaaaaaaaaaaaaaaa.rlib', old=True)
            (profile / '.fingerprint').mkdir()
            with (profile / '.cargo-lock').open('a') as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                prune_build(Path(directory))
            self.assertTrue(stale.exists())


if __name__ == '__main__':
    unittest.main()
