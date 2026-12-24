"""Second-pass checks on Linux. Native jobs own DMG mounting/lipo, Inno wrapping,
APK identity, alignment and certificate verification. Never run downloaded code.
"""
import json
import stat
import sys
import tarfile
import zipfile
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pe(f, machines):
    dos = f.read(64)
    require(len(dos) == 64 and dos[:2] == b'MZ', 'Invalid Windows binary')
    f.seek(int.from_bytes(dos[60:64], 'little'))
    require(f.read(4) == b'PE\0\0' and int.from_bytes(f.read(2), 'little') in machines, 'Wrong Windows PE architecture')


def elf(f, machine):
    header = f.read(20)
    require(header[:6] == b'\x7fELF\x02\x01' and int.from_bytes(header[18:20], 'little') == machine, 'Wrong ELF architecture')
    return header


def check_zip(z):
    require(len(set(z.namelist())) == len(z.infolist()) and not any(stat.S_ISLNK(i.external_attr >> 16) for i in z.infolist()), 'Duplicate or linked ZIP member')
    require(z.testzip() is None, 'Invalid ZIP checksum')


def member(archive, name):
    matches = [item for item in archive if item.name == name]
    require(len(matches) == 1 and matches[0].isfile() and matches[0].size, f'Invalid FPK member {name}')
    return archive.extractfile(matches[0])


def inspect(path, desktop, fnos):
    with path.open('rb') as f:
        if path.suffix == '.AppImage':
            require(elf(f, 62)[8:11] == b'AI\x02', 'Expected type 2 AppImage')
        elif path.suffix == '.dmg':
            f.seek(-512, 2)
            require(f.read(4) == b'koly', 'Invalid UDIF trailer')
        elif path.suffix == '.exe':
            pe(f, {0x14c, 0x8664})  # Inno bootstrapper may be x86.
        elif path.suffix == '.zip':
            with zipfile.ZipFile(f) as z:
                check_zip(z)
                info = json.loads(z.read('JBots/openbitfun-package.json'))
                require(info['bundleId'] == 'com.jbots.desktop' and info['version'] == desktop, 'Wrong portable identity')
                for binary in ('jbots-desktop.exe', 'openbitfun_desktop_lib.dll'):
                    with z.open('JBots/' + binary) as entry:
                        pe(entry, {0x8664})
        elif path.suffix == '.apk':
            with zipfile.ZipFile(f) as z:
                check_zip(z)
                require(z.getinfo('AndroidManifest.xml').file_size and z.getinfo('classes.dex').file_size, 'Incomplete APK')
                libs = [name for name in z.namelist() if name.startswith('lib/') and not name.endswith('/')]
                require('lib/arm64-v8a/libnsh.so' in libs and all(name.startswith('lib/arm64-v8a/') for name in libs), 'Wrong APK ABI')
                with z.open('lib/arm64-v8a/libnsh.so') as entry:
                    elf(entry, 183)
                f.seek(z.start_dir - 24)
                size = int.from_bytes(f.read(8), 'little')
                require(24 < size <= z.start_dir - 8 and f.read(16) == b'APK Sig Block 42', 'Missing APK signing block')
                f.seek(z.start_dir - size - 8)
                require(int.from_bytes(f.read(8), 'little') == size, 'Invalid APK signing block size')
        elif path.suffix == '.fpk':
            with tarfile.open(fileobj=f, mode='r:gz') as outer:
                lines = member(outer, 'manifest').read().decode().splitlines()
                for key, value in [('appname', 'jbots-relay'), ('platform', 'x86'), ('version', fnos)]:
                    values = [line.split('=', 1)[1].strip().strip('"') for line in lines if line.partition('=')[0].strip() == key]
                    require(values == [value], f'Wrong FPK {key}')
                with tarfile.open(fileobj=member(outer, 'app.tgz'), mode='r:gz') as app:
                    member(app, 'admin/index.html')
                    for binary in ('bin/jbots-relay', 'bin/jbots-link-node'):
                        elf(member(app, binary), 62)
        else:
            raise ValueError(f'Unexpected staged file {path}')


if __name__ == '__main__':
    for package in Path.cwd().iterdir():
        if package.name != 'SHA256SUMS':
            inspect(package, *sys.argv[1:])
