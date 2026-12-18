"""Bundle the production Forge bridge and its matching scenarios for both platforms."""

import hashlib
import json
from pathlib import Path
import sys
import zipfile


def package(pack, output):
    recipes = pack / 'performance/aurambench'
    libs = pack / 'tools/aurambench/build/libs'
    files = {f'tools/aurambench/build/libs/{name}': (libs / name).read_bytes()
             for name in ('AuramBench-1.0.0.jar', 'hidden.jar', 'background.dylib')}
    for folder in ('scenes', 'suites'):
        for recipe in sorted((recipes / folder).glob('*.json')):
            files[recipe.relative_to(pack).as_posix()] = recipe.read_bytes()
    index = {'schema': 1, 'files': {key: hashlib.sha256(data).hexdigest()
                                   for key, data in files.items()}}
    files['bridge.json'] = json.dumps(index, sort_keys=True, indent=2).encode()
    with zipfile.ZipFile(output, 'w') as bundle:
        for name, content in files.items():
            bundle.writestr(zipfile.ZipInfo(name), content, zipfile.ZIP_DEFLATED, 9)
    print(output, output.stat().st_size, hashlib.sha256(output.read_bytes()).hexdigest())


if __name__ == '__main__':
    package(Path(sys.argv[1]).resolve(), Path(__file__).resolve().parents[1] / 'assets/aurambench.zip')
