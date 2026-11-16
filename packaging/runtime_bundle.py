"""Keep signed macOS runtime resources immutable after first use."""
import hashlib
import os
from pathlib import Path
import shutil
import stat
import tarfile
import tempfile


def _asset_manifest(root: Path):
    """Fingerprint assets without following guest or library symlinks."""
    result = {}

    def record(path):
        mode = path.lstat().st_mode
        name = str(path.relative_to(root))
        if stat.S_ISLNK(mode):
            result[name] = ('link', os.readlink(path))
        elif stat.S_ISDIR(mode):
            result[name] = ('directory', stat.S_IMODE(mode))
        elif stat.S_ISREG(mode):
            digest = hashlib.sha256()
            with path.open('rb') as source:
                for chunk in iter(lambda: source.read(1024 * 1024), b''):
                    digest.update(chunk)
            result[name] = ('file', stat.S_IMODE(mode), digest.hexdigest())
        else:
            raise ValueError(f'Unsupported runtime asset: {path}')

    if root.is_symlink():
        raise ValueError(f'Runtime asset root must not be a symlink: {root}')
    record(root)
    if root.is_dir():
        def fail(error):
            raise error
        for directory, directories, files in os.walk(root, followlinks=False, onerror=fail):
            for name in directories + files:
                record(Path(directory) / name)
    return result


def validate_matching_runtimes(cli: Path, engine: Path):
    """Both host binaries must ship the same guest, VMM libraries and disk seeds.

    Matching version labels alone do not establish compatibility between builds
    from different branches. This checks the shared assets before signing.
    """
    groups = [('lib',), ('agent-rootfs', 'agent-rootfs.tar.zst', 'agent-rootfs.tar.gz', 'agent-rootfs.tar'),
              ('storage-template.ext4', 'storage-template.ext4.zst'),
              ('overlay-template.ext4', 'overlay-template.ext4.zst')]
    for alternatives in groups:
        left = {name: _asset_manifest(cli / name) for name in alternatives
                if (cli / name).exists() or (cli / name).is_symlink()}
        right = {name: _asset_manifest(engine / name) for name in alternatives
                 if (engine / name).exists() or (engine / name).is_symlink()}
        if not left or not right or left != right:
            raise ValueError(f'CLI and engine runtime assets differ: {alternatives[0]}; '
                             'rebuild both distributions with the same runtime assets.')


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
        def cache_root(member):
            # The engine writes .extracted before publishing this root. A
            # sealed root prevents that marker and makes later calls try to
            # replace the unmarked cache; guest files/subdirs keep their modes.
            if member.name == '.' and member.isdir():
                member.mode |= stat.S_IWUSR
            return member
        with tarfile.open(archive, 'w:gz', dereference=False) as output:
            output.add(guest, arcname='.', filter=cache_root)
        archive.replace(root / 'agent-rootfs.tar.gz')
    # Input distributions may already be sealed. Make only these consumed
    # directories removable after archiving their original modes; never follow
    # a guest symlink into the host filesystem.
    for directory, _, _ in os.walk(guest, followlinks=False):
        path = Path(directory)
        path.chmod(stat.S_IMODE(path.stat().st_mode) | stat.S_IWUSR)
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
