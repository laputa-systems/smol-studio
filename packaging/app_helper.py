"""Bundle the one-shot macOS socket helper without installing or elevating it."""
from pathlib import Path
import shutil
import subprocess

IDENTIFIER = 'com.smolmachines.studio.socket-helper'


def bundle_helper(artifacts, contents, execute=subprocess.run):
    candidates = [Path(item['executable']) for item in artifacts
                  if item.get('reason') == 'compiler-artifact'
                  and item.get('target', {}).get('name') == 'smol-studio-socket-helper'
                  and item.get('executable') and not item.get('profile', {}).get('test', False)]
    if len(candidates) != 1 or not candidates[0].is_file() or candidates[0].is_symlink():
        raise ValueError('Cargo must report exactly one regular socket helper executable.')
    destination = contents / 'Helpers/smol-studio-socket-helper'
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(candidates[0], destination)
    destination.chmod(0o755)  # Elevation belongs to explicit setup, never the app archive.
    execute(['codesign', '--force', '--sign', '-', '--identifier', IDENTIFIER, str(destination)], check=True)
    execute(['codesign', '--verify', '--strict', str(destination)], check=True)
    return destination
