import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from runtime_firmware import validate_firmware


class FirmwareProcessTests(unittest.TestCase):
    def test_native_crash_rejects_package(self):
        with patch('runtime_firmware.subprocess.run', return_value=
                   subprocess.CompletedProcess([], -6, stderr='')):
            with self.assertRaisesRegex(ValueError, 'not distributable'):
                validate_firmware(Path('/runtime'), 'arm64')

    def test_stalled_firmware_is_bounded(self):
        with patch('runtime_firmware.subprocess.run', side_effect=
                   subprocess.TimeoutExpired('firmware', 15)):
            with self.assertRaisesRegex(ValueError, 'Cannot verify'):
                validate_firmware(Path('/runtime'), 'arm64')


@unittest.skipUnless(sys.platform == 'darwin', 'requires native macOS libraries')
class EmbeddedFirmwareTests(unittest.TestCase):
    def verify(self, source, error=None):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'lib').mkdir()
            code = root / 'firmware.c'
            code.write_text('#include <stdint.h>\n#include <stddef.h>\n#include <stdlib.h>\n' + source)
            subprocess.run(['clang', '-shared', '-fPIC', str(code), '-o',
                            str(root / 'lib/libkrunfw.5.dylib')], check=True,
                           env=dict(os.environ, MACOSX_DEPLOYMENT_TARGET='11.0'),
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            if error:
                with self.assertRaisesRegex(ValueError, error):
                    validate_firmware(root, 'arm64')
            else:
                validate_firmware(root, 'arm64')

    def test_embedded_kernel_is_relocatable(self):
        self.verify('''
        static unsigned char image[65536] __attribute__((aligned(65536))) = {
            [56] = 'A', [57] = 'R', [58] = 'M', [59] = 0x64
        };
        int krunfw_get_version(void) { return 5; }
        void *krunfw_get_kernel(uint64_t *load, uint64_t *entry, size_t *size) {
            *load = *entry = 0x80000000; *size = sizeof(image); return image;
        }
        ''')

    def test_heap_kernel_is_rejected_even_with_correct_abi(self):
        self.verify('''
        int krunfw_get_version(void) { return 5; }
        void *krunfw_get_kernel(uint64_t *load, uint64_t *entry, size_t *size) {
            void *data = NULL; posix_memalign(&data, 65536, 65536);
            *load = *entry = 0x80000000; *size = 65536; return data;
        }
        ''', 'must be embedded')

    def test_test_shim_without_abi_is_rejected(self):
        self.verify('void *krunfw_get_kernel(void) { abort(); }', 'krunfw_get_version')


if __name__ == '__main__':
    unittest.main()
