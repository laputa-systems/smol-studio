import os
import tempfile
from pathlib import Path
import unittest
from app_helper import bundle_helper, IDENTIFIER

@unittest.skipUnless(os.name == "posix", "Unix helper permissions and symlink fixtures")
class HelperBundleTests(unittest.TestCase):
    def test_regular_helper_is_bundled_signed_and_never_setuid_in_the_archive(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / 'helper'; source.write_bytes(b'fixture'); source.chmod(0o4755)
            artifact = {'reason': 'compiler-artifact', 'target': {'name': 'smol-studio-socket-helper'}, 'executable': str(source)}
            commands = []
            dest = bundle_helper([artifact], root / 'Studio.app/Contents', lambda args, **kwargs: commands.append(args))
            self.assertEqual(dest.read_bytes(), b'fixture')
            self.assertEqual(dest.stat().st_mode & 0o7777, 0o755)
            self.assertIn(IDENTIFIER, commands[0])
            self.assertEqual(commands[1][:3], ['codesign', '--verify', '--strict'])
            with self.assertRaises(ValueError):
                bundle_helper([artifact, artifact], root / 'Other.app/Contents')
            link = root / 'link'; link.symlink_to(source); artifact['executable'] = str(link)
            with self.assertRaises(ValueError):
                bundle_helper([artifact], root / 'Other.app/Contents')

if __name__ == '__main__':
    unittest.main()
