"""Verify every host Mach-O slice and library dependency before sealing Studio."""
import mmap
from pathlib import Path
import plistlib
import struct

MAGIC = {bytes.fromhex(value) for value in (
    'feedface', 'cefaedfe', 'feedfacf', 'cffaedfe',
    'cafebabe', 'bebafeca', 'cafebabf', 'bfbafeca')}
CPU = {0x0100000c: 'arm64', 0x01000007: 'x86_64'}
FAT = {bytes.fromhex(magic): (endian, layout) for magic, endian, layout in (
    ('cafebabe', '>', 'IIIII'), ('bebafeca', '<', 'IIIII'),
    ('cafebabf', '>', 'IIQQII'), ('bfbafeca', '<', 'IIQQII'))}
THIN = {bytes.fromhex(magic): (endian, size) for magic, endian, size in (
    ('cefaedfe', '<', 28), ('feedface', '>', 28),
    ('cffaedfe', '<', 32), ('feedfacf', '>', 32))}


def slices(data):
    """Decode bounded load commands; never execute a bundled tool to inspect it."""
    magic = bytes(data[:4])
    if magic in FAT:
        endian, layout = FAT[magic]
        count, = struct.unpack_from(endian + 'I', data, 4)
        size = struct.calcsize(endian + layout)
        boundary = 8 + count * size
        if not count or boundary > len(data):
            raise ValueError('Invalid universal binary header')
        result, ranges = {}, []
        for index in range(count):
            cpu, _, offset, length, *_ = struct.unpack_from(endian + layout, data, 8 + index * size)
            if offset < boundary or not length or offset + length > len(data):
                raise ValueError('Invalid universal binary slice')
            if any(offset < end and start < offset + length for start, end in ranges):
                raise ValueError('Overlapping universal binary slices')
            ranges.append((offset, offset + length))
            if bytes(data[offset:offset + 4]) in FAT:
                raise ValueError('Nested universal binary')
            parsed = slices(data[offset:offset + length])
            if len(parsed) != 1 or CPU.get(cpu) not in parsed or result.keys() & parsed.keys():
                raise ValueError('Inconsistent universal binary architecture')
            result.update(parsed)
        return result
    if magic not in THIN:
        raise ValueError('Not a Mach-O binary')
    endian, cursor = THIN[magic]
    if len(data) < cursor:
        raise ValueError('Truncated Mach-O header')
    cpu, _, kind, count, length = struct.unpack_from(endian + 'IIIII', data, 4)
    end = cursor + length
    if cpu not in CPU or kind not in (2, 6, 8) or end > len(data) or count > length // 8:
        raise ValueError('Unsupported architecture or invalid host load commands')
    versions, dependencies, rpaths = [], [], []
    for _ in range(count):
        command, size = struct.unpack_from(endian + 'II', data, cursor)
        if size < 8 or cursor + size > end:
            raise ValueError('Invalid load command length')
        command &= 0x7fffffff
        if command == 0x32:
            if size < 24:
                raise ValueError('Truncated build version')
            platform, version = struct.unpack_from(endian + 'II', data, cursor + 8)
            if platform != 1:
                raise ValueError('Host binary targets a platform other than macOS')
            versions.append(version)
        elif command == 0x24:
            if size < 16:
                raise ValueError('Truncated minimum macOS version')
            versions.append(struct.unpack_from(endian + 'I', data, cursor + 8)[0])
        elif command in (0xc, 0x18, 0x1f, 0x20, 0x23, 0x1c):
            minimum = 12 if command == 0x1c else 24
            if size < minimum:
                raise ValueError('Truncated library load command')
            offset, = struct.unpack_from(endian + 'I', data, cursor + 8)
            if offset < minimum or offset >= size:
                raise ValueError('Invalid library path offset')
            raw = bytes(data[cursor + offset:cursor + size])
            if b'\0' not in raw:
                raise ValueError('Unterminated library path')
            value = raw.split(b'\0', 1)[0].decode('utf-8')
            if not value:
                raise ValueError('Empty library path')
            (rpaths if command == 0x1c else dependencies).append(value)
        cursor += size
    if cursor != end or not versions:
        raise ValueError('Missing or invalid macOS deployment target')
    return {CPU[cpu]: {'kind': kind, 'minimum': max(versions),
                       'dependencies': dependencies, 'rpaths': rpaths}}


