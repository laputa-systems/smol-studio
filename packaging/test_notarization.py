from contextlib import ExitStack
import json
import plistlib
import struct
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import notarization
import release_macos as release

SUBMISSION = '12345678-1234-1234-1234-123456789abc'


def reply(status=None):
    value = {'id': SUBMISSION}
    if status:
        value['status'] = status
    return subprocess.CompletedProcess([], 0, json.dumps(value).encode(), b'')


class SubmissionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.image = self.root / 'installer.dmg'
        self.image.write_bytes(b'signed installer fixture')
        self.evidence = self.root / 'notarization.json'

    def test_wait_timeout_resumes_the_same_submission_without_uploading(self):
        calls = []
        def first(args, **kwargs):
            calls.append(args)
            if 'submit' in args:
                self.assertNotIn('--wait', args)
                return reply()
            self.assertEqual(json.loads(self.evidence.read_text())['id'], SUBMISSION)
            raise subprocess.TimeoutExpired(args, 1250)
        with self.assertRaises(subprocess.TimeoutExpired):
            notarization.accepted(self.image, 'profile', self.evidence, first)
        def resumed(args, **kwargs):
            calls.append(args)
            self.assertIn('wait', args)
            self.assertIn(SUBMISSION, args)
            return reply('Accepted')
        self.assertEqual(notarization.accepted(self.image, 'profile', self.evidence, resumed), SUBMISSION)
        self.assertEqual(sum('submit' in call for call in calls), 1)
        self.assertEqual(notarization.accepted(self.image, 'profile', self.evidence,
                         lambda *args, **kwargs: self.fail('Accepted work must not poll again')), SUBMISSION)

    def test_ambiguous_submission_failure_is_not_retried(self):
        def interrupted(args, **kwargs):
            raise subprocess.TimeoutExpired(args, 1250)
        with self.assertRaises(subprocess.TimeoutExpired):
            notarization.accepted(self.image, 'profile', self.evidence, interrupted)
        with self.assertRaisesRegex(ValueError, 'outcome is unknown'):
            notarization.accepted(self.image, 'profile', self.evidence,
                                 lambda *args, **kwargs: self.fail('Never submit again automatically'))

    def test_submission_id_in_failed_response_is_recoverable(self):
        def interrupted(args, **kwargs):
            raise subprocess.CalledProcessError(1, args, output=reply().stdout)
        with self.assertRaises(subprocess.CalledProcessError):
            notarization.accepted(self.image, 'profile', self.evidence, interrupted)
        def resumed(args, **kwargs):
            self.assertIn('wait', args)
            return reply('Accepted')
        self.assertEqual(notarization.accepted(self.image, 'profile', self.evidence, resumed), SUBMISSION)

    def test_changed_installer_never_reuses_an_accepted_submission(self):
        notarization.accepted(self.image, 'profile', self.evidence,
                             lambda *args, **kwargs: reply('Accepted'))
        self.image.write_bytes(b'another build')
        with self.assertRaisesRegex(ValueError, 'installer changed'):
            notarization.accepted(self.image, 'profile', self.evidence,
                                 lambda *args, **kwargs: self.fail('Changed artifact must not reach Apple'))

    def test_rejected_submission_stays_rejected_without_reupload(self):
        with self.assertRaises(ValueError):
            notarization.accepted(self.image, 'profile', self.evidence,
                                 lambda *args, **kwargs: reply('Invalid'))
        with self.assertRaisesRegex(ValueError, 'Apple rejected'):
            notarization.accepted(self.image, 'profile', self.evidence,
                                 lambda *args, **kwargs: self.fail('Do not retry rejected work'))

    def test_nonzero_rejection_retains_terminal_status(self):
        def rejected(args, **kwargs):
            if 'submit' in args:
                return reply()
            raise subprocess.CalledProcessError(1, args, output=reply('Invalid').stdout)
        with self.assertRaises(subprocess.CalledProcessError):
            notarization.accepted(self.image, 'profile', self.evidence, rejected)
        self.assertEqual(json.loads(self.evidence.read_text())['status'], 'Invalid')
        with self.assertRaisesRegex(ValueError, 'Apple rejected'):
            notarization.accepted(self.image, 'profile', self.evidence,
                                 lambda *args, **kwargs: self.fail('Terminal rejection must not poll again'))

    def test_concurrent_worker_is_refused_and_stale_lock_file_does_not_block(self):
        lock = self.evidence.with_suffix('.lock')
        with notarization.exclusive(lock):
            with self.assertRaisesRegex(ValueError, 'Another process'):
                notarization.accepted(self.image, 'profile', self.evidence,
                                     lambda *args, **kwargs: self.fail('Concurrent upload'))
        self.assertTrue(lock.exists())
        self.assertEqual(notarization.accepted(self.image, 'profile', self.evidence,
                         lambda *args, **kwargs: reply('Accepted')), SUBMISSION)


class ReleaseRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        root = Path(self.temporary.name)
        self.work = root / 'work'
        self.app = self.work / 'contents/Smol Studio.app'
        self.app.mkdir(parents=True)
        (self.app / 'owned').write_text('signed application fixture')
        binary = self.app / 'Contents/MacOS/smol-studio'
        binary.parent.mkdir(parents=True)
        binary.write_bytes(struct.pack('<IIIIIIII', 0xfeedfacf, 0x0100000c, 0, 2, 1, 24, 0, 0)
                           + struct.pack('<IIIIII', 0x32, 24, 1, 11 << 16, 27 << 16, 0))
        (self.app / 'Contents/Info.plist').write_bytes(plistlib.dumps({'LSMinimumSystemVersion': '11.0'}))
        self.image = self.work / 'installer.dmg'
        self.image.write_bytes(b'signed image fixture')
        self.output = root / 'release'
        self.state = {'release_id': 'owned-release', 'version': '0.1.0', 'architecture': 'arm64',
                      'team': 'ABCDEFGHIJ', 'certificate': 'A' * 40,
                      'image': self.image.name, 'image_sha256': notarization.digest(self.image),
                      'app_manifest_sha256': release.manifest_digest(self.app), 'output': str(self.output)}
        notarization.save(self.work / 'release-state.json', self.state)
        self.calls = []
        stack = ExitStack()
        self.addCleanup(stack.close)
        # Real native signing/mount behavior is covered separately. These
        # fixtures exercise interrupted orchestration and artifact publication.
        stack.enter_context(patch.object(release.sys, 'platform', 'darwin'))
        stack.enter_context(patch.object(release, 'verify_identity'))
        stack.enter_context(patch.object(release, 'verify_image'))
        stack.enter_context(patch.object(release, 'publish_directory', lambda source, target: source.rename(target)))

    def accepted(self, args, **kwargs):
        self.calls.append(args)
        if 'staple' in args:
            Path(args[-1]).write_bytes(b'signed image fixture plus ticket')
        return reply('Accepted')

    def test_interrupted_stapling_keeps_original_and_recovery_publishes_once(self):
        def interrupted(args, **kwargs):
            if 'staple' in args:
                Path(args[-1]).write_bytes(b'partial ticket')
                raise subprocess.CalledProcessError(1, args)
            return self.accepted(args, **kwargs)
        with self.assertRaises(subprocess.CalledProcessError):
            release.resume(self.work, 'profile', interrupted)
        self.assertFalse(self.output.exists())
        self.assertEqual(notarization.digest(self.image), self.state['image_sha256'])
        artifact = release.resume(self.work, 'profile', self.accepted)
        self.assertEqual(artifact.read_bytes(), b'signed image fixture plus ticket')
        self.assertEqual(sum('submit' in call for call in self.calls), 1)
        self.assertFalse(self.image.exists())
        self.assertFalse(self.app.exists())
        self.assertEqual(release.resume(self.work, 'profile',
                         lambda *args, **kwargs: self.fail('Published work should not run tools')), artifact)
        artifact.write_bytes(b'changed after publication')
        with self.assertRaises(ValueError):
            release.resume(self.work, 'profile', self.accepted)

    def test_change_while_apple_is_processing_never_publishes(self):
        def changed(args, **kwargs):
            if 'wait' in args:
                self.image.write_bytes(b'changed during wait')
            return self.accepted(args, **kwargs)
        with self.assertRaisesRegex(ValueError, 'installer changed'):
            release.resume(self.work, 'profile', changed)
        self.assertFalse(self.output.exists())
        self.assertFalse(any('staple' in call for call in self.calls))

    def test_ticket_and_gatekeeper_failures_never_publish(self):
        for failure in ['validate', 'spctl']:
            def failed(args, **kwargs):
                if failure in args:
                    raise subprocess.CalledProcessError(1, args)
                return self.accepted(args, **kwargs)
            with self.assertRaises(subprocess.CalledProcessError):
                release.resume(self.work, 'profile', failed)
            self.assertFalse(self.output.exists())
            self.assertEqual(notarization.digest(self.image), self.state['image_sha256'])
        self.assertEqual(sum('submit' in call for call in self.calls), 1)


@unittest.skipUnless(sys.platform == 'darwin', 'requires macOS renamex_np')
class NativePublicationTests(unittest.TestCase):
    def test_atomic_publication_never_replaces_an_existing_empty_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'ready'
            target = root / 'release'
            source.mkdir()
            target.mkdir()
            (source / 'artifact').write_text('verified')
            with self.assertRaises(FileExistsError):
                release.publish_directory(source, target)
            self.assertEqual(list(target.iterdir()), [])
            self.assertTrue((source / 'artifact').exists())
            target.rmdir()
            release.publish_directory(source, target)
            self.assertEqual((target / 'artifact').read_text(), 'verified')


if __name__ == '__main__':
    unittest.main()
