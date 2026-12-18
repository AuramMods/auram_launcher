"""Bundle the production Forge bridge and its matching scenarios for both platforms."""

import hashlib
import json
from pathlib import Path
import sys
import zipfile


def package(pack, output):
    recipes = pack / 'performance/aurambench'
    runtime = pack / 'tools/aurambench/runtime'
    modules = list(runtime.glob('AuramBench-*.jar'))
    if len(modules) != 1:
        raise ValueError(f'Expected one AuramBench release jar in {runtime}, found {len(modules)}')
    files = {asset.relative_to(pack).as_posix(): asset.read_bytes()
             for asset in (modules[0], runtime / 'hidden.jar', runtime / 'background.dylib')}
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