def display(version):
    return f'{version >> 16}.{(version >> 8) & 255}.{version & 255}'


def version_number(value):
    try:
        parts = [int(part) for part in value.split('.')]
        if not 1 <= len(parts) <= 3 or not 0 < parts[0] < 65536 or any(not 0 <= p < 256 for p in parts[1:]):
            raise ValueError()
        major, minor, patch = parts + [0] * (3 - len(parts))
        return (major << 16) | (minor << 8) | patch
    except (ValueError, AttributeError):
        raise ValueError('Invalid minimum macOS version') from None


def system_library(path):
    return str(path).startswith(('/usr/lib/', '/System/Library/'))


def inspect_bundle(app, require_declaration=True):
    app = app.resolve(strict=True)
    inventory = {}
    for path in app.rglob('*'):
        if path.is_symlink():
            if not path.resolve(strict=True).is_relative_to(app):
                raise ValueError(f'External bundle symlink: {path}')
            continue
        if not path.is_file():
            continue
        with path.open('rb') as stream:
            if stream.read(4) not in MAGIC:
                continue
            with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
                try:
                    inventory[path] = slices(data)
                except (ValueError, struct.error) as error:
                    raise ValueError(f'{path.relative_to(app)}: {error}') from error
    main = app / 'Contents/MacOS/smol-studio'
    if main not in inventory:
        raise ValueError('Missing Studio Mach-O executable')
    architectures = set(inventory[main])
    minimum = 0
    for path, variants in inventory.items():
        if not architectures <= variants.keys():
            raise ValueError(f'Architecture mismatch: {path.relative_to(app)} lacks {sorted(architectures - variants.keys())}')
        minimum = max(minimum, *(variant['minimum'] for variant in variants.values()))

    def expand(value, loader, executable):
        for prefix, parent in (('@loader_path', loader.parent), ('@executable_path', executable.parent)):
            if value == prefix or value.startswith(prefix + '/'):
                path = parent / value[len(prefix):].lstrip('/')
                break
        else:
            path = Path(value)
            if not path.is_absolute() or not system_library(path.resolve()):
                raise ValueError(f'External or unresolved library path in {loader.relative_to(app)}: {value}')
        path = path.resolve()
        if not path.is_relative_to(app) and not system_library(path):
            raise ValueError(f'External library path in {loader.relative_to(app)}: {value}')
        return path

    def walk(path, executable, arch, inherited, ancestors):
        if path in ancestors:
            return
        variant = inventory[path][arch]
        rpaths = [(value, path, executable) for value in variant['rpaths']] + inherited
        for dependency in variant['dependencies']:
            if dependency.startswith('@rpath/'):
                target = None
                for value, loader, owner in rpaths:
                    candidate = (expand(value, loader, owner) / dependency[7:]).resolve()
                    if candidate in inventory or system_library(candidate):
                        target = candidate
                        break
                if target is None:
                    raise ValueError(f'Missing @rpath library for {path.relative_to(app)}: {dependency}')
            else:
                target = expand(dependency, path, executable)
            if system_library(target):
                continue
            if target not in inventory or arch not in inventory[target]:
                raise ValueError(f'Missing bundled {arch} library for {path.relative_to(app)}: {dependency}')
            walk(target, executable, arch, rpaths, ancestors | {path})

    for path, variants in inventory.items():
        executable = path if next(iter(variants.values()))['kind'] == 2 else main
        # VM libraries also load through dlopen; validate that closure even
        # though the GUI has no static load command naming the VMM.
        for directory, name in (('runtime', 'smol-bin'), ('engine', 'smolvm-bin')):
            root = app / 'Contents/Resources' / directory
            if path.is_relative_to(root):
                executable = root / name
                if executable not in inventory:
                    raise ValueError(f'Missing bundled VM executable: {name}')
                break
        for arch in architectures:
            inherited = [] if path == executable else [(v, executable, executable) for v in inventory[executable][arch]['rpaths']]
            walk(path, executable, arch, inherited, set())
    info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
    if require_declaration and version_number(info.get('LSMinimumSystemVersion')) < minimum:
        raise ValueError(f'Bundle requires macOS {display(minimum)} but declares an older minimum')
    return {'minimum_macos': display(minimum), 'architectures': sorted(architectures),
            'code_files': len(inventory), 'components': {
                str(path.relative_to(app)): {arch: display(data['minimum']) for arch, data in variants.items()}
                for path, variants in inventory.items()}}
