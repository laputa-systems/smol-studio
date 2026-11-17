import plistlib
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

from macos_compatibility import inspect_bundle, slices


def fixture(cpu=0x0100000c, minimum=11, kind=2, dependencies=(), rpaths=()):
    commands = [struct.pack('<IIIIII', 0x32, 24, 1, minimum << 16, 27 << 16, 0)]
    for command, values, offset in [(0xc, dependencies, 24), (0x8000001c, rpaths, 12)]:
        for value in values:
            value = value.encode() + b'\0'
            size = (offset + len(value) + 7) // 8 * 8
            commands.append(struct.pack('<III', command, size, offset) + bytes(offset - 12) + value + bytes(size - offset - len(value)))
    return struct.pack('<IIIIIIII', 0xfeedfacf, cpu, 0, kind, len(commands), sum(map(len, commands)), 0, 0) + b''.join(commands)


class CompatibilityTests(unittest.TestCase):
    def test_all_slices_require_macos_and_bounded_load_commands(self):
        arm = fixture()
        intel = fixture(cpu=0x01000007, minimum=12)
        universal = struct.pack('>II', 0xcafebabe, 2)
        universal += struct.pack('>IIIII', 0x0100000c, 0, 48, len(arm), 0)
        universal += struct.pack('>IIIII', 0x01000007, 0, 48 + len(arm), len(intel), 0)
        self.assertEqual(set(slices(universal + arm + intel)), {'arm64', 'x86_64'})
        broken = bytearray(arm)
        struct.pack_into('<I', broken, 40, 2)  # iOS, not macOS
        with self.assertRaisesRegex(ValueError, 'other than macOS'):
            slices(broken)
        with self.assertRaises((ValueError, struct.error)):
            slices(arm[:-1])
        overlapping = bytearray(universal + arm + intel)
        struct.pack_into('>I', overlapping, 36, 48)
        with self.assertRaisesRegex(ValueError, 'Overlapping'):
            slices(overlapping)

    def test_bundle_catches_the_runtime_floor_wrong_architecture_and_external_library(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / 'Smol Studio.app'
            main = app / 'Contents/MacOS/smol-studio'
            lib = app / 'Contents/MacOS/libfixture.dylib'
            main.parent.mkdir(parents=True)
            main.write_bytes(fixture(dependencies=['@rpath/libfixture.dylib'], rpaths=['@loader_path']))
            lib.write_bytes(fixture(kind=6, minimum=13))
            info = app / 'Contents/Info.plist'
            info.write_bytes(plistlib.dumps({'LSMinimumSystemVersion': '11.0'}))
            with self.assertRaisesRegex(ValueError, 'requires macOS 13'):
                inspect_bundle(app)
            report = inspect_bundle(app, require_declaration=False)
            self.assertEqual(report['minimum_macos'], '13.0.0')
            info.write_bytes(plistlib.dumps({'LSMinimumSystemVersion': report['minimum_macos']}))
            self.assertEqual(inspect_bundle(app)['code_files'], 2)
            lib.write_bytes(fixture(kind=6, cpu=0x01000007))
            with self.assertRaisesRegex(ValueError, 'Architecture mismatch'):
                inspect_bundle(app)
            lib.write_bytes(fixture(kind=6, dependencies=['/opt/homebrew/lib/libdependency.dylib']))
            with self.assertRaisesRegex(ValueError, 'External'):
                inspect_bundle(app)
            lib.write_bytes(fixture(kind=6, rpaths=['/opt/homebrew/lib']))
            self.assertEqual(inspect_bundle(app)['code_files'], 2)  # Unused search paths are not dependencies.
            lib.write_bytes(fixture(kind=6, dependencies=['@rpath/missing.dylib'], rpaths=['/opt/homebrew/lib']))
            with self.assertRaisesRegex(ValueError, 'External'):
                inspect_bundle(app)
            lib.unlink()
            with self.assertRaisesRegex(ValueError, 'Missing @rpath'):
                inspect_bundle(app)

    def test_dlopen_runtime_uses_its_own_executable_and_rejects_missing_library(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / 'Smol Studio.app'
            main = app / 'Contents/MacOS/smol-studio'
            runtime = app / 'Contents/Resources/runtime'
            main.parent.mkdir(parents=True)
            (runtime / 'lib').mkdir(parents=True)
            main.write_bytes(fixture())
            (app / 'Contents/Info.plist').write_bytes(plistlib.dumps({'LSMinimumSystemVersion': '11'}))
            (runtime / 'smol-bin').write_bytes(fixture(rpaths=['@executable_path/lib']))
            (runtime / 'lib/libkrun.dylib').write_bytes(fixture(kind=6, dependencies=['@rpath/libguest.dylib']))
            (runtime / 'lib/libguest.dylib').write_bytes(fixture(kind=6))
            self.assertEqual(inspect_bundle(app)['code_files'], 4)
            (runtime / 'lib/libguest.dylib').unlink()
            with self.assertRaisesRegex(ValueError, 'Missing @rpath'):
                inspect_bundle(app)


@unittest.skipUnless(sys.platform == 'darwin', 'requires native Mach-O compiler and loader')
class NativeCompatibilityTests(unittest.TestCase):
    def test_native_library_closure_remains_valid_after_app_relocation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / 'Smol Studio.app'
            binaries = app / 'Contents/MacOS'
            binaries.mkdir(parents=True)
            library_source, source = root / 'lib.c', root / 'main.c'
            library_source.write_text('int answer(void) { return 42; }\n')
            source.write_text('extern int answer(void); int main(void) { return answer() == 42 ? 0 : 1; }\n')
            library = binaries / 'libanswer.dylib'
            executable = binaries / 'smol-studio'
            subprocess.run(['clang', '-dynamiclib', '-mmacosx-version-min=11.0', library_source,
                            '-Wl,-install_name,@rpath/libanswer.dylib', '-o', library], check=True, capture_output=True)
            subprocess.run(['clang', '-mmacosx-version-min=11.0', source, library,
                            '-Wl,-rpath,@loader_path', '-o', executable], check=True, capture_output=True)
            (app / 'Contents/Info.plist').write_bytes(plistlib.dumps({'LSMinimumSystemVersion': '11.0'}))
            report = inspect_bundle(app)
            self.assertEqual(report['minimum_macos'], '11.0.0')
            subprocess.run([executable], check=True)
            moved = root / 'Installed.app'
            shutil.move(app, moved)
            self.assertEqual(inspect_bundle(moved), report)
            subprocess.run([moved / 'Contents/MacOS/smol-studio'], check=True)
            # A real external install name is refused even when it exists here.
            subprocess.run(['install_name_tool', '-change', '@rpath/libanswer.dylib',
                            '/opt/homebrew/lib/libanswer.dylib', moved / 'Contents/MacOS/smol-studio'], check=True, capture_output=True)
            with self.assertRaisesRegex(ValueError, 'External'):
                inspect_bundle(moved)
