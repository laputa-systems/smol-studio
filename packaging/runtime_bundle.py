"""Keep signed macOS runtime resources immutable after first use."""
import os
from pathlib import Path
import shutil
import stat
import tarfile
import tempfile


def validate_disk_templates(root: Path):
    """Require the assets needed to create and checkpoint machines without mkfs."""
    for name in ('storage-template.ext4', 'overlay-template.ext4'):
        candidates = (root / name, root / (name + '.zst'))
        if not any(path.is_file() and path.stat().st_size > 0 for path in candidates):
            raise ValueError(f'Runtime bundle {root.name} is missing a nonempty {name} or {name}.zst')


def archive_guest_rootfs(root: Path):
    """Keep guest symlinks inside an archive, where macOS cannot mistake them for host links.

    The engine already discovers this archive beside its executable and extracts
    it into the user cache, preserving the Linux filesystem's links and modes.
    """
    guest = root / 'agent-rootfs'
    if guest.is_symlink():
        raise ValueError('The guest rootfs must be a real directory.')
    if not guest.is_dir():
        if any((root / name).is_file() and (root / name).stat().st_size > 0 for name in
               ('agent-rootfs.tar.zst', 'agent-rootfs.tar.gz', 'agent-rootfs.tar')):
            return
        raise ValueError('The runtime bundle has no guest rootfs.')
    with tempfile.TemporaryDirectory(dir=root) as temporary:
        archive = Path(temporary) / 'agent-rootfs.tar.gz'
        with tarfile.open(archive, 'w:gz', dereference=False) as output:
            output.add(guest, arcname='.')
        archive.replace(root / 'agent-rootfs.tar.gz')
    shutil.rmtree(guest)


def seal_runtime(root: Path):
    """Force runtime disk-template expansion to use its existing user-cache fallback.

    Never follow guest filesystem symlinks: their absolute targets belong to
    the guest, not to the host running the packager.
    """
    if root.is_symlink() or not root.is_dir():
        raise ValueError('A runtime bundle must be a real directory.')
    for directory, subdirectories, files in os.walk(root, topdown=False, followlinks=False):
        for name in files + subdirectories:
            path = Path(directory) / name
            if not path.is_symlink():
                path.chmod(stat.S_IMODE(path.stat().st_mode) & ~0o222)
    root.chmod(stat.S_IMODE(root.stat().st_mode) & ~0o222)
