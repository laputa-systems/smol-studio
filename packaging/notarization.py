"""Durable submission tracking: a timeout never means upload the app again."""
from contextlib import contextmanager
import hashlib
import json
import os
import subprocess
import tempfile
import uuid


def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b''):
            value.update(chunk)
    return value.hexdigest()


def save(path, value):
    descriptor, temporary = tempfile.mkstemp(prefix='.' + path.name, dir=path.parent)
    try:
        with os.fdopen(descriptor, 'w') as stream:
            json.dump(value, stream, indent=2)
            stream.write('\n')
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        if os.name != 'nt':
            directory = os.open(path.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


@contextmanager
def exclusive(path):
    # An OS lock is released if the process crashes; the persistent lock file
    # alone is never evidence that another process is still running.
    with path.open('a+b') as stream:
        if os.name == 'nt':
            import msvcrt
            if stream.tell() == 0:
                stream.write(b'0')
                stream.flush()
            stream.seek(0)
            lock = lambda: msvcrt.locking(stream.fileno(), msvcrt.LK_NBLCK, 1)
            unlock = lambda: msvcrt.locking(stream.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            lock = lambda: fcntl.flock(stream.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            unlock = lambda: fcntl.flock(stream.fileno(), fcntl.LOCK_UN)
        try:
            lock()
        except OSError as error:
            raise ValueError('Another process is already using this release workspace.') from error
        try:
            yield
        finally:
            unlock()


def accepted(image, profile, evidence, execute):
    """Submit once, durably store the UUID, and resume waiting for that UUID."""
    with exclusive(evidence.with_suffix('.lock')):
        checksum = digest(image)
        if evidence.exists():
            record = json.loads(evidence.read_text())
            if record.get('sha256') != checksum or record.get('image') != image.name:
                raise ValueError('The submitted installer changed; refusing to reuse its notarization.')
            if not record.get('id'):
                raise ValueError('Submission outcome is unknown; inspect notarytool history before retrying, not another upload.')
        else:
            record = {'image': image.name, 'sha256': checksum, 'status': 'Submitting'}
            save(evidence, record)
            # No --wait here: save the returned ID before any prolonged polling.
            try:
                raw = execute(['xcrun', 'notarytool', 'submit', image,
                               '--keychain-profile', profile,
                               '--output-format', 'json'], timeout=1250).stdout
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
                try:
                    submission = str(uuid.UUID(json.loads(error.stdout or b'{}')['id']))
                except (ValueError, KeyError, TypeError):
                    pass
                else:
                    record.update(id=submission, status='Submitted')
                    save(evidence, record)
                raise
            reply = json.loads(raw)
            record.update(id=str(uuid.UUID(reply['id'])), status='Submitted')
            save(evidence, record)
        submission = str(uuid.UUID(record['id']))
        if record['status'] == 'Accepted':
            return submission
        if record['status'] == 'Invalid':
            raise ValueError('Apple rejected this submission; inspect notarytool log ' + submission)
        # Failure or timeout preserves the previously saved UUID and checksum.
        try:
            raw = execute(['xcrun', 'notarytool', 'wait', submission,
                           '--keychain-profile', profile, '--timeout', '20m',
                           '--output-format', 'json'], timeout=1250).stdout
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            try:
                reply = json.loads(error.stdout or b'{}')
                if reply.get('id', submission) == submission and reply.get('status') in ('Accepted', 'Invalid'):
                    record['status'] = reply['status']
                    save(evidence, record)
            except (ValueError, TypeError):
                pass
            raise
        reply = json.loads(raw)
        if reply.get('id', submission) != submission:
            raise ValueError('Apple returned a different notarization submission ID.')
        record['status'] = reply.get('status', 'Unknown')
        save(evidence, record)
        if record['status'] != 'Accepted':
            raise ValueError('Apple has not accepted notarization ' + submission + '; resume this workspace later.')
        return submission
