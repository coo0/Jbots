"""Second-pass checks on Linux. Native jobs own DMG mounting/lipo, Inno wrapping,
APK identity, alignment and certificate verification. Never run downloaded code.
"""
import gzip
import json
import plistlib
import stat
import struct
import sys
import tarfile
import unicodedata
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


def reject_remote_desktop(name):
    forbidden = {'remote-desktop', 'openbitfun-rustdesk', 'openbitfun-rustdesk.exe',
                 'openbitfun-rd-service.exe', 'openbitfun-rd.app', 'rustdesk.app'}
    require(forbidden.isdisjoint(name.replace('\\', '/').casefold().split('/')), 'Unexpected remote desktop component')


def check_zip(z):
    require(len(set(z.namelist())) == len(z.infolist()) and not any(stat.S_ISLNK(i.external_attr >> 16) for i in z.infolist()), 'Duplicate or linked ZIP member')
    require(z.testzip() is None, 'Invalid ZIP checksum')


def member(archive, name):
    matches = [item for item in archive if item.name == name]
    require(len(matches) == 1 and matches[0].isfile() and matches[0].size, f'Invalid FPK member {name}')
    return archive.extractfile(matches[0])


class MacArchive(gzip.GzipFile):
    def read(self, size=-1):
        # tarfile can read a PAX/long-name entry before yielding any member.
        require(0 <= size <= 1024**2 and self.tell() + size <= 2 * 1024**3, 'Oversized macOS archive')
        return super().read(size)


def check_mac_tar(f, desktop, arch):
    root = 'JBots.app'
    contents = root + '/Contents'
    runner = contents + '/MacOS/JBots'
    backend = contents + '/Frameworks/libopenbitfun_desktop_lib.dylib'
    plist = contents + '/Info.plist'
    ui = contents + '/Resources/nsh/bundle.nshc'
    ui_info = contents + '/Resources/nsh/app.json'
    alias = contents + '/MacOS/jbots-desktop'
    required = {runner, backend, plist, ui, ui_info}
    cpu = {'arm64': 0x0100000c, 'x64': 0x01000007}[arch]
    seen, entries, files = set(), {}, set()
    with MacArchive(fileobj=f) as gzip_file, tarfile.open(fileobj=gzip_file, mode='r:') as archive:
        for item in archive:
            name = item.name
            reject_remote_desktop(name)
            require(len(entries) < 50000 and archive.offset <= 2 * 1024**3, 'Oversized macOS archive')
            require((name in (root, contents) or name.startswith(contents + '/')) and
                    all(part not in ('', '.', '..') for part in name.split('/')) and
                    not any(c in '\\:' or unicodedata.category(c) in ('Cc', 'Cs') for c in name),
                    f'Unsafe macOS archive path: {name!r}')
            folded = unicodedata.normalize('NFD', name.casefold())
            require(folded not in seen, f'Duplicate macOS archive path: {name}')
            seen.add(folded)
            entries[name] = item.isdir()
            require(not item.mode & 0o7000 and item.sparse is None and 0 <= item.size and
                    item.pax_headers.keys() <= {'path', 'linkpath', 'size', 'uid', 'gid', 'uname', 'gname',
                                                'mtime', 'atime', 'ctime', 'LIBARCHIVE.creationtime'},
                    f'Unsafe macOS archive metadata: {name}')
            if item.isdir() or (item.issym() and name == alias and item.linkname == 'JBots'):
                require(item.size == 0, f'Invalid macOS archive entry size: {name}')
                continue
            require(item.type in (tarfile.REGTYPE, tarfile.AREGTYPE), f'Unsafe macOS archive entry: {name}')
            if name not in required:
                continue
            require(item.size > 0, f'Empty macOS bundle member: {name}')
            files.add(name)
            with archive.extractfile(item) as entry:  # Read bytes only; never extract to disk.
                if name in (plist, ui_info):
                    require(item.size <= 1024**2, f'Oversized macOS bundle metadata: {name}')
                    data = entry.read()
                    if name == plist:
                        info = plistlib.loads(data)
                        require(all(info.get(key) == value for key, value in {
                            'CFBundleIdentifier': 'com.jbots.desktop', 'CFBundleExecutable': 'JBots',
                            'CFBundlePackageType': 'APPL', 'CFBundleShortVersionString': desktop,
                            'CFBundleVersion': desktop,
                        }.items()), 'Wrong macOS bundle identity or version')
                    else:
                        require(json.loads(data).get('id') == 'com.jbots.desktop', 'Wrong macOS UI identity')
                elif name in (runner, backend):
                    header = entry.read(32)
                    require(len(header) == 32 and header[:4] == b'\xcf\xfa\xed\xfe' and
                            struct.unpack_from('<I', header, 4)[0] == cpu and
                            struct.unpack_from('<I', header, 12)[0] == (2 if name == runner else 6),
                            f'Wrong macOS Mach-O type or architecture: {name}')
                    require(name != runner or item.mode & 0o111, 'macOS runner is not executable')
        require(entries.get(root) and all(entries.get(name.rpartition('/')[0]) for name in entries if name != root),
                'Invalid macOS archive directory layout')
        require(files == required, 'Incomplete macOS update bundle')
        # tarfile can stop at an invalid header as though it were EOF. Verify the
        # terminator and drain gzip to check its trailer and reject hidden entries.
        gzip_file.seek(archive.offset)
        require(gzip_file.read(1024) == bytes(1024), 'Invalid macOS tar terminator')
        while chunk := gzip_file.read(65536):
            require(not any(chunk), 'Unexpected data after macOS tar terminator')


def inspect(path, desktop, fnos):
    with path.open('rb') as f:
        if path.suffix == '.AppImage':
            require(elf(f, 62)[8:11] == b'AI\x02', 'Expected type 2 AppImage')
        elif path.suffix == '.dmg':
            f.seek(-512, 2)
            require(f.read(4) == b'koly', 'Invalid UDIF trailer')
        elif path.name.endswith('.app.tar.gz'):
            for arch in ('arm64', 'x64'):
                if path.name == f'JBots-Desktop-{desktop}-macos-{arch}.app.tar.gz':
                    check_mac_tar(f, desktop, arch)
                    break
            else:
                raise ValueError(f'Unexpected macOS update filename: {path.name}')
        elif path.suffix == '.exe':
            pe(f, {0x14c, 0x8664})  # Inno bootstrapper may be x86.
        elif path.suffix == '.zip':
            with zipfile.ZipFile(f) as z:
                check_zip(z)
                for name in z.namelist():
                    reject_remote_desktop(name)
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
