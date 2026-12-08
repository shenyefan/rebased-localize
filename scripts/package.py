"""Package the Rust desktop binary using the Python standard library."""
import hashlib
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parent.parent
system = platform.system()
binary = ROOT / 'target' / 'release' / ('rebased-localize.exe' if system == 'Windows' else 'rebased-localize')
if not binary.is_file():
    sys.exit('Run cargo build --release --locked first')
output = ROOT / 'build'
output.mkdir(exist_ok=True)
destination = output / f'Rebased-Localize-{system}-{platform.machine()}.zip'
with tempfile.TemporaryDirectory(prefix='rebased-package-') as workspace:
    stage = Path(workspace)
    if system == 'Darwin':
        contents = stage / 'Rebased Localize.app' / 'Contents'
        (contents / 'MacOS').mkdir(parents=True)
        (contents / 'Resources').mkdir()
        shutil.copy2(binary, contents / 'MacOS' / 'rebased-localize')
        with (contents / 'Info.plist').open('wb') as file:
            plistlib.dump({'CFBundleName': 'Rebased Localize', 'CFBundleIdentifier': 'dev.rebased.localize',
                          'CFBundleExecutable': 'rebased-localize', 'CFBundlePackageType': 'APPL',
                          'CFBundleShortVersionString': '0.2.0', 'CFBundleVersion': '2',
                          'NSHighResolutionCapable': True, 'LSMinimumSystemVersion': '14.0'}, file)
        subprocess.run(['codesign', '--force', '--deep', '--sign', '-', str(contents.parent)], check=True)
    else:
        shutil.copy2(binary, stage / binary.name)
        if system == 'Linux':
            (stage / 'rebased-localize.desktop').write_text('[Desktop Entry]\nType=Application\nName=Rebased Localize\nExec=rebased-localize\nCategories=Development;Utility;\nTerminal=false\n', encoding='utf-8')
    shutil.copy2(ROOT / 'README.md', stage / 'README.md')
    with ZipFile(destination, 'w', ZIP_DEFLATED) as archive:
        for path in sorted(stage.rglob('*')):
            if path.is_file():
                archive.write(path, path.relative_to(stage).as_posix())
with destination.open('rb') as file:
    digest = hashlib.file_digest(file, 'sha256').hexdigest()
destination.with_suffix('.zip.sha256').write_text(f'{digest}  {destination.name}\n', encoding='utf-8')
print(destination)
