#!/usr/bin/env python3
"""Sign and notarize an existing Studio app as a drag-to-Applications disk image.

Credentials stay in an existing notarytool keychain profile. No release artifact
is published unless Developer ID, entitlements, notarization and Gatekeeper pass.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile

from runtime_bundle import _asset_manifest

MACHO = {bytes.fromhex(magic) for magic in (
    'feedface', 'cefaedfe', 'feedfacf', 'cffaedfe',
    'cafebabe', 'bebafeca', 'cafebabf', 'bfbafeca')}
VM_BINARIES = ('Contents/Resources/runtime/smol-bin',
               'Contents/Resources/engine/smolvm-bin')


def run(arguments, timeout=120):
    return subprocess.run([str(arg) for arg in arguments], check=True,
                          capture_output=True, timeout=timeout)


def identity_available(identity, team, execute=run):
    if not re.fullmatch(r'[0-9A-Fa-f]{40}', identity) or not re.fullmatch(r'[A-Z0-9]{10}', team):
        raise ValueError('Supply a Developer ID Application certificate SHA-1 and ten-character team ID.')
    result = execute(['security', 'find-identity', '-v', '-p', 'codesigning'])
    identities = re.findall(r'\b([0-9A-Fa-f]{40}) "([^"]+)"', result.stdout.decode())
    if not any(key.lower() == identity.lower() and name.startswith('Developer ID Application: ')
               and name.endswith('(' + team + ')') for key, name in identities):
        raise ValueError('The requested valid Developer ID Application identity is not available.')


def code_files(app):
    app = app.resolve()
    result = []
    for directory, dirs, files in os.walk(app, followlinks=False):
        for name in dirs + files:
            path = Path(directory) / name
            if path.is_symlink():
                if not path.resolve(strict=True).is_relative_to(app):
                    raise ValueError('Application contains an external symlink: ' + str(path))
                continue
            if path.is_dir():
                # Studio currently ships plain CLI tools and libraries. Do not
                # silently sign a future nested bundle in the wrong order.
                if path.suffix in ('.app', '.framework', '.xpc', '.appex'):
                    raise ValueError('Nested code bundle needs an explicit signing plan: ' + str(path))
                continue
            if not path.is_file():
                raise ValueError('Unsupported application file: ' + str(path))
            with path.open('rb') as stream:
                if stream.read(4) in MACHO:
                    result.append(path)
    required = [app / 'Contents/MacOS/smol-studio', *(app / name for name in VM_BINARIES)]
    if not all(path in result for path in required):
        raise ValueError('Studio and both bundled VM executables must be Mach-O files.')
    return sorted(result, key=lambda path: (-len(path.parts), str(path)))


def entitlements(path, execute=run):
    value = execute(['codesign', '-d', '--entitlements', ':-', path]).stdout.strip()
    data = plistlib.loads(value) if value else {}
    if not isinstance(data, dict) or data.get('com.apple.security.get-task-allow'):
        raise ValueError('Development/debug entitlements are not valid for distribution.')
    return data


def hardened_runtime(details):
    flags = re.search(r'\bflags=0x([0-9a-fA-F]+)\b', details)
    return flags is not None and bool(int(flags.group(1), 16) & 0x10000)


def verify_identity(path, team, hardened, execute=run):
    execute(['codesign', '--verify', '--strict', path])
    details = execute(['codesign', '-d', '--verbose=4', path]).stderr.decode()
    if ('\nAuthority=Developer ID Application:' not in '\n' + details
            or 'TeamIdentifier=' + team not in details.splitlines()
            or (hardened and not hardened_runtime(details))):
        raise ValueError('Code lacks the expected Developer ID or hardened runtime: ' + str(path))


def sign_app(app, identity, team, execute=run):
    """Sign host code inside out while preserving sealed runtime file modes."""
    app = app.resolve()
    files = code_files(app)
    original = {path: entitlements(path, execute) for path in files}
    for name in VM_BINARIES:
        if original[app / name].get('com.apple.security.hypervisor') is not True:
            raise ValueError('Bundled VM executable is missing its hypervisor entitlement.')
    directories = {parent for path in files for parent in path.parents
                   if parent == app or parent.is_relative_to(app)}
    modes = {path: stat.S_IMODE(path.stat().st_mode) for path in directories | set(files)}
    try:
        for path, mode in modes.items():
            path.chmod(mode | stat.S_IWUSR)
        for path in files:
            execute(['codesign', '--force', '--sign', identity, '--timestamp',
                     '--options', 'runtime', '--preserve-metadata=identifier,entitlements',
                     '--generate-entitlement-der', path])
            if entitlements(path, execute) != original[path]:
                raise ValueError('Signing changed executable entitlements: ' + str(path))
            verify_identity(path, team, True, execute)
    finally:
        for path, mode in modes.items():
            path.chmod(mode)
    execute(['codesign', '--force', '--sign', identity, '--timestamp', '--options', 'runtime',
             '--preserve-metadata=identifier,entitlements', '--generate-entitlement-der', app])
    execute(['codesign', '--verify', '--deep', '--strict', app])
    verify_identity(app, team, True, execute)
    # Signing the outer bundle must not remove the nested VM entitlements.
    for path in files:
        if entitlements(path, execute) != original[path]:
            raise ValueError('Outer bundle signing changed nested entitlements.')


def notarize(image, profile, evidence, execute=run):
    command = ['xcrun', 'notarytool', 'submit', image, '--keychain-profile', profile,
               '--wait', '--timeout', '20m', '--output-format', 'json']
    try:
        result = execute(command, timeout=1250)
    except subprocess.CalledProcessError as error:
        # Retain the submission ID on rejection/timeout so the same submission
        # can be inspected using notarytool info/log; never automatically retry.
        evidence.write_bytes(error.stdout or b'{}')
        raise
    evidence.write_bytes(result.stdout)
    reply = json.loads(result.stdout)
    if reply.get('status') != 'Accepted' or not reply.get('id'):
        raise ValueError('Apple has not accepted this notarization submission.')
    execute(['xcrun', 'stapler', 'staple', image])
    execute(['xcrun', 'stapler', 'validate', image])
    execute(['spctl', '--assess', '--type', 'open', '--context', 'context:primary-signature', image])
    return reply['id']


def verify_image(image, app, workspace, execute=run, assess=False):
    mount = workspace / 'mounted'
    mount.mkdir(exist_ok=True)
    execute(['hdiutil', 'attach', '-readonly', '-nobrowse', '-mountpoint', mount, image])
    try:
        restored = mount / 'Smol Studio.app'
        if _asset_manifest(restored) != _asset_manifest(app):
            raise ValueError('The disk image changed application contents or permissions.')
        if not (mount / 'Applications').is_symlink() or os.readlink(mount / 'Applications') != '/Applications':
            raise ValueError('The disk image is missing its Applications installation shortcut.')
        execute(['codesign', '--verify', '--deep', '--strict', restored])
        if assess:
            execute(['spctl', '--assess', '--type', 'execute', restored])
    finally:
        execute(['hdiutil', 'detach', mount])


def architecture(app, execute=run):
    arches = set(execute(['lipo', '-archs', app / 'Contents/MacOS/smol-studio']).stdout.decode().split())
    labels = {frozenset({'arm64'}): 'arm64', frozenset({'x86_64'}): 'x86_64',
              frozenset({'arm64', 'x86_64'}): 'universal'}
    if frozenset(arches) not in labels:
        raise ValueError('Unsupported Studio executable architecture.')
    return labels[frozenset(arches)]


def remove_stage(path):
    # This is exclusively our copied, sealed app, never the input application.
    for directory, dirs, files in os.walk(path, followlinks=False):
        for entry in [Path(directory), *(Path(directory) / name for name in dirs + files)]:
            if not entry.is_symlink():
                entry.chmod(stat.S_IMODE(entry.stat().st_mode) | stat.S_IWUSR)
    shutil.rmtree(path)


def release(app, output, identity, team, profile, execute=run):
    if sys.platform != 'darwin':
        raise ValueError('macOS distribution must run on a macOS host.')
    if app.is_symlink() or not app.is_dir() or app.name != 'Smol Studio.app':
        raise ValueError('Supply a prepared Smol Studio.app directory.')
    app = app.resolve()
    if output.exists() or output.is_symlink():
        raise ValueError('The release output must be a new directory.')
    if output.resolve().is_relative_to(app):
        raise ValueError('Release output must be outside the input application.')
    identity_available(identity, team, execute)
    code_files(app)
    execute(['codesign', '--verify', '--deep', '--strict', app])
    info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
    version = info.get('CFBundleShortVersionString', '')
    if info.get('CFBundleIdentifier') != 'com.smolmachines.studio' or not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError('Unexpected Studio bundle identifier or version.')
    arch = architecture(app, execute)
    output.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix='.studio-distribution-', dir=output.parent))
    # Keep failed staging and notarization evidence; never alter the input app.
    print('Distribution staging: ' + str(work), flush=True)
    source_manifest = _asset_manifest(app)
    stage = work / 'contents'
    stage.mkdir()
    candidate = stage / app.name
    execute(['ditto', app, candidate])
    sign_app(candidate, identity, team, execute)
    (stage / 'Applications').symlink_to('/Applications')
    image = work / ('smol-studio-' + version + '-darwin-' + arch + '.dmg')
    execute(['hdiutil', 'create', '-volname', 'Smol Studio', '-srcfolder', stage,
             '-format', 'UDZO', image], timeout=600)
    execute(['codesign', '--force', '--sign', identity, '--timestamp', image])
    verify_identity(image, team, False, execute)
    verify_image(image, candidate, work, execute)
    submission = notarize(image, profile, work / 'notarization.json', execute)
    verify_identity(image, team, False, execute)
    verify_image(image, candidate, work, execute, assess=True)
    if _asset_manifest(app) != source_manifest:
        raise ValueError('Input application changed during release preparation.')
    digest = hashlib.sha256()
    with image.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    digest = digest.hexdigest()
    ready = work / 'ready'
    ready.mkdir()
    os.link(image, ready / image.name)
    (ready / (image.name + '.sha256')).write_text(digest + '  ' + image.name + '\n')
    (ready / 'release.json').write_text(json.dumps({
        'version': version, 'architecture': arch, 'team': team, 'certificate': identity,
        'notarization': submission, 'sha256': digest, 'artifact': image.name,
        'gatekeeper': 'passed', 'ticket': 'stapled', 'input_preserved': True}, indent=2) + '\n')
    # Publish the complete directory only after all checks, retaining staging
    # evidence separately. An existing nonempty destination is never replaced.
    if output.exists() or output.is_symlink():
        raise ValueError('Release output appeared during signing; refusing to replace it.')
    ready.rename(output)
    # Retain the tiny notarization record, not duplicate multi-gigabyte runtimes.
    remove_stage(stage)
    image.unlink()
    return output / image.name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--identity', required=True, help='Developer ID Application certificate SHA-1')
    parser.add_argument('--team', required=True, help='Apple Developer team ID')
    parser.add_argument('--keychain-profile', required=True, help='Existing notarytool credential profile')
    args = parser.parse_args()
    print(release(args.app, args.output, args.identity, args.team, args.keychain_profile))


if __name__ == '__main__':
    main()
